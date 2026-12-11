//! Turns a `kai-core` turn into persisted, governed reality:
//! events in the log, rows in the store, approvals that block, tools that run.

use crate::app::{App, Live, Waiter, WaiterDecision};
use anyhow::{anyhow, Result};
use kai_core::{run_turn, AgentEvent, Approval, Profile, TurnHost, TurnInput};
use kai_policy::{Decision, Policy, ProposedAction};
use kai_protocol::SessionInfo;
use kai_providers::{Block, Message, RunMeta};
use kai_tools::ToolOutput;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Everything a run needs, resolved by the caller so the identity of the turn
/// (request id, local-only intent, job attempt) is persisted atomically with it.
pub struct RunRequest {
    pub session_id: String,
    pub prompt: String,
    pub profile: Profile,
    pub provenance: String,
    pub attachments: Vec<Block>,
    pub local_only: bool,
    pub request_id: Option<String>,
    pub job_id: Option<String>,
    pub controller: Option<String>,
}

pub struct RunAccepted {
    pub run_id: String,
    pub request_id: Option<String>,
}

/// Trava um mutex recuperando o interior se ele foi envenenado por um panic
/// enquanto estava travado. Usado só na limpeza de fim de run: um panic em
/// cascata (`lock().unwrap()` envenenado) não pode impedir o encerramento.
fn lock_unpoisoned<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    let message = if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "payload de pânico não textual".to_string()
    };
    let clipped: String = message.chars().take(1000).collect();
    if clipped.trim().is_empty() {
        "pânico sem mensagem".to_string()
    } else {
        clipped
    }
}

fn remove_run_token(app: &App, run_id: &str) {
    lock_unpoisoned(&app.runs).remove(run_id);
}

/// Marca a run como `failed` (evento terminal `run.error`, o mesmo do fluxo
/// normal de erro) e remove o token de `app.runs`. É o caminho de limpeza
/// quando o encerramento normal não aconteceu — panic na thread da run ou
/// retorno precoce. Devolve se o encerramento foi persistido. Nunca panica
/// por mutex envenenado: recupera o interior e publica sob `catch_unwind`.
fn finalize_failed_run(
    app: &App,
    session_id: &str,
    run_id: &str,
    request_id: Option<&str>,
    error: &str,
) -> bool {
    let result = {
        let mut st = lock_unpoisoned(&app.store);
        st.complete_run(kai_store::RunEnd {
            session: session_id,
            run_id,
            status: "failed",
            error,
            text: "",
            tokens: (0, 0),
            summary: None,
            kind: "run.error",
            payload: json!({"run_id": run_id, "status": "failed", "error": error, "request_id": request_id}),
        })
    };
    let persisted = match result {
        Ok(event) => {
            let published =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.publish(&event)));
            if published.is_err() {
                eprintln!(
                    "[kai] falha ao publicar o evento terminal da run {run_id} (erro: {error})"
                );
            }
            true
        }
        Err(e) => {
            eprintln!("[kai] falha ao encerrar a run {run_id} como failed: {e}");
            false
        }
    };
    remove_run_token(app, run_id);
    persisted
}

/// Guarda RAII da thread da run: se o caminho normal não marcou a conclusão
/// como persistida (`mark_finished`), o `Drop` encerra a run como `failed`,
/// publicando o evento terminal e removendo o token — nenhum `return` ou
/// panic deixa a linha da run presa em `running` até o próximo boot.
struct RunGuard {
    app: Arc<App>,
    session_id: String,
    run_id: String,
    request_id: Option<String>,
    finished: AtomicBool,
}

impl RunGuard {
    fn new(app: Arc<App>, session_id: String, run_id: String, request_id: Option<String>) -> Self {
        Self {
            app,
            session_id,
            run_id,
            request_id,
            finished: AtomicBool::new(false),
        }
    }

    fn mark_finished(&self) {
        self.finished.store(true, Ordering::SeqCst);
    }

    fn finalize_with_error(&self, error: &str) {
        if self.finished.load(Ordering::SeqCst) {
            remove_run_token(&self.app, &self.run_id);
            return;
        }
        if finalize_failed_run(
            &self.app,
            &self.session_id,
            &self.run_id,
            self.request_id.as_deref(),
            error,
        ) {
            self.mark_finished();
        }
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        // Nunca panicar no Drop: durante um unwind isso abortaria o processo.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if self.finished.load(Ordering::SeqCst) {
                remove_run_token(&self.app, &self.run_id);
            } else if std::thread::panicking() {
                self.finalize_with_error("pânico na thread da run");
            } else {
                self.finalize_with_error("run encerrada sem conclusão");
            }
        }));
        if result.is_err() {
            eprintln!(
                "[kai] guarda da run {} falhou na limpeza final",
                self.run_id
            );
        }
    }
}

pub fn spawn_run(app: Arc<App>, req: RunRequest) -> Result<RunAccepted> {
    let stored_prompt = {
        let mut text = req.prompt.clone();
        for a in &req.attachments {
            match a {
                Block::Image { url: Some(u), .. } => {
                    text.push_str(&format!("\n[anexo imagem: {u}]"))
                }
                Block::Image { .. } => text.push_str("\n[anexo imagem]"),
                Block::Audio { format, .. } => text.push_str(&format!("\n[anexo áudio: {format}]")),
                _ => {}
            }
        }
        text
    };
    let profile_name = format!("{:?}", req.profile).to_lowercase();
    let cancel = Arc::new(AtomicBool::new(false));
    let (run_id, turn, request_id, started) = {
        // One store lock covers the reservation and the in-memory cancel token,
        // so a concurrent cancel or a second send never sees a half-started run.
        let mut st = app.store.lock().unwrap();
        let (run_id, turn, started) = st.begin_run(kai_store::RunStart {
            session: &req.session_id,
            prompt: &req.prompt,
            stored_prompt: &stored_prompt,
            profile: &profile_name,
            controller: req.controller.as_deref(),
            request_id: req.request_id.as_deref(),
            job_id: req.job_id.as_deref(),
        })?;
        app.runs
            .lock()
            .unwrap()
            .insert(run_id.clone(), cancel.clone());
        (run_id, turn, req.request_id.clone(), started)
    };
    app.publish(&started);
    let accepted = RunAccepted {
        run_id: run_id.clone(),
        request_id,
    };
    let app2 = app.clone();
    std::thread::spawn(move || {
        let guard = RunGuard::new(
            app2.clone(),
            req.session_id.clone(),
            run_id.clone(),
            req.request_id.clone(),
        );
        let panicked_run_id = run_id.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute_run(app2, run_id, turn, req, cancel, &guard);
        }));
        if let Err(payload) = result {
            let message = panic_payload_message(&*payload);
            eprintln!("[kai] panic na run {panicked_run_id}: {message}");
            guard.finalize_with_error(&format!("pânico na thread da run: {message}"));
        }
        // Se `execute_run` retornou sem concluir (ex.: persistir a conclusão
        // falhou), o Drop da guarda encerra a run aqui.
    });
    Ok(accepted)
}

/// Workspace efetivo de uma sessão: o `cwd` gravado na criação quando ele é
/// o workspace global ou um projeto cadastrado no `live` da run. Nos demais
/// casos (vazio, removido, ou fora dos cadastrados — sessão legada anterior
/// à validação em `session.create`) cai para o workspace do `live`
/// (fail-safe: nunca um caminho arbitrário vindo do cadastro da sessão).
pub(crate) fn session_workspace(_app: &App, session: &SessionInfo, live: &Live) -> PathBuf {
    let raw = session.cwd.trim();
    if raw.is_empty() {
        return live.workspace.clone();
    }
    let candidate = crate::config::expand_home(raw);
    let Some(canon) = candidate.canonicalize().ok().filter(|c| c.is_dir()) else {
        return live.workspace.clone();
    };
    let global = live
        .workspace
        .canonicalize()
        .unwrap_or_else(|_| live.workspace.clone());
    if canon == global {
        return canon;
    }
    let registered = live.cfg.projects.iter().any(|p| {
        crate::config::expand_home(&p.path)
            .canonicalize()
            .ok()
            .filter(|c| c.is_dir())
            .as_deref()
            == Some(canon.as_path())
    });
    if registered {
        canon
    } else {
        live.workspace.clone()
    }
}

/// Marcador do prompt que injeta um panic controlado no caminho da run
/// (só em testes; ver `panico_na_thread_da_run_libera_a_sessao`).
#[cfg(test)]
const TEST_PANIC_MARKER: &str = "__kai_teste_panico_run__";

fn execute_run(
    app: Arc<App>,
    run_id: String,
    turn: i64,
    req: RunRequest,
    cancel: Arc<AtomicBool>,
    guard: &RunGuard,
) {
    #[cfg(test)]
    if req.prompt.contains(TEST_PANIC_MARKER) {
        panic!("pânico de teste injetado (issue #14)");
    }
    let session_id = req.session_id.clone();
    let session = match app.store.lock().unwrap().get_session(&session_id) {
        Ok(Some(s)) => s,
        _ => {
            finish_orphan(&app, &run_id, &session_id, "sessão removida antes da run");
            guard.mark_finished();
            remove_run_token(&app, &run_id);
            return;
        }
    };
    // A Run inteira usa esta visão da configuração, mesmo que haja reload no
    // meio — com o workspace sobrescrito pelo efetivo da sessão, para as
    // tools executarem no projeto da sessão, não no workspace global.
    let live = {
        let base = app.live();
        let ws = session_workspace(&app, &session, &base);
        if ws == base.workspace {
            base
        } else {
            Arc::new(Live {
                cfg: base.cfg.clone(),
                registry: base.registry.clone(),
                agent_cfg: base.agent_cfg.clone(),
                workspace: ws,
            })
        }
    };
    let (summary, window) = app
        .store
        .lock()
        .unwrap()
        .model_history(&session_id, turn)
        .unwrap_or_default();
    let mut history: Vec<Message> = Vec::new();
    for (_, role, content) in window {
        match role.as_str() {
            "user" => history.push(Message::user(content)),
            "assistant" => history.push(Message::assistant(vec![Block::text(content)])),
            _ => {}
        }
    }
    let tools = app.tools();
    let policy = app.policy_context_at(req.profile, Some(&session_id), &live.workspace);
    let needs_vision = req.attachments.iter().any(|b| b.is_image());
    let needs_audio = req.attachments.iter().any(|b| b.is_audio());
    let input = TurnInput {
        system: app.system_prompt_at(req.profile, &live.workspace),
        history,
        summary,
        prompt: req.prompt.clone(),
        attachments: req.attachments.clone(),
        tools,
        meta: RunMeta {
            task_type: None,
            local_only: req.local_only,
            needs_tools: true,
            needs_vision,
            needs_audio_input: needs_audio,
            needs_image_output: false,
        },
        policy,
        turn_rank: turn,
    };
    let mut host = RunHost {
        app: app.clone(),
        live: live.clone(),
        run_id: run_id.clone(),
        session_id: session_id.clone(),
        profile: req.profile,
        provenance: req.provenance,
        current_action: None,
        cancel: cancel.clone(),
        allow_spawn: true,
        local_only: req.local_only,
        fatal: None,
    };
    let outcome = run_turn(&live.agent_cfg, &live.registry, input, &mut host);
    let fatal = host.fatal.take();

    {
        let mut st = app.store.lock().unwrap();
        let (status, error) = if outcome.cancelled {
            ("cancelled", String::new())
        } else if let Some(err) = fatal.as_ref().or(outcome.error.as_ref()) {
            ("failed", err.clone())
        } else {
            ("completed", String::new())
        };
        let (kind, payload) = match status {
            "cancelled" => (
                "run.cancelled",
                json!({"run_id": &run_id, "status": "cancelled", "request_id": req.request_id.clone()}),
            ),
            "failed" => (
                "run.error",
                json!({"run_id": &run_id, "status": "failed", "error": error.clone(), "request_id": req.request_id.clone()}),
            ),
            _ => (
                "run.finished",
                json!({
                    "run_id": &run_id,
                    "status": "completed",
                    "text": outcome.text.clone(),
                    "steps": outcome.steps,
                    "tokens_in": outcome.usage.input,
                    "tokens_out": outcome.usage.output,
                    "request_id": req.request_id.clone(),
                }),
            ),
        };
        let summary = outcome.summary.as_deref().zip(outcome.summary_cutoff);
        match st.complete_run(kai_store::RunEnd {
            session: &session_id,
            run_id: &run_id,
            status,
            error: &error,
            text: &outcome.text,
            tokens: (outcome.usage.input as i64, outcome.usage.output as i64),
            summary,
            kind,
            payload,
        }) {
            Ok(event) => {
                // Conclusão persistida: a guarda não deve encerrá-la de novo
                // se `publish` (ou o resto deste bloco) panicar.
                guard.mark_finished();
                app.publish(&event);
            }
            Err(e) => eprintln!("[kai] falha ao encerrar a run {run_id}: {e}"),
        }
    }
    remove_run_token(&app, &run_id);
}

fn finish_orphan(app: &Arc<App>, run_id: &str, session: &str, reason: &str) {
    let mut st = lock_unpoisoned(&app.store);
    let error = json!({"run_id": run_id, "status": "failed", "error": reason});
    let _ = st.complete_run(kai_store::RunEnd {
        session,
        run_id,
        status: "failed",
        error: reason,
        text: "",
        tokens: (0, 0),
        summary: None,
        kind: "run.error",
        payload: error,
    });
}

const PARALLEL_MIN_TASKS: usize = 2;
const PARALLEL_MAX_TASKS: usize = 8;
const PARALLEL_MAX_TASK_BYTES: usize = 8 * 1024;
const PARALLEL_MAX_CONCURRENCY: usize = 4;
const PARALLEL_PER_TASK_CHARS: usize = 1500;
const PARALLEL_TOTAL_BYTES: usize = 12 * 1024;
const CHILD_TEXT_CHARS: usize = 4000;

/// Resultado de um subagente (um `agent.spawn` ou um item de
/// `agent.parallel`): só o texto final truncado + metadados voltam ao pai;
/// o contexto interno do filho nunca aparece aqui.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ChildOutcome {
    task: String,
    session: String,
    run: String,
    status: String,
    steps: usize,
    text: String,
    error: Option<String>,
}

/// Gancho chamado com a sessão do filho recém-criada (ver `run_child`).
type ChildCreatedHook = Box<dyn FnOnce(&str) + Send>;

/// Roda um subagente completo em sessão/run próprios (perfil Job,
/// aprovações negadas), respeitando o teto de passos. Não empresta `&self`
/// através de threads: tudo chega por `Arc` clonado, então serve tanto ao
/// `agent.spawn` síncrono quanto às ondas de threads do `agent.parallel`.
///
/// `on_created`, quando presente, roda logo após a sessão do filho nascer
/// (antes da run dele): é onde o `agent.spawn` grava a auditoria no pai com
/// `child_session`, exatamente como antes do refactor.
#[allow(clippy::too_many_arguments)]
fn run_child(
    app: Arc<App>,
    live: Arc<crate::app::Live>,
    cancel: Arc<AtomicBool>,
    parent_session: &str,
    parent_run: &str,
    local_only: bool,
    task: String,
    max_steps: usize,
    on_created: Option<ChildCreatedHook>,
) -> Result<ChildOutcome> {
    let cap = live.cfg.limits.subagent_max_steps.max(1);
    let max_steps = max_steps.clamp(1, cap);

    let child_sid = {
        let mut st = app.store.lock().unwrap();
        let short: String = task.chars().take(40).collect();
        match st.create_session(
            &format!("subagente: {short}"),
            &live.workspace.display().to_string(),
            "job",
        ) {
            Ok(s) => s.id,
            Err(e) => return Err(anyhow!("sessão do subagente falhou: {e}")),
        }
    };
    if let Some(cb) = on_created {
        cb(&child_sid);
    }
    let child_run_id = {
        let mut st = app.store.lock().unwrap();
        match st.create_run(&child_sid, "") {
            Ok(id) => {
                let _ = st.append_turn(&child_sid, "user", &task);
                id
            }
            Err(e) => return Err(anyhow!("run do subagente falhou: {e}")),
        }
    };
    app.emit(
        parent_session,
        "agent.spawned",
        json!({"run_id": parent_run, "child_session": child_sid, "child_run": child_run_id, "max_steps": max_steps}),
    );

    // Profundidade 1 estrutural: o filho nem recebe as specs de delegação.
    let child_tools: Vec<kai_core::ToolSpec> = app
        .tools()
        .into_iter()
        .filter(|t| t.name != "agent.spawn" && t.name != "agent.parallel")
        .collect();
    let mut child_cfg = live.agent_cfg.clone();
    child_cfg.max_steps = max_steps;
    let input = TurnInput {
        system: app.system_prompt_at(Profile::Job, &live.workspace),
        history: Vec::new(),
        summary: String::new(),
        prompt: task.clone(),
        attachments: Vec::new(),
        tools: child_tools,
        meta: RunMeta {
            task_type: None,
            local_only,
            needs_tools: true,
            needs_vision: false,
            needs_audio_input: false,
            needs_image_output: false,
        },
        policy: app.policy_context_at(Profile::Job, Some(&child_sid), &live.workspace),
        turn_rank: 0,
    };
    let mut child_host = RunHost {
        app: app.clone(),
        live: live.clone(),
        run_id: child_run_id.clone(),
        session_id: child_sid.clone(),
        profile: Profile::Job,
        provenance: format!("agent.spawn:{parent_run}"),
        current_action: None,
        cancel: cancel.clone(),
        allow_spawn: false,
        local_only,
        fatal: None,
    };
    let outcome = run_turn(&child_cfg, &live.registry, input, &mut child_host);
    let child_status = if outcome.cancelled {
        "cancelled"
    } else if outcome.error.is_some() {
        "failed"
    } else {
        "completed"
    };

    {
        let mut st = app.store.lock().unwrap();
        if !outcome.text.trim().is_empty() {
            let _ = st.append_turn(&child_sid, "assistant", &outcome.text);
        }
        let _ = st.finish_run(
            &child_run_id,
            child_status,
            outcome.error.as_deref().unwrap_or(""),
            outcome.usage.input as i64,
            outcome.usage.output as i64,
        );
    }
    app.emit(
        parent_session,
        "agent.spawn_finished",
        json!({"run_id": parent_run, "child_session": child_sid, "child_run": child_run_id, "steps": outcome.steps, "status": child_status}),
    );

    let text: String = outcome.text.chars().take(CHILD_TEXT_CHARS).collect();
    Ok(ChildOutcome {
        task,
        session: child_sid,
        run: child_run_id,
        status: child_status.to_string(),
        steps: outcome.steps,
        text,
        error: outcome.error,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParallelTask {
    task: String,
    max_steps: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedParallel {
    tasks: Vec<ParallelTask>,
    concurrency: usize,
    max_steps: usize,
}

/// Parseia os argumentos de `agent.parallel` sem tocar no daemon: cada item
/// de `tasks` é uma string ou `{task, max_steps?}`; vazias são ignoradas;
/// o resultado útil tem de ter 2..=8 tarefas de até 8 KiB. `max_steps`
/// (global e por tarefa) é clampado em `1..=subagent_max_steps`;
/// `concurrency` (default `max_subagents`) é clampado em
/// `1..=min(4, max_subagents)` e nunca acima do número de tarefas.
fn parse_parallel_tasks(
    args: &Value,
    subagent_max_steps: usize,
    max_subagents: usize,
) -> std::result::Result<ParsedParallel, String> {
    let cap_steps = subagent_max_steps.max(1) as u64;
    let global_max_steps = args
        .get("max_steps")
        .and_then(|v| v.as_u64())
        .unwrap_or(cap_steps)
        .clamp(1, cap_steps) as usize;
    let raw = args
        .get("tasks")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            "agent.parallel: parâmetro 'tasks' obrigatório (array de 2 a 8 tarefas)".to_string()
        })?;
    let mut tasks: Vec<ParallelTask> = Vec::new();
    for item in raw {
        let (text, per_task_steps) = match item {
            Value::String(s) => (s.trim().to_string(), None),
            Value::Object(obj) => {
                let text = obj
                    .get("task")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let steps = obj
                    .get("max_steps")
                    .and_then(|v| v.as_u64())
                    .map(|v| v.clamp(1, cap_steps) as usize);
                (text, steps)
            }
            _ => continue,
        };
        if text.is_empty() {
            continue;
        }
        if text.len() > PARALLEL_MAX_TASK_BYTES {
            return Err(format!(
                "agent.parallel: tarefa excede 8 KiB ({} bytes)",
                text.len()
            ));
        }
        tasks.push(ParallelTask {
            task: text,
            max_steps: per_task_steps.unwrap_or(global_max_steps),
        });
    }
    if tasks.len() < PARALLEL_MIN_TASKS {
        return Err(format!(
            "agent.parallel: informe de 2 a 8 tarefas (recebidas {} válida(s))",
            tasks.len()
        ));
    }
    if tasks.len() > PARALLEL_MAX_TASKS {
        return Err(format!(
            "agent.parallel: informe de 2 a 8 tarefas (recebidas {})",
            tasks.len()
        ));
    }
    let conc_cap = max_subagents.clamp(1, PARALLEL_MAX_CONCURRENCY) as u64;
    let requested = args
        .get("concurrency")
        .and_then(|v| v.as_u64())
        .unwrap_or(conc_cap)
        .clamp(1, conc_cap) as usize;
    let concurrency = requested.min(tasks.len());
    Ok(ParsedParallel {
        tasks,
        concurrency,
        max_steps: global_max_steps,
    })
}

/// Monta o retorno de `agent.parallel`: um bloco por tarefa (texto final
/// até 1500 chars), teto total de ~12 KiB. Se nenhuma tarefa concluiu, o
/// resultado é erro; caso contrário, sucesso com o resumo por tarefa.
fn format_parallel_outcomes(
    outcomes: &[ChildOutcome],
    concurrency: usize,
    max_steps: usize,
) -> ToolOutput {
    let completed = outcomes.iter().filter(|o| o.status == "completed").count();
    let failed = outcomes.iter().filter(|o| o.status == "failed").count();
    let cancelled = outcomes.iter().filter(|o| o.status == "cancelled").count();
    let mut content = format!(
        "agent.parallel: {} tarefa(s) — {completed} concluída(s), {failed} falhou(aram), {cancelled} cancelada(s) \
         (concorrência={concurrency}, teto de passos={max_steps}; o contexto interno dos subagentes não vaza — \
         só o texto final truncado de cada um)\n",
        outcomes.len()
    );
    for (i, o) in outcomes.iter().enumerate() {
        content.push('\n');
        content.push_str(&format!("## {}. {}", i + 1, o.status));
        if o.session.is_empty() {
            content.push_str(" · sessão=-");
        } else {
            content.push_str(&format!(" · sessão={}", o.session));
        }
        if o.run.is_empty() {
            content.push_str(" · run=-");
        } else {
            content.push_str(&format!(" · run={}", o.run));
        }
        content.push_str(&format!(" · passos={}", o.steps));
        if let Some(e) = &o.error {
            content.push_str(&format!(" · erro: {e}"));
        }
        content.push('\n');
        let text: String = o.text.chars().take(PARALLEL_PER_TASK_CHARS).collect();
        if text.trim().is_empty() {
            if o.status == "completed" || o.error.is_none() {
                content.push_str("(sem texto final)\n");
            }
        } else {
            content.push_str(&text);
            content.push('\n');
        }
    }
    kai_protocol::clip_text(&mut content, PARALLEL_TOTAL_BYTES);
    if completed == 0 {
        ToolOutput::err(content)
    } else {
        ToolOutput::ok(content)
    }
}

pub struct RunHost {
    pub app: Arc<App>,
    /// Configuração capturada no início da Run.
    pub live: Arc<crate::app::Live>,
    pub run_id: String,
    pub session_id: String,
    pub profile: Profile,
    pub provenance: String,
    pub current_action: Option<String>,
    pub cancel: Arc<AtomicBool>,
    /// `false` dentro de um subagente: profundidade 1 estrutural — o filho
    /// nem recebe as specs de `agent.spawn`/`agent.parallel` (ver
    /// `exec_agent_spawn`/`exec_agent_parallel` e o filtro em `run_child`).
    pub allow_spawn: bool,
    /// A local-only run keeps every child local: privacy travels with the turn.
    pub local_only: bool,
    /// Set when something that must be durable could not be persisted; the run
    /// then stops instead of acting without a traceable record.
    pub fatal: Option<String>,
}

impl RunHost {
    fn event(&self, kind: &str, payload: Value) {
        self.app.emit(&self.session_id, kind, payload);
    }

    fn finish_current(&mut self, out: &ToolOutput) {
        if let Some(aid) = self.current_action.take() {
            let _ = self.app.store.lock().unwrap().finish_action(
                &aid,
                if out.is_error { "error" } else { "ok" },
                "",
            );
        }
    }

    fn exec_skills_load(&self, args: &Value) -> ToolOutput {
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let skills = self.app.skills.lock().unwrap().clone();
        if name.is_empty() {
            return ToolOutput::err("skills.load: parâmetro 'name' obrigatório");
        }
        match crate::compose::find_skill(&skills, name) {
            Some(s) => ToolOutput::ok(crate::compose::skill_block(s).trim_start().to_string()),
            None => {
                let names = if skills.is_empty() {
                    "(nenhuma skill cadastrada)".to_string()
                } else {
                    skills
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                ToolOutput::err(format!(
                    "skills.load: skill desconhecida '{name}'. Disponíveis: {names}"
                ))
            }
        }
    }

    /// Executa `agent.spawn`: sub-run completa em sessão própria (perfil
    /// Job, aprovações negadas), respeitando o teto de passos. Volta ao pai
    /// só o texto final truncado + metadados; o contexto interno do filho
    /// não vaza (esse é o ganho de tokens). O miolo vive em `run_child`,
    /// compartilhado com `agent.parallel`.
    fn exec_agent_spawn(&mut self, action: &ProposedAction) -> ToolOutput {
        if !self.allow_spawn {
            return ToolOutput::err(
                "agent.spawn indisponível dentro de um subagente (profundidade máxima: 1)",
            );
        }
        let task = action
            .args
            .get("task")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if task.is_empty() {
            return ToolOutput::err("agent.spawn: parâmetro 'task' obrigatório e não vazio");
        }
        let cap = self.live.cfg.limits.subagent_max_steps.max(1) as u64;
        let max_steps = action
            .args
            .get("max_steps")
            .and_then(|v| v.as_u64())
            .unwrap_or(cap)
            .clamp(1, cap) as usize;

        // O spawn no pai fica auditado mesmo se o filho falhar (a ação do
        // pai em si já nasce via ActionProposed; aqui vão os metadados).
        // O callback de `run_child` grava isso assim que a sessão do filho
        // nasce, exatamente como antes do refactor.
        let app_audit = self.app.clone();
        let provenance = self.provenance.clone();
        let action_ref = self
            .current_action
            .clone()
            .unwrap_or_else(|| self.run_id.clone());
        let parent_run = self.run_id.clone();
        let task_chars = task.len();
        let on_created: ChildCreatedHook = Box::new(move |child_sid: &str| {
            let mut st = app_audit.store.lock().unwrap();
            let _ = st.audit(
                &provenance,
                &action_ref,
                "agent.spawn",
                &json!({"child_session": child_sid, "max_steps": max_steps, "parent_run": parent_run, "task_chars": task_chars}),
            );
        });

        let outcome = match run_child(
            self.app.clone(),
            self.live.clone(),
            self.cancel.clone(),
            &self.session_id,
            &self.run_id,
            self.local_only,
            task,
            max_steps,
            Some(on_created),
        ) {
            Ok(o) => o,
            Err(e) => return ToolOutput::err(format!("agent.spawn: {e}")),
        };

        let text = outcome.text.clone();
        let meta = format!(
            "\n[subagente sessão={} run={} passos={} teto={max_steps}]",
            outcome.session, outcome.run, outcome.steps
        );
        match &outcome.error {
            Some(e) => ToolOutput::err(format!(
                "subagente falhou ({e}){meta}\n{}",
                if text.is_empty() {
                    "(sem texto final)".to_string()
                } else {
                    text
                }
            )),
            None if text.trim().is_empty() => {
                ToolOutput::ok(format!("(subagente sem texto final){meta}"))
            }
            None => ToolOutput::ok(format!("{text}{meta}")),
        }
    }

    /// Executa `agent.parallel`: N subagentes independentes (mesmo
    /// isolamento de `agent.spawn`, via `run_child`) em ondas de
    /// `concurrency` threads. O cancel é o do pai: cancelar a run cancela
    /// os filhos em andamento (o core checa o mesmo token).
    fn exec_agent_parallel(&mut self, action: &ProposedAction) -> ToolOutput {
        if !self.allow_spawn {
            return ToolOutput::err(
                "agent.parallel indisponível dentro de um subagente (profundidade máxima: 1)",
            );
        }
        let parsed = match parse_parallel_tasks(
            &action.args,
            self.live.cfg.limits.subagent_max_steps,
            self.live.cfg.limits.max_subagents,
        ) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        {
            let mut st = self.app.store.lock().unwrap();
            let _ = st.audit(
                &self.provenance,
                self.current_action.as_deref().unwrap_or(&self.run_id),
                "agent.parallel",
                &json!({"tasks": parsed.tasks.len(), "concurrency": parsed.concurrency, "max_steps": parsed.max_steps, "parent_run": self.run_id}),
            );
        }
        let concurrency = parsed.concurrency;
        let global_max_steps = parsed.max_steps;
        let mut outcomes: Vec<ChildOutcome> = Vec::with_capacity(parsed.tasks.len());
        for wave in parsed.tasks.chunks(concurrency.max(1)) {
            // Ondas de `concurrency`: um escopo por onda, uma thread por
            // tarefa. Nada de `&mut self` nas threads — só clones de Arc.
            let wave_outcomes: Vec<ChildOutcome> = std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(wave.len());
                for pt in wave {
                    let app = self.app.clone();
                    let live = self.live.clone();
                    let cancel = self.cancel.clone();
                    let parent_session = self.session_id.clone();
                    let parent_run = self.run_id.clone();
                    let local_only = self.local_only;
                    let task = pt.task.clone();
                    let fallback_task = pt.task.clone();
                    let task_steps = pt.max_steps;
                    let handle = scope.spawn(move || {
                        let task_for_outcome = task.clone();
                        match run_child(
                            app,
                            live,
                            cancel,
                            &parent_session,
                            &parent_run,
                            local_only,
                            task,
                            task_steps,
                            None,
                        ) {
                            Ok(o) => o,
                            Err(e) => ChildOutcome {
                                task: task_for_outcome,
                                session: String::new(),
                                run: String::new(),
                                status: "failed".to_string(),
                                steps: 0,
                                text: String::new(),
                                error: Some(e.to_string()),
                            },
                        }
                    });
                    handles.push((fallback_task, handle));
                }
                let mut collected = Vec::with_capacity(handles.len());
                for (fallback_task, handle) in handles {
                    match handle.join() {
                        Ok(o) => collected.push(o),
                        Err(_) => collected.push(ChildOutcome {
                            task: fallback_task,
                            session: String::new(),
                            run: String::new(),
                            status: "failed".to_string(),
                            steps: 0,
                            text: String::new(),
                            error: Some("pânico no subagente".to_string()),
                        }),
                    }
                }
                collected
            });
            outcomes.extend(wave_outcomes);
        }
        let completed = outcomes.iter().filter(|o| o.status == "completed").count();
        let failed = outcomes.iter().filter(|o| o.status == "failed").count();
        let cancelled = outcomes.iter().filter(|o| o.status == "cancelled").count();
        self.event(
            "agent.parallel_finished",
            json!({"run_id": self.run_id, "tasks": outcomes.len(), "concurrency": concurrency, "max_steps": global_max_steps, "completed": completed, "failed": failed, "cancelled": cancelled, "counts": {"completed": completed, "failed": failed, "cancelled": cancelled}}),
        );
        format_parallel_outcomes(&outcomes, concurrency, global_max_steps)
    }

    fn compress_output(&self, tool: &str, out: ToolOutput) -> ToolOutput {
        use crate::config::HeadroomMode;
        if self.app.headroom_mode == HeadroomMode::Off {
            return out;
        }
        let cfg = kai_tokens::NativeCfg {
            min_tokens: self.app.headroom_min_tokens,
            max_items: 50,
        };
        let (result, backend) = match self.app.headroom_mode {
            HeadroomMode::External => match self.app.headroom_external() {
                Some(ext) => match ext.compress_text(&out.content) {
                    Ok(r) => (r, "external"),
                    Err(e) => {
                        if !self.app.headroom_warned.swap(true, Ordering::SeqCst) {
                            self.app.warn(format!(
                                "headroom externo indisponível ({e}); usando compressão nativa"
                            ));
                        }
                        (
                            kai_tokens::headroom::compress_native(&out.content, cfg),
                            "headroom-native",
                        )
                    }
                },
                None => (
                    kai_tokens::headroom::compress_native(&out.content, cfg),
                    "headroom-native",
                ),
            },
            _ => (
                kai_tokens::headroom::compress_native(&out.content, cfg),
                "headroom-native",
            ),
        };
        if !result.changed {
            return out;
        }
        let kind = result.kind.clone();
        let id = {
            let mut st = self.app.store.lock().unwrap();
            let id = st.store_original(tool, &out.content).unwrap_or_default();
            let _ = st.record_saving(
                &format!("headroom-{kind}"),
                tool,
                result.tokens_before,
                result.tokens_after,
            );
            id
        };
        self.event(
            "tokens.saved",
            serde_json::json!({
                "tool": tool, "kind": backend, "compressor": kind, "id": id,
                "before": result.tokens_before, "after": result.tokens_after,
            }),
        );
        let marker = format!(
            "\n[headroom:{kind} {id} comprimido {} -> {} tok; original via headroom.retrieve id={id} ou `kai tokens retrieve {id}`]",
            result.tokens_before, result.tokens_after
        );
        ToolOutput {
            content: format!("{}{marker}", result.text),
            is_error: out.is_error,
        }
    }
}

impl TurnHost for RunHost {
    fn emit(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::RunStarted { provider, model } => {
                self.event(
                    "provider.started",
                    json!({"run_id": self.run_id, "provider": provider, "model": model}),
                );
            }
            AgentEvent::TextDelta(text) => {
                self.event("text.delta", json!({"run_id": self.run_id, "text": text}));
            }
            AgentEvent::ThinkingDelta(text) => {
                self.event(
                    "thinking.delta",
                    json!({"run_id": self.run_id, "text": text}),
                );
            }
            AgentEvent::StepStarted(n) => {
                self.event("step", json!({"run_id": self.run_id, "step": n}));
            }
            AgentEvent::ActionProposed {
                tool,
                summary,
                verdict,
                reason,
                args,
            } => {
                let created = {
                    let mut st = self.app.store.lock().unwrap();
                    st.create_action(
                        &self.run_id,
                        &self.session_id,
                        &tool,
                        &summary,
                        &args,
                        &verdict,
                        &reason,
                        &self.provenance,
                    )
                };
                let action_id = match created {
                    Ok(id) => Some(id),
                    Err(e) => {
                        // No auditable action, no execution (ARCHITECTURE).
                        self.fatal = Some(format!(
                            "auditoria indisponível: ação '{}' não pôde ser persistida: {e}",
                            tool
                        ));
                        None
                    }
                };
                self.current_action = action_id.clone();
                self.event(
                    "tool.proposed",
                    json!({
                        "run_id": self.run_id, "action_id": action_id,
                        "tool": tool, "summary": summary, "verdict": verdict, "reason": reason
                    }),
                );
            }
            AgentEvent::ApprovalPending { .. } => {}
            AgentEvent::ActionDecided {
                tool,
                allowed,
                reason,
            } => {
                if let Some(id) = &self.current_action {
                    let mut st = self.app.store.lock().unwrap();
                    let _ = st.update_action_decision(
                        id,
                        if allowed { "approved" } else { "denied" },
                        &reason,
                    );
                }
                self.event("tool.decision", json!({"run_id": self.run_id, "tool": tool, "allowed": allowed, "reason": reason}));
            }
            AgentEvent::ToolResult {
                tool,
                output,
                is_error,
            } => {
                let mut clipped = output;
                kai_protocol::clip_text(&mut clipped, 8000);
                self.event(
                    "tool.result",
                    json!({"run_id": self.run_id, "tool": tool, "output": clipped, "is_error": is_error}),
                );
            }
            AgentEvent::Routed {
                route,
                source,
                confidence,
                chain,
                effort,
            } => {
                self.event(
                    "routing.decided",
                    json!({
                        "run_id": self.run_id, "route": route, "source": source,
                        "confidence": confidence, "chain": chain, "effort": effort
                    }),
                );
            }
            AgentEvent::Fallback { from, to, error } => {
                self.event(
                    "provider.fallback",
                    json!({"run_id": self.run_id, "from": from, "to": to, "error": error}),
                );
            }
            AgentEvent::Notice(msg) => {
                self.event("notice", json!({"run_id": self.run_id, "message": msg}));
            }
            AgentEvent::Usage { input, output } => {
                self.event(
                    "usage",
                    json!({"run_id": self.run_id, "input": input, "output": output}),
                );
            }
            AgentEvent::Error(msg) => {
                self.event(
                    "notice",
                    json!({"run_id": self.run_id, "level": "error", "message": msg}),
                );
            }
        }
    }

    fn approve(&mut self, action: &ProposedAction, reason: &str) -> Approval {
        if let Some(err) = self.fatal.as_ref() {
            return Approval {
                allowed: false,
                reason: format!("{err}; nada foi executado"),
            };
        }
        let action_id = self.current_action.clone().unwrap_or_default();
        let approval = {
            let mut st = self.app.store.lock().unwrap();
            st.create_approval(&action_id, &self.session_id, &action.tool, &action.summary)
        };
        let approval = match approval {
            Ok(a) => a,
            Err(e) => {
                return Approval {
                    allowed: false,
                    reason: format!("falha ao registrar aprovação: {e}"),
                };
            }
        };
        // Register the waiter *before* announcing: a fast client may decide the
        // instant it sees the event, and the decision must not be lost.
        let waiter = Arc::new(Waiter {
            state: std::sync::Mutex::new(None),
            cv: std::sync::Condvar::new(),
        });
        self.app
            .approvals
            .lock()
            .unwrap()
            .insert(approval.id.clone(), waiter.clone());

        self.event(
            "approval.requested",
            json!({
                "run_id": self.run_id,
                "approval_id": approval.id,
                "action_id": action_id,
                "tool": action.tool,
                "summary": action.summary,
            }),
        );
        self.app
            .notify_desktop("kAI Assistant: aprovação necessária", &action.summary);

        let timeout = Duration::from_secs(self.live.cfg.daemon.approval_timeout_secs.max(5));
        let deadline = Instant::now() + timeout;
        let mut decision: Option<WaiterDecision> = None;
        let mut timed_out = false;
        let mut cancelled = false;
        // A decision may have landed between registration and the wait.
        if let Ok(Some(a)) = self.app.store.lock().unwrap().approval(&approval.id) {
            if a.state != "pending" {
                decision = Some(WaiterDecision {
                    allowed: a.state == "approved",
                    by: a.decided_by,
                    scope: "once".into(),
                    reason: "decidido antes da espera".into(),
                });
            }
        }
        loop {
            if decision.is_some() {
                break;
            }
            if self.cancel.load(Ordering::SeqCst) {
                cancelled = true;
                break;
            }
            if Instant::now() >= deadline {
                timed_out = true;
                break;
            }
            let guard = waiter.state.lock().unwrap();
            if let Some(d) = guard.clone() {
                decision = Some(d);
                break;
            }
            let (guard, _) = waiter
                .cv
                .wait_timeout(guard, Duration::from_millis(300))
                .unwrap();
            if let Some(d) = guard.clone() {
                decision = Some(d);
                break;
            }
        }
        self.app.approvals.lock().unwrap().remove(&approval.id);

        let (allowed, by, scope_marker, final_reason) = match decision {
            Some(d) => {
                let marker = match d.scope.as_str() {
                    "always" | "session" => d.scope.clone(),
                    _ => "once".to_string(),
                };
                (
                    d.allowed,
                    d.by,
                    marker,
                    if d.allowed {
                        "aprovado".to_string()
                    } else {
                        "negado".to_string()
                    },
                )
            }
            None => {
                let why = if cancelled {
                    "run cancelada durante a aprovação"
                } else if timed_out {
                    "timeout de aprovação (fail-closed)"
                } else {
                    reason
                };
                let mut st = self.app.store.lock().unwrap();
                let _ = st.decide_approval(&approval.id, "denied", "system", "once");
                (
                    false,
                    "system".to_string(),
                    "once".to_string(),
                    why.to_string(),
                )
            }
        };
        {
            let mut st = self.app.store.lock().unwrap();
            let _ = st.update_action_decision(
                &action_id,
                if allowed { "approved" } else { "denied" },
                &final_reason,
            );
            let _ = st.audit(
                "approval",
                &action_id,
                if allowed { "approved" } else { "denied" },
                &json!({"by": by, "scope": scope_marker, "reason": final_reason}),
            );
        }
        if allowed && scope_marker != "once" {
            let (kind, pattern, _) = Policy::remember_for(action, "allow");
            match scope_marker.as_str() {
                "always" => {
                    let mut st = self.app.store.lock().unwrap();
                    let _ = st.remember_rule(&kind, &pattern, "allow");
                }
                "session" => {
                    self.app
                        .session_rules
                        .lock()
                        .unwrap()
                        .entry(self.session_id.clone())
                        .or_default()
                        .push((kind, pattern, "allow".into()));
                }
                _ => {}
            }
        }
        Approval {
            allowed,
            reason: final_reason,
        }
    }

    fn execute(&mut self, action: &ProposedAction) -> ToolOutput {
        if let Some(err) = self.fatal.as_ref() {
            return ToolOutput::err(format!("{err}; nada foi executado"));
        }
        // CCR retrieval is served from the local store, never compressed.
        if action.tool == "headroom.retrieve" {
            let id = action.args.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let out = match self.app.store.lock().unwrap().retrieve_original(id) {
                Ok(Some((_tool, original, _ts))) => ToolOutput::ok(original),
                Ok(None) => ToolOutput::err(format!("id não encontrado (ou expirado): {id}")),
                Err(e) => ToolOutput::err(format!("falha ao recuperar: {e}")),
            };
            if let Some(aid) = self.current_action.take() {
                let _ = self.app.store.lock().unwrap().finish_action(
                    &aid,
                    if out.is_error { "error" } else { "ok" },
                    "",
                );
            }
            return out;
        }

        // Skills sob demanda: o corpo completo só entra quando o modelo pede
        // (o system prompt carrega apenas o índice — ADR-0017).
        if action.tool == "skills.load" {
            let out = self.exec_skills_load(&action.args);
            self.finish_current(&out);
            return out;
        }

        // Subagentes delimitados: sessão/run próprios, perfil Job, sem as
        // specs de agent.spawn/agent.parallel no filho (profundidade 1).
        // `agent.spawn` é síncrono nesta thread: nenhum lock do store está
        // segurado durante a chamada ao modelo, e o filho roda na mesma
        // pilha — nada de esperar a si mesmo. `agent.parallel` abre threads
        // próprias em ondas, mas só com clones de Arc (ver `run_child`).
        if action.tool == "agent.spawn" {
            let out = self.exec_agent_spawn(action);
            self.finish_current(&out);
            return out;
        }
        if action.tool == "agent.parallel" {
            let out = self.exec_agent_parallel(action);
            self.finish_current(&out);
            return out;
        }

        // RTK transparent rewrite for eligible shell commands.
        let mut effective_args = action.args.clone();
        if action.tool == "shell.exec" {
            if let Some(rtk) = &self.app.rtk {
                if self.app.rtk_mode != kai_tokens::RtKMode::Off {
                    if let Some(orig) = action.args.get("command").and_then(|v| v.as_str()) {
                        if let Some(rewritten) = rtk.rewrite(orig) {
                            effective_args["command"] = serde_json::json!(rewritten);
                            self.event(
                                "tokens.rtk",
                                serde_json::json!({"tool": "shell.exec", "rewritten": rewritten}),
                            );
                        }
                    }
                }
            }
        }

        let out = if action.tool.starts_with("media.") {
            crate::media::exec_tool(&self.app, &action.tool, &effective_args)
        } else if action.tool.starts_with("mcp:") {
            match self.app.mcp.call(&action.tool, &action.args) {
                Ok((text, is_error)) => {
                    if is_error {
                        ToolOutput::err(text)
                    } else {
                        ToolOutput::ok(text)
                    }
                }
                Err(e) => ToolOutput::err(format!("MCP falhou: {e}")),
            }
        } else {
            kai_tools::execute(
                &action.tool,
                &effective_args,
                &self.live.workspace,
                &self.cancel,
            )
        };

        // Headroom compression of the result the model is about to read back.
        // Skips media tools (their outputs are paths/summaries, not payloads).
        let out = if action.tool.starts_with("media.") {
            out
        } else {
            self.compress_output(&action.tool, out)
        };

        if let Some(id) = self.current_action.take() {
            let mut clipped = out.content.clone();
            kai_protocol::clip_text(&mut clipped, 4000);
            let mut st = self.app.store.lock().unwrap();
            let _ = st.finish_action(&id, if out.is_error { "error" } else { "ok" }, &clipped);
        }
        out
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// Decided by a client; safe to call for approvals whose waiter died with a
/// daemon restart (the store still records the decision).
pub fn decide(app: &App, approval_id: &str, decision: &str, scope: &str, by: &str) -> Result<()> {
    let allowed = decision == "approve";
    let state = if allowed { "approved" } else { "denied" };
    let scope_norm = match scope {
        "always" | "session" => scope,
        _ => "once",
    };
    let changed = {
        let mut st = app.store.lock().unwrap();
        st.decide_approval(approval_id, state, by, scope_norm)?
    };
    if !changed {
        return Err(anyhow!(
            "aprovação já decidida ou inexistente: {approval_id}"
        ));
    }
    {
        let mut st = app.store.lock().unwrap();
        let approval = st.approval(approval_id)?;
        if let Some(a) = approval {
            let _ = st.audit(
                by,
                &a.action_id,
                state,
                &json!({"approval_id": approval_id, "scope": scope_norm}),
            );
        }
    }
    if let Some(waiter) = app.approvals.lock().unwrap().get(approval_id).cloned() {
        let mut guard = waiter.state.lock().unwrap();
        *guard = Some(WaiterDecision {
            allowed,
            by: by.to_string(),
            scope: scope_norm.to_string(),
            reason: format!("decisão de {by}"),
        });
        waiter.cv.notify_all();
    }
    Ok(())
}

/// Resolve a `Decision` for display (unused by the loop, useful for the TUI).
pub fn explain(decision: &Decision) -> String {
    format!("{:?}: {}", decision.verdict, decision.reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn outcome(
        status: &str,
        session: &str,
        run: &str,
        steps: usize,
        text: &str,
        error: Option<&str>,
    ) -> ChildOutcome {
        ChildOutcome {
            task: format!("tarefa {session}"),
            session: session.to_string(),
            run: run.to_string(),
            status: status.to_string(),
            steps,
            text: text.to_string(),
            error: error.map(str::to_string),
        }
    }

    #[test]
    fn parse_parallel_tasks_aceita_strings_e_objetos() {
        let parsed = parse_parallel_tasks(
            &json!({
                "tasks": [
                    "  pesquise A  ",
                    {"task": " pesquise B ", "max_steps": 12},
                    {"task": "pesquise C"}
                ],
                "max_steps": 5,
                "concurrency": 2
            }),
            24,
            4,
        )
        .unwrap();
        assert_eq!(parsed.tasks.len(), 3);
        assert_eq!(parsed.tasks[0].task, "pesquise A");
        assert_eq!(parsed.tasks[0].max_steps, 5, "string herda o teto global");
        assert_eq!(parsed.tasks[1].task, "pesquise B");
        assert_eq!(parsed.tasks[1].max_steps, 12, "objeto traz o próprio teto");
        assert_eq!(parsed.tasks[2].max_steps, 5);
        assert_eq!(parsed.max_steps, 5);
        assert_eq!(parsed.concurrency, 2);
    }

    #[test]
    fn parse_parallel_tasks_ignora_vazias_e_rejeita_contagens() {
        // Ausente, não-array, vazio, 1 válida e só-vazias: erro.
        assert!(parse_parallel_tasks(&json!({}), 24, 4).is_err());
        assert!(parse_parallel_tasks(&json!({"tasks": "não é array"}), 24, 4).is_err());
        assert!(parse_parallel_tasks(&json!({"tasks": []}), 24, 4).is_err());
        assert!(parse_parallel_tasks(&json!({"tasks": ["só uma"]}), 24, 4).is_err());
        assert!(
            parse_parallel_tasks(
                &json!({"tasks": ["   ", {"task": ""}, {"outro": 1}, 42]}),
                24,
                4
            )
            .is_err(),
            "só tarefas vazias/ inválidas não contam"
        );
        // Vazias no meio são ignoradas, as válidas ficam.
        let parsed = parse_parallel_tasks(
            &json!({"tasks": ["", "pesquise A", "  ", "pesquise B"]}),
            24,
            4,
        )
        .unwrap();
        assert_eq!(parsed.tasks.len(), 2);
        // 9 válidas: erro.
        let nine: Vec<String> = (1..=9).map(|i| format!("tarefa {i}")).collect();
        assert!(parse_parallel_tasks(&json!({"tasks": nine}), 24, 4).is_err());
    }

    #[test]
    fn parse_parallel_tasks_rejeita_tarefa_maior_que_8_kib() {
        let grande = "x".repeat(8 * 1024 + 1);
        let err =
            parse_parallel_tasks(&json!({"tasks": ["pesquise A", grande]}), 24, 4).unwrap_err();
        assert!(err.contains("8 KiB"), "{err}");
        // Exatamente 8 KiB passa.
        let limite = "x".repeat(8 * 1024);
        assert!(parse_parallel_tasks(&json!({"tasks": ["pesquise A", limite]}), 24, 4).is_ok());
    }

    #[test]
    fn parse_parallel_tasks_clampa_max_steps_e_concurrency() {
        // Teto global e por tarefa clampados em 1..=subagent_max_steps.
        let parsed = parse_parallel_tasks(
            &json!({
                "tasks": [
                    {"task": "a", "max_steps": 999},
                    {"task": "b", "max_steps": 0},
                    "c"
                ],
                "max_steps": 999
            }),
            24,
            4,
        )
        .unwrap();
        assert_eq!(parsed.max_steps, 24);
        assert_eq!(parsed.tasks[0].max_steps, 24);
        assert_eq!(parsed.tasks[1].max_steps, 1);
        assert_eq!(parsed.tasks[2].max_steps, 24);
        // Default de max_steps é o teto configurado (24), não 6.
        let parsed = parse_parallel_tasks(&json!({"tasks": ["a", "b"]}), 24, 4).unwrap();
        assert_eq!(parsed.max_steps, 24);
        assert_eq!(parsed.tasks[0].max_steps, 24);
        // Concorrência: clamp 1..=min(4, max_subagents) e <= nº de tarefas.
        let parsed = parse_parallel_tasks(
            &json!({"tasks": ["a", "b", "c", "d"], "concurrency": 99}),
            24,
            2,
        )
        .unwrap();
        assert_eq!(parsed.concurrency, 2, "limitada por max_subagents");
        let parsed =
            parse_parallel_tasks(&json!({"tasks": ["a", "b"], "concurrency": 4}), 24, 4).unwrap();
        assert_eq!(parsed.concurrency, 2, "nunca acima de tasks.len()");
        let parsed =
            parse_parallel_tasks(&json!({"tasks": ["a", "b", "c"], "concurrency": 0}), 24, 4)
                .unwrap();
        assert_eq!(parsed.concurrency, 1);
        // Default de concorrência = max_subagents (clampado pelo nº de tarefas).
        let parsed = parse_parallel_tasks(&json!({"tasks": ["a", "b", "c"]}), 24, 4).unwrap();
        assert_eq!(parsed.concurrency, 3);
    }

    #[test]
    fn format_parallel_outcomes_misto_e_ok_todos_falhando_e_erro() {
        let misto = vec![
            outcome("completed", "ses_1", "run_1", 7, "resultado A", None),
            outcome("failed", "ses_2", "run_2", 3, "", Some("boom")),
            outcome("cancelled", "ses_3", "run_3", 1, "", None),
        ];
        let out = format_parallel_outcomes(&misto, 2, 24);
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("3 tarefa(s)"), "{}", out.content);
        assert!(
            out.content
                .contains("## 1. completed · sessão=ses_1 · run=run_1 · passos=7"),
            "{}",
            out.content
        );
        assert!(out.content.contains("resultado A"), "{}", out.content);
        assert!(
            out.content
                .contains("## 2. failed · sessão=ses_2 · run=run_2 · passos=3 · erro: boom"),
            "{}",
            out.content
        );
        assert!(
            out.content.contains("não vaza"),
            "cabeçalho deixa explícito que o contexto interno não vaza: {}",
            out.content
        );

        let tudo_falhou = vec![
            outcome("failed", "ses_1", "run_1", 2, "", Some("boom")),
            outcome("failed", "", "", 0, "", Some("pânico no subagente")),
        ];
        let out = format_parallel_outcomes(&tudo_falhou, 2, 24);
        assert!(out.is_error, "{}", out.content);
        assert!(
            out.content.contains("pânico no subagente"),
            "{}",
            out.content
        );
    }

    #[test]
    fn format_parallel_outcomes_trunca_por_tarefa_e_no_total() {
        let longa = "x".repeat(2000);
        let outcomes = vec![outcome("completed", "ses_1", "run_1", 1, &longa, None)];
        let out = format_parallel_outcomes(&outcomes, 1, 24);
        assert!(
            !out.content.contains(&"x".repeat(1501)),
            "texto por tarefa limitado a 1500 chars"
        );
        let muitas: Vec<ChildOutcome> = (0..8)
            .map(|i| {
                outcome(
                    "completed",
                    &format!("ses_{i}"),
                    &format!("run_{i}"),
                    1,
                    &longa,
                    None,
                )
            })
            .collect();
        let out = format_parallel_outcomes(&muitas, 4, 24);
        assert!(
            out.content.len() <= 12 * 1024,
            "teto total ~12 KiB, veio {}",
            out.content.len()
        );
    }

    #[test]
    fn session_workspace_usa_o_projeto_e_cai_para_o_global() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let base = std::env::temp_dir().join(format!(
            "kai-run-workspace-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let ws = base.join("ws");
        let proj = base.join("proj-b");
        std::fs::create_dir_all(&proj).unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.daemon.notify = false;
        cfg.workspace = Some(ws.display().to_string());
        cfg.projects = vec![crate::config::ProjectCfg {
            name: "proj-b".into(),
            path: proj.display().to_string(),
        }];
        let app = App::new(cfg, base.join("kai.sock"), base.join("kai.db")).unwrap();
        let live = app.live();
        let canon_proj = proj.canonicalize().unwrap();
        let sessao = |cwd: &str| SessionInfo {
            cwd: cwd.to_string(),
            ..Default::default()
        };
        // cwd válido de projeto cadastrado → o projeto.
        assert_eq!(
            session_workspace(&app, &sessao(&canon_proj.display().to_string()), &live),
            canon_proj
        );
        // cwd vazio → workspace global.
        assert_eq!(session_workspace(&app, &sessao(""), &live), live.workspace);
        // cwd igual ao workspace global → ele mesmo, canonicalizado.
        assert_eq!(
            session_workspace(&app, &sessao(&ws.display().to_string()), &live),
            ws.canonicalize().unwrap()
        );
        // cwd fora do workspace e dos projetos → global (fail-safe).
        let fora = base.join("fora");
        std::fs::create_dir_all(&fora).unwrap();
        assert_eq!(
            session_workspace(&app, &sessao(&fora.display().to_string()), &live),
            live.workspace
        );
        // cwd removido → global.
        std::fs::remove_dir_all(&proj).unwrap();
        assert_eq!(
            session_workspace(&app, &sessao(&canon_proj.display().to_string()), &live),
            live.workspace
        );
        // O prompt da sessão anuncia o projeto, não o workspace global.
        let prompt = app.system_prompt_at(Profile::Interactive, &canon_proj);
        assert!(
            prompt.contains(&format!("Workspace: {}", canon_proj.display())),
            "{prompt}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn panico_na_thread_da_run_libera_a_sessao() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let base = std::env::temp_dir().join(format!(
            "kai-run-panico-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.daemon.notify = false;
        cfg.workspace = Some(ws.display().to_string());
        let app = App::new(cfg, base.join("kai.sock"), base.join("kai.db")).unwrap();
        let session = app
            .store
            .lock()
            .unwrap()
            .create_session("teste pânico", &ws.display().to_string(), "interactive")
            .unwrap();
        let nova_pedido = |prompt: &str, request_id: &str| RunRequest {
            session_id: session.id.clone(),
            prompt: prompt.to_string(),
            profile: Profile::Interactive,
            provenance: "teste".to_string(),
            attachments: Vec::new(),
            local_only: false,
            request_id: Some(request_id.to_string()),
            job_id: None,
            controller: None,
        };
        let aceita = spawn_run(
            app.clone(),
            nova_pedido(&format!("{TEST_PANIC_MARKER} olá"), "req-panico-14"),
        )
        .unwrap();
        let esperar_fim = |run_id: &str| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let ocupada = app.store.lock().unwrap().running_run(&session.id).unwrap();
                let tem_token = app.runs.lock().unwrap().contains_key(run_id);
                if ocupada.is_none() && !tem_token {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "run {run_id} não terminou: ocupada={ocupada:?} token={tem_token}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        esperar_fim(&aceita.run_id);

        // (a) A sessão não está mais `running`: a linha virou `failed` com a
        // mensagem do panic no erro.
        let run = app
            .store
            .lock()
            .unwrap()
            .get_run(&aceita.run_id)
            .unwrap()
            .unwrap();
        assert_eq!(run.status, "failed", "erro={}", run.error);
        assert!(
            run.error.contains("pânico de teste injetado"),
            "{}",
            run.error
        );
        // (b) O token saiu de `app.runs` (o laço acima também exige isso).
        assert!(!app.runs.lock().unwrap().contains_key(&aceita.run_id));
        // (c) O evento terminal `run.error` foi persistido com a mensagem.
        let eventos = app
            .store
            .lock()
            .unwrap()
            .events_since(Some(&session.id), 0, 100)
            .unwrap();
        assert!(
            eventos.iter().any(|e| {
                e.kind == "run.error"
                    && e.payload["run_id"].as_str() == Some(aceita.run_id.as_str())
                    && e.payload["error"]
                        .as_str()
                        .is_some_and(|erro| erro.contains("pânico de teste injetado"))
            }),
            "eventos={}",
            eventos
                .iter()
                .map(|e| e.kind.as_str())
                .collect::<Vec<_>>()
                .join(",")
        );
        // (d) Uma nova run na mesma sessão é aceita e termina.
        let aceita2 = spawn_run(app.clone(), nova_pedido("olá de novo", "req-panico-14b"))
            .expect("sessão liberada aceita uma nova run");
        esperar_fim(&aceita2.run_id);
        let _ = std::fs::remove_dir_all(&base);
    }
}

//! Turns a `kai-core` turn into persisted, governed reality:
//! events in the log, rows in the store, approvals that block, tools that run.

use crate::app::{App, Waiter, WaiterDecision};
use anyhow::{anyhow, Result};
use kai_core::{run_turn, AgentEvent, Approval, Profile, TurnHost, TurnInput};
use kai_policy::{Decision, Policy, ProposedAction};
use kai_providers::{Block, Message, RunMeta};
use kai_tools::ToolOutput;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn spawn_run(
    app: Arc<App>,
    session_id: String,
    prompt: String,
    profile: Profile,
    provenance: String,
    attachments: Vec<Block>,
    // `(provedor, modelo)` pedidos pelo cliente para este turno, se houver.
    model_override: Option<(String, String)>,
    // Esforço de raciocínio por turno (`low`/`medium`/`high`), se houver.
    reasoning_effort: Option<String>,
) -> Result<String> {
    {
        let st = app.store.lock().unwrap();
        if let Some(run) = st.running_run(&session_id)? {
            return Err(anyhow!("sessão ocupada: run {run} em andamento"));
        }
    }
    let stored_prompt = {
        let mut text = prompt.clone();
        for a in &attachments {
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
    let run_id = {
        let mut st = app.store.lock().unwrap();
        let run_id = st.create_run(&session_id, "")?;
        st.append_turn(&session_id, "user", &stored_prompt)?;
        run_id
    };
    app.emit(
        &session_id,
        "run.started",
        json!({"run_id": run_id, "profile": format!("{profile:?}"), "prompt": prompt,
               "model": model_override.as_ref().map(|(p, m)| format!("{p}/{m}")),
               "reasoning_effort": reasoning_effort.as_ref()}),
    );
    let cancel = Arc::new(AtomicBool::new(false));
    app.runs
        .lock()
        .unwrap()
        .insert(run_id.clone(), cancel.clone());
    let app2 = app.clone();
    let rid = run_id.clone();
    std::thread::spawn(move || {
        execute_run(
            app2,
            rid,
            session_id,
            prompt,
            profile,
            provenance,
            cancel,
            attachments,
            model_override,
            reasoning_effort,
        );
    });
    Ok(run_id)
}

#[allow(clippy::too_many_arguments)]
fn execute_run(
    app: Arc<App>,
    run_id: String,
    session_id: String,
    prompt: String,
    profile: Profile,
    provenance: String,
    cancel: Arc<AtomicBool>,
    attachments: Vec<Block>,
    model_override: Option<(String, String)>,
    reasoning_effort: Option<String>,
) {
    // A Run inteira usa esta visão da configuração, mesmo que haja reload no meio.
    let live = app.live();
    let session = match app.store.lock().unwrap().get_session(&session_id) {
        Ok(Some(s)) => s,
        _ => {
            app.runs.lock().unwrap().remove(&run_id);
            return;
        }
    };
    let turns = app
        .store
        .lock()
        .unwrap()
        .turns(&session_id)
        .unwrap_or_default();
    let mut history: Vec<Message> = Vec::new();
    for (idx, t) in turns.iter().enumerate() {
        if idx + 1 == turns.len() && t.role == "user" && t.content.starts_with(prompt.trim()) {
            continue; // the core appends the current prompt itself
        }
        match t.role.as_str() {
            "user" => history.push(Message::user(t.content.clone())),
            "assistant" => history.push(Message::assistant(vec![Block::text(t.content.clone())])),
            _ => {}
        }
    }
    let tools = app.tools();
    let policy = app.policy_context(profile, Some(&session_id));
    let needs_vision = attachments.iter().any(|b| b.is_image());
    let needs_audio = attachments.iter().any(|b| b.is_audio());
    let input = TurnInput {
        system: app.system_prompt(profile),
        history,
        summary: session.summary.clone(),
        prompt: prompt.clone(),
        attachments,
        tools,
        meta: RunMeta {
            task_type: None,
            local_only: false,
            needs_tools: true,
            needs_vision,
            needs_audio_input: needs_audio,
            needs_image_output: false,
        },
        policy,
        model_override,
        reasoning_effort,
    };
    let mut host = RunHost {
        app: app.clone(),
        live: live.clone(),
        run_id: run_id.clone(),
        session_id: session_id.clone(),
        profile,
        provenance,
        current_action: None,
        cancel: cancel.clone(),
        allow_spawn: true,
    };
    let outcome = run_turn(&live.agent_cfg, &live.registry, input, &mut host);

    {
        let mut st = app.store.lock().unwrap();
        if !outcome.text.trim().is_empty() {
            let _ = st.append_turn(&session_id, "assistant", &outcome.text);
        }
        if let Some(summary) = &outcome.summary {
            let _ = st.set_summary(&session_id, summary);
        }
        let status = if outcome.cancelled {
            "cancelled"
        } else if outcome.error.is_some() {
            "failed"
        } else {
            "completed"
        };
        let _ = st.finish_run(
            &run_id,
            status,
            outcome.error.as_deref().unwrap_or(""),
            outcome.usage.input as i64,
            outcome.usage.output as i64,
        );
    }
    if let Some(err) = &outcome.error {
        app.emit(
            &session_id,
            "run.error",
            json!({"run_id": run_id, "error": err}),
        );
    } else {
        app.emit(
            &session_id,
            "run.finished",
            json!({
                "run_id": run_id,
                "status": "completed",
                "text": outcome.text,
                "steps": outcome.steps,
                "tokens_in": outcome.usage.input,
                "tokens_out": outcome.usage.output,
            }),
        );
    }
    app.runs.lock().unwrap().remove(&run_id);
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
    /// nem recebe a spec de `agent.spawn` (ver `exec_agent_spawn`).
    pub allow_spawn: bool,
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
        let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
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
                    skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")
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
    /// não vaza (esse é o ganho de tokens).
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
        let max_steps = action
            .args
            .get("max_steps")
            .and_then(|v| v.as_u64())
            .unwrap_or(6)
            .clamp(1, 12) as usize;

        let child_sid = {
            let mut st = self.app.store.lock().unwrap();
            let short: String = task.chars().take(40).collect();
            match st.create_session(
                &format!("subagente: {short}"),
                &self.live.workspace.display().to_string(),
                "job",
            ) {
                Ok(s) => s.id,
                Err(e) => return ToolOutput::err(format!("agent.spawn: sessão do subagente falhou: {e}")),
            }
        };
        // O spawn no pai fica auditado mesmo se o filho falhar (a ação do
        // pai em si já nasce via ActionProposed; aqui vão os metadados).
        {
            let mut st = self.app.store.lock().unwrap();
            let _ = st.audit(
                &self.provenance,
                self.current_action.as_deref().unwrap_or(&self.run_id),
                "agent.spawn",
                &json!({"child_session": child_sid, "max_steps": max_steps, "parent_run": self.run_id, "task_chars": task.len()}),
            );
        }
        let child_run_id = {
            let mut st = self.app.store.lock().unwrap();
            match st.create_run(&child_sid, "") {
                Ok(id) => {
                    let _ = st.append_turn(&child_sid, "user", &task);
                    id
                }
                Err(e) => {
                    return ToolOutput::err(format!("agent.spawn: run do subagente falhou: {e}"));
                }
            }
        };
        self.event(
            "agent.spawned",
            json!({"run_id": self.run_id, "child_session": child_sid, "child_run": child_run_id, "max_steps": max_steps}),
        );

        let child_tools: Vec<kai_core::ToolSpec> = self
            .app
            .tools()
            .into_iter()
            .filter(|t| t.name != "agent.spawn")
            .collect();
        let mut child_cfg = self.live.agent_cfg.clone();
        child_cfg.max_steps = max_steps;
        // O teto da delegação prevalece sobre o modo dinâmico: o filho
        // nunca estende além dos `max_steps` pedidos pelo pai.
        child_cfg.hard_max_steps = child_cfg.hard_max_steps.min(max_steps);
        let input = TurnInput {
            system: self.app.system_prompt(Profile::Job),
            history: Vec::new(),
            summary: String::new(),
            prompt: task,
            attachments: Vec::new(),
            tools: child_tools,
            meta: RunMeta {
                task_type: None,
                local_only: false,
                needs_tools: true,
                needs_vision: false,
                needs_audio_input: false,
                needs_image_output: false,
            },
            policy: self.app.policy_context(Profile::Job, Some(&child_sid)),
            // Subagente roda na rota padrão, sem herdar o override do pai.
            model_override: None,
            reasoning_effort: None,
        };
        let mut child_host = RunHost {
            app: self.app.clone(),
            live: self.live.clone(),
            run_id: child_run_id.clone(),
            session_id: child_sid.clone(),
            profile: Profile::Job,
            provenance: format!("agent.spawn:{}", self.run_id),
            current_action: None,
            cancel: self.cancel.clone(),
            allow_spawn: false,
        };
        let outcome = run_turn(&child_cfg, &self.live.registry, input, &mut child_host);

        {
            let mut st = self.app.store.lock().unwrap();
            if !outcome.text.trim().is_empty() {
                let _ = st.append_turn(&child_sid, "assistant", &outcome.text);
            }
            let status = if outcome.cancelled {
                "cancelled"
            } else if outcome.error.is_some() {
                "failed"
            } else {
                "completed"
            };
            let _ = st.finish_run(
                &child_run_id,
                status,
                outcome.error.as_deref().unwrap_or(""),
                outcome.usage.input as i64,
                outcome.usage.output as i64,
            );
        }
        self.event(
            "agent.spawn_finished",
            json!({"run_id": self.run_id, "child_session": child_sid, "child_run": child_run_id, "steps": outcome.steps, "status": if outcome.cancelled { "cancelled" } else if outcome.error.is_some() { "failed" } else { "completed" }}),
        );

        let text: String = outcome.text.chars().take(4000).collect();
        let meta = format!(
            "\n[subagente sessão={child_sid} run={child_run_id} passos={} teto={max_steps}]",
            outcome.steps
        );
        match &outcome.error {
            Some(e) => ToolOutput::err(format!(
                "subagente falhou ({e}){meta}\n{}",
                if text.is_empty() { "(sem texto final)".to_string() } else { text }
            )),
            None if text.trim().is_empty() => {
                ToolOutput::ok(format!("(subagente sem texto final){meta}"))
            }
            None => ToolOutput::ok(format!("{text}{meta}")),
        }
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
                let action_id = {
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
                    .ok()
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
                if clipped.len() > 8000 {
                    truncate_to_boundary(&mut clipped, 8000);
                    clipped.push_str("\n[... truncado ...]");
                }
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
            } => {
                self.event(
                    "routing.decided",
                    json!({
                        "run_id": self.run_id, "route": route, "source": source,
                        "confidence": confidence, "chain": chain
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
            AgentEvent::LimitsExtended {
                reason,
                step,
                spent,
                steps_limit,
                budget_limit,
            } => {
                self.event(
                    "limits.extended",
                    json!({
                        "run_id": self.run_id,
                        "reason": reason,
                        "step": step,
                        "spent": spent,
                        "steps_limit": steps_limit,
                        "budget_limit": budget_limit,
                    }),
                );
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

        // Subagente delimitado: sessão/run próprios, perfil Job, sem a spec
        // de agent.spawn no filho. Síncrono nesta thread: nenhum lock do
        // store está segurado durante a chamada ao modelo, e o filho roda na
        // mesma pilha — nada de esperar a si mesmo.
        if action.tool == "agent.spawn" {
            let out = self.exec_agent_spawn(action);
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
            match self.app.mcp.lock().unwrap().call(&action.tool, &action.args) {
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
            let sandbox = kai_tools::ShellSandbox {
                enabled: self.live.cfg.shell.sandbox_bwrap,
                network: self.live.cfg.shell.sandbox_network,
                binary: self.live.cfg.shell.bwrap_binary.clone(),
            };
            kai_tools::execute_with(
                &action.tool,
                &effective_args,
                &self.live.workspace,
                &self.cancel,
                &sandbox,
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
            if clipped.len() > 4000 {
                truncate_to_boundary(&mut clipped, 4000);
            }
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

/// Trunca em `max` bytes sem partir um caractere UTF-8 (`String::truncate`
/// entraria em pânico se `max` caísse no meio de um caractere).
fn truncate_to_boundary(s: &mut String, max: usize) {
    if s.len() <= max {
        return;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
}

#[cfg(test)]
mod tests {
    use super::truncate_to_boundary;

    #[test]
    fn truncate_respects_utf8_boundary() {
        // 'ç' ocupa 2 bytes: 8000 ímpar cairia no meio do caractere.
        let mut s = "a".repeat(7999) + "ççç";
        truncate_to_boundary(&mut s, 8000);
        assert_eq!(s.len(), 7999);
        let mut short = "abc".to_string();
        truncate_to_boundary(&mut short, 8000);
        assert_eq!(short, "abc");
    }
}

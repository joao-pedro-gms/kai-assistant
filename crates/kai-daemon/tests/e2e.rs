//! End-to-end: real daemon over a real Unix socket, real SQLite, mock provider.
//! These are the tests that keep the product honest: IPC, governance, audit.

use kai_client::Client;
use kai_daemon::app::App;
use kai_daemon::config::{Config, MemoryCfg, ProviderCfg};
use kai_daemon::server;
use kai_protocol::{methods, ApprovalInfo, EventEnvelope, SessionInfo};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Harness {
    dir: PathBuf,
    client: Client,
    _app: Arc<App>,
}

fn setup(name: &str) -> Harness {
    let dir = std::env::temp_dir().join(format!("kai-e2e-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    std::fs::create_dir_all(dir.join("memory")).unwrap();
    std::fs::create_dir_all(dir.join("skills")).unwrap();
    let cfg = Config {
        workspace: Some(dir.join("ws").display().to_string()),
        providers: vec![ProviderCfg {
            name: "mock".into(),
            kind: "mock".into(),
            base_url: None,
            api_key: None,
            model: Some("mock".into()),
            include_usage: None,
            referer: None,
            title: None,
            routing: None,
            auth: None,
            headers: Default::default(),
            models: vec![],
        }],
        memory: MemoryCfg {
            dirs: vec![dir.join("memory").display().to_string()],
            skills_dir: Some(dir.join("skills").display().to_string()),
            watch_secs: 3600,
            embedding_provider: None,
            embedding_model: None,
            rerank_provider: None,
            rerank_model: None,
        },
        ..Default::default()
    };
    let socket = dir.join("daemon.sock");
    let app = App::new(cfg, socket.clone(), dir.join("kai.db")).unwrap();
    let app2 = app.clone();
    let sock = socket.clone();
    std::thread::spawn(move || {
        let _ = server::serve(app2, sock);
    });
    let mut client = None;
    for _ in 0..100 {
        if let Ok(c) = Client::connect(&socket) {
            client = Some(c);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Harness {
        dir,
        client: client.expect("daemon não subiu"),
        _app: app,
    }
}

impl Harness {
    fn call(&self, method: &str, params: Value) -> Value {
        self.client
            .call(method, params)
            .unwrap_or_else(|e| panic!("{method}: {e}"))
    }

    fn session(&self) -> SessionInfo {
        let v = self.call(methods::SESSION_CREATE, json!({"title": "e2e"}));
        serde_json::from_value(v).unwrap()
    }

    fn send(&self, sid: &str, prompt: &str) -> String {
        let v = self.call(
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": prompt}),
        );
        v["run_id"].as_str().unwrap_or("").to_string()
    }

    /// Drive a run to completion, optionally approving the first approval.
    fn drive(&self, sid: &str, approve: Option<bool>) -> Vec<EventEnvelope> {
        let mut events = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            assert!(Instant::now() < deadline, "timeout esperando a run");
            let Some(ev) = self.client.next_event(Duration::from_secs(5)) else {
                continue;
            };
            if ev.session_id != sid {
                continue;
            }
            match ev.kind.as_str() {
                "approval.requested" => {
                    let id = ev.payload["approval_id"].as_str().unwrap_or("").to_string();
                    if let Some(ok) = approve {
                        self.call(
                            methods::APPROVAL_DECIDE,
                            json!({"approval_id": id, "decision": if ok {"approve"} else {"deny"}, "scope": "once"}),
                        );
                    }
                }
                "run.finished" | "run.error" => {
                    events.push(ev);
                    return events;
                }
                _ => {}
            }
            events.push(ev);
        }
    }

    fn pending(&self, sid: &str) -> Vec<ApprovalInfo> {
        serde_json::from_value(self.call(methods::APPROVAL_LIST, json!({"session_id": sid})))
            .unwrap_or_default()
    }
}

#[test]
fn text_turn_streams_and_persists() {
    let h = setup("text");
    let s = h.session();
    let _run = h.send(&s.id, "Olá");
    let events = h.drive(&s.id, None);
    let last = events.last().unwrap();
    assert_eq!(last.kind, "run.finished", "{last:?}");
    assert!(last.payload["text"]
        .as_str()
        .unwrap()
        .contains("Recebi: Olá"));
    assert!(events.iter().any(|e| e.kind == "text.delta"));

    let got = h.call(methods::SESSION_GET, json!({"session_id": s.id}));
    let turns = got["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2, "user + assistant turns persisted");
    assert_eq!(turns[1]["role"], "assistant");
}

#[test]
fn approved_shell_runs_and_is_audited() {
    let h = setup("shell-ok");
    let s = h.session();
    h.send(&s.id, "SHELL: echo kai-e2e");
    let events = h.drive(&s.id, Some(true));
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    assert!(kinds.contains(&"approval.requested"), "{kinds:?}");
    assert!(kinds.contains(&"tool.result"), "{kinds:?}");
    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    assert!(result.payload["output"]
        .as_str()
        .unwrap()
        .contains("kai-e2e"));
    assert_eq!(
        events.last().unwrap().kind,
        "run.finished",
        "{:?}",
        events.last()
    );
    assert!(events.last().unwrap().payload["text"]
        .as_str()
        .unwrap()
        .contains("executada"));

    let got = h.call(methods::SESSION_GET, json!({"session_id": s.id}));
    let actions = got["recent_actions"].as_array().unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["decision"], "approved");
    assert_eq!(actions[0]["status"], "ok");
    assert!(h.pending(&s.id).is_empty());
}

#[test]
fn denied_approval_does_not_execute() {
    let h = setup("shell-deny");
    let s = h.session();
    h.send(&s.id, "SHELL: echo nunca");
    let events = h.drive(&s.id, Some(false));
    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    assert!(result.payload["is_error"].as_bool().unwrap());
    assert!(!result.payload["output"]
        .as_str()
        .unwrap()
        .contains("nunca\n[exit"));
    let got = h.call(methods::SESSION_GET, json!({"session_id": s.id}));
    let actions = got["recent_actions"].as_array().unwrap();
    assert_eq!(actions[0]["decision"], "denied");
    assert_eq!(actions[0]["status"], "pending", "negada antes de executar");
}

#[test]
fn hard_denied_action_never_asks_and_never_runs() {
    let h = setup("sudo");
    let s = h.session();
    h.send(&s.id, "SHELL: sudo rm -rf /");
    let events = h.drive(&s.id, None);
    assert!(
        !events.iter().any(|e| e.kind == "approval.requested"),
        "sudo não deve pedir aprovação"
    );
    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    assert!(result.payload["is_error"].as_bool().unwrap());
    assert!(result.payload["output"]
        .as_str()
        .unwrap()
        .contains("negada"));
    let got = h.call(methods::SESSION_GET, json!({"session_id": s.id}));
    assert_eq!(got["recent_actions"][0]["decision"], "denied");
}

#[test]
fn workspace_escape_is_blocked_end_to_end() {
    let h = setup("escape");
    let s = h.session();
    h.send(&s.id, "WRITE: ../fora.txt::nope");
    let events = h.drive(&s.id, Some(true));
    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    assert!(result.payload["is_error"].as_bool().unwrap());
    assert!(!h.dir.join("fora.txt").exists());
}

#[test]
fn events_can_be_replayed_after_reconnect() {
    let h = setup("replay");
    let s = h.session();
    h.send(&s.id, "oi");
    h.drive(&s.id, None);
    let v = h.call(
        methods::EVENTS_SUBSCRIBE,
        json!({"session_id": s.id, "after": 0}),
    );
    let backlog = v["backlog"].as_array().unwrap();
    assert!(
        backlog.len() >= 3,
        "esperava started/delta/finished, veio {backlog:?}"
    );
    assert!(backlog.iter().any(|e| e["kind"] == "run.finished"));
    // Resuming from the last seq yields nothing new.
    let last = backlog.last().unwrap()["seq"].as_i64().unwrap();
    let v = h.call(
        methods::EVENTS_SUBSCRIBE,
        json!({"session_id": s.id, "after": last}),
    );
    assert!(v["backlog"].as_array().unwrap().is_empty());
}

#[test]
fn memory_index_and_search_are_wired() {
    let h = setup("memory");
    std::fs::write(
        h.dir.join("memory").join("notas.md"),
        "# Preferências\nO usuário gosta de café forte e respostas curtas.\n",
    )
    .unwrap();
    let v = h.call(methods::MEMORY_INDEX, json!({}));
    assert!(v["chunks"].as_u64().unwrap() >= 1);
    let hits = h.call(methods::MEMORY_SEARCH, json!({"query": "café", "limit": 5}));
    let arr = hits.as_array().unwrap();
    assert_eq!(arr.len(), 1, "{hits:?}");
    assert!(arr[0]["snippet"].as_str().unwrap().contains("café"));
}

#[test]
fn one_run_per_session_and_cancel_is_visible() {
    let h = setup("busy");
    let s = h.session();
    // The mock provider answers instantly, so force a pending approval to keep
    // the run alive, then check a second send is refused.
    h.send(&s.id, "SHELL: echo segura");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if !h.pending(&s.id).is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "aprovação não apareceu");
        std::thread::sleep(Duration::from_millis(50));
    }
    let err = h.client.call(
        methods::SESSION_SEND,
        json!({"session_id": s.id, "prompt": "de novo"}),
    );
    assert!(err.is_err(), "segunda run concorrente deveria falhar");
    let v = h.call(methods::SESSION_CANCEL, json!({"session_id": s.id}));
    assert!(v["cancelled"].as_str().unwrap().starts_with("run_"));
}

#[test]
fn status_and_doctor_expose_runtime_truth() {
    let h = setup("doctor");
    let st = h.call(methods::STATUS, json!({}));
    assert_eq!(st["protocol"], kai_protocol::PROTOCOL_VERSION);
    assert!(st["workspace"].as_str().unwrap().contains("kai-e2e"));
    assert!(st["providers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["kind"] == "mock"));
    let d = h.call(methods::DOCTOR, json!({}));
    assert_eq!(d["workspace_exists"], true);
    assert!(d["socket_exists"].as_bool().unwrap_or(false));
}

fn write_skill(h: &Harness, body: &str) {
    std::fs::write(
        h.dir.join("skills/revisao.md"),
        format!(
            "---\nname: revisao\ndescription: Revisa código em busca de defeitos.\ntask_type: coding\n---\n{body}"
        ),
    )
    .unwrap();
    h._app.reindex_memory().unwrap();
}

#[test]
fn interactive_system_prompt_teaches_widgets_but_jobs_do_not() {
    let h = setup("widgets_prompt");
    write_skill(&h, "CORPO_SECRETO_DA_SKILL_123");
    let app = h._app.clone();
    let interactive = app.system_prompt(kai_core::Profile::Interactive);
    assert!(
        interactive.contains("```kai-widget"),
        "prompt interativo sem widgets"
    );
    assert!(interactive.contains("NUNCA aprovam"));
    let job = app.system_prompt(kai_core::Profile::Job);
    assert!(
        !job.contains("kai-widget"),
        "jobs não têm interface gráfica"
    );
    // Fase 2/ADR-0017: só o índice da skill no prompt — o corpo NÃO entra.
    for prompt in [&interactive, &job] {
        assert!(prompt.contains("revisao"), "índice da skill ausente");
        assert!(prompt.contains("(índice)"), "cabeçalho do índice ausente");
        assert!(
            prompt.contains("skills.load"),
            "instrução de carga sob demanda ausente"
        );
        assert!(
            !prompt.contains("CORPO_SECRETO_DA_SKILL_123"),
            "corpo da skill vazou para o system prompt"
        );
        // Invariantes que o corte de verbosidade não pode perder.
        assert!(
            prompt.contains("nunca finja ter executado"),
            "invariante: só via ferramentas"
        );
        assert!(
            prompt.contains("chaveiro"),
            "invariante: nunca pedir segredo em texto"
        );
        assert!(
            prompt.contains("idioma do usuário"),
            "invariante: idioma do usuário"
        );
        assert!(
            prompt.contains("caminhos reais"),
            "invariante: citar caminhos reais"
        );
        assert!(
            prompt.contains("Sem permissão para expandir privilégios"),
            "invariante: sem sudo/root"
        );
        assert!(
            prompt.contains("Workspace: "),
            "linha dinâmica do workspace"
        );
    }
}

#[test]
fn at_file_expansion_reaches_the_model() {
    let h = setup("expand_at");
    std::fs::create_dir_all(h.dir.join("ws/notas")).unwrap();
    std::fs::write(h.dir.join("ws/notas/a.txt"), "MARCA_DO_ARQUIVO_7").unwrap();
    let s = h.session();
    h.send(&s.id, "resuma @notas/a.txt");
    let events = h.drive(&s.id, None);
    let text = events.last().unwrap().payload["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        text.contains("MARCA_DO_ARQUIVO_7"),
        "modelo não viu o arquivo: {text}"
    );
    assert!(text.contains("<<<@arquivo notas/a.txt"), "{text}");
    // E-mail não vira referência.
    let s2 = h.session();
    h.send(&s2.id, "escreva para a@exemplo.com");
    let events2 = h.drive(&s2.id, None);
    let text2 = events2.last().unwrap().payload["text"]
        .as_str()
        .unwrap_or("");
    assert!(text2.contains("a@exemplo.com"), "{text2}");
    assert!(!text2.contains("<<<@arquivo"), "{text2}");
}

#[test]
fn slash_and_at_skill_inject_body_unknown_is_explicit() {
    let h = setup("expand_skill");
    write_skill(&h, "CORPO_DA_SKILL_ABC");
    let s = h.session();
    h.send(&s.id, "/skill revisao revise isto");
    let events = h.drive(&s.id, None);
    let text = events.last().unwrap().payload["text"]
        .as_str()
        .unwrap_or("");
    assert!(text.contains("CORPO_DA_SKILL_ABC"), "{text}");
    assert!(text.contains("revise isto"), "{text}");

    let s2 = h.session();
    h.send(&s2.id, "use @skill:inexistente nisto");
    let events2 = h.drive(&s2.id, None);
    let text2 = events2.last().unwrap().payload["text"]
        .as_str()
        .unwrap_or("");
    assert!(text2.contains("skill desconhecida"), "{text2}");
    assert!(text2.contains("revisao"), "{text2}");
}

#[test]
fn skills_load_tool_returns_the_body() {
    let h = setup("skills_load");
    write_skill(&h, "CORPO_VIA_FERRAMENTA_9");
    let s = h.session();
    h.send(&s.id, "SKILLLOAD: revisao");
    let events = h.drive(&s.id, None);
    let result = events
        .iter()
        .find(|e| e.kind == "tool.result")
        .expect("tool.result");
    assert_eq!(result.payload["tool"], "skills.load");
    assert!(
        result.payload["output"]
            .as_str()
            .unwrap_or("")
            .contains("CORPO_VIA_FERRAMENTA_9"),
        "{result:?}"
    );
    // Desconhecida: erro claro listando nomes, sem derrubar a run.
    let s2 = h.session();
    h.send(&s2.id, "SKILLLOAD: zzz");
    let events2 = h.drive(&s2.id, None);
    let result2 = events2
        .iter()
        .find(|e| e.kind == "tool.result")
        .expect("tool.result");
    let out2 = result2.payload["output"].as_str().unwrap_or("");
    assert!(
        out2.contains("desconhecida") && out2.contains("revisao"),
        "{out2}"
    );
    assert_eq!(result2.payload["is_error"], true);
}

fn subagent_sessions(h: &Harness) -> Vec<SessionInfo> {
    let v = h.call(methods::SESSION_LIST, json!({}));
    let all: Vec<SessionInfo> = serde_json::from_value(v).unwrap_or_default();
    all.into_iter()
        .filter(|s| s.title.starts_with("subagente:"))
        .collect()
}

fn last_assistant_text(h: &Harness, sid: &str) -> String {
    let got = h.call(methods::SESSION_GET, json!({"session_id": sid}));
    got["turns"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .rev()
        .find(|t| t["role"] == "assistant")
        .and_then(|t| t["content"].as_str().map(str::to_string))
        .unwrap_or_default()
}

#[test]
fn agent_spawn_delegates_and_returns_only_final_text() {
    let h = setup("spawn_ok");
    let s = h.session();
    h.send(&s.id, "SPAWN: resuma o projeto em uma frase");
    let events = h.drive(&s.id, Some(true));
    let result = events
        .iter()
        .find(|e| e.kind == "tool.result")
        .expect("tool.result");
    assert_eq!(result.payload["tool"], "agent.spawn");
    let out = result.payload["output"].as_str().unwrap_or("");
    assert!(
        out.contains("Recebi: resuma o projeto"),
        "pai incorporou o texto do filho: {out}"
    );
    assert!(out.contains("[subagente sessão="), "{out}");

    let children = subagent_sessions(&h);
    assert_eq!(children.len(), 1, "uma sessão de subagente registrada");
    let child_text = last_assistant_text(&h, &children[0].id);
    assert!(
        child_text.contains("Recebi: resuma o projeto"),
        "{child_text}"
    );
    // O spawn no pai foi auditado.
    let audit = h.call(methods::AUDIT_LIST, json!({"limit": 50}));
    let audit_text = serde_json::to_string(&audit).unwrap();
    assert!(audit_text.contains("agent.spawn"), "{audit_text}");
}

#[test]
fn agent_spawn_depth_one_cannot_delegate_again() {
    let h = setup("spawn_depth");
    let s = h.session();
    h.send(&s.id, "SPAWN: SPAWN: tente delegar de novo");
    let events = h.drive(&s.id, Some(true));
    // O filho tentou agent.spawn e foi recusado em runtime; o mock então
    // responde que a ação não foi executada — e nenhum neto nasce.
    let children = subagent_sessions(&h);
    assert_eq!(children.len(), 1, "sem sessões-netas: {children:?}");
    let child_text = last_assistant_text(&h, &children[0].id);
    assert!(child_text.contains("não foi executada"), "{child_text}");
    let result_text: Vec<String> = events
        .iter()
        .filter(|e| e.kind == "tool.result")
        .map(|e| e.payload["output"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(result_text.iter().any(|t| t.contains("[subagente sessão=")));
}

#[test]
fn agent_parallel_delegates_each_task_and_returns_per_task_blocks() {
    let h = setup("parallel_ok");
    let s = h.session();
    h.send(&s.id, "PARALLEL: pesquise A;; pesquise B;; pesquise C");
    let events = h.drive(&s.id, Some(true));
    let result = events
        .iter()
        .find(|e| e.kind == "tool.result" && e.payload["tool"] == "agent.parallel")
        .expect("tool.result de agent.parallel");
    let out = result.payload["output"].as_str().unwrap_or("");
    assert!(out.contains("3 tarefa(s)"), "{out}");
    assert!(out.contains("## 1. completed"), "{out}");
    assert!(out.contains("## 2. completed"), "{out}");
    assert!(out.contains("## 3. completed"), "{out}");
    assert!(out.contains("Recebi: pesquise A"), "{out}");
    assert!(out.contains("Recebi: pesquise B"), "{out}");
    assert!(out.contains("Recebi: pesquise C"), "{out}");
    assert!(
        events.iter().any(|e| e.kind == "agent.parallel_finished"),
        "evento de fim do lote ausente"
    );
    assert_eq!(
        events.iter().filter(|e| e.kind == "agent.spawned").count(),
        3,
        "um agent.spawned por tarefa"
    );

    let children = subagent_sessions(&h);
    assert_eq!(children.len(), 3, "três sessões de subagente: {children:?}");
    let texts: Vec<String> = children
        .iter()
        .map(|c| last_assistant_text(&h, &c.id))
        .collect();
    for needle in ["pesquise A", "pesquise B", "pesquise C"] {
        assert!(
            texts
                .iter()
                .any(|t| t.contains(&format!("Recebi: {needle}"))),
            "texto de {needle} ausente em {texts:?}"
        );
    }
    let audit = h.call(methods::AUDIT_LIST, json!({"limit": 50}));
    let audit_text = serde_json::to_string(&audit).unwrap();
    assert!(audit_text.contains("agent.parallel"), "{audit_text}");
}

#[test]
fn agent_parallel_depth_one_cannot_delegate_again() {
    let h = setup("parallel_depth");
    let s = h.session();
    // A primeira tarefa tenta delegar de novo; a segunda é simples. Sem
    // sessões-netas: profundidade 1 estrutural + política Job negando.
    h.send(&s.id, "PARALLEL: PARALLEL: tente de novo;; tarefa simples");
    let events = h.drive(&s.id, Some(true));
    let children = subagent_sessions(&h);
    assert_eq!(children.len(), 2, "sem sessões-netas: {children:?}");
    let texts: Vec<String> = children
        .iter()
        .map(|c| last_assistant_text(&h, &c.id))
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("não foi executada")),
        "filho não deveria conseguir delegar: {texts:?}"
    );
    let result = events
        .iter()
        .find(|e| e.kind == "tool.result" && e.payload["tool"] == "agent.parallel")
        .expect("tool.result de agent.parallel");
    let out = result.payload["output"].as_str().unwrap_or("");
    assert!(out.contains("## 1."), "{out}");
    assert!(out.contains("## 2."), "{out}");
}

#[test]
fn project_add_use_switches_workspace_and_persists() {
    let h = setup("project_rpc");
    let proj_dir = h.dir.join("proj");
    std::fs::create_dir_all(proj_dir.join("notas")).unwrap();
    std::fs::write(proj_dir.join("notas/b.txt"), "DENTRO_DO_PROJETO").unwrap();
    let cfg_path = h.dir.join("config.yaml");
    std::fs::write(
        &cfg_path,
        format!(
            "workspace: {}\nproviders:\n  - name: mock\n    kind: mock\n    model: mock\nmemory:\n  dirs:\n    - {}\n  skills_dir: {}\n  watch_secs: 3600\n",
            h.dir.join("ws").display(),
            h.dir.join("memory").display(),
            h.dir.join("skills").display()
        ),
    )
    .unwrap();
    h._app.set_config_path(cfg_path.clone());

    let added = h.call(
        methods::PROJECT_ADD,
        json!({"path": proj_dir.display().to_string(), "name": "demo"}),
    );
    assert_eq!(added["project"]["name"], "demo");
    let listed = h.call(methods::PROJECT_LIST, json!({}));
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);

    let used = h.call(methods::PROJECT_USE, json!({"name": "demo"}));
    assert_eq!(used["active_project"], "demo");
    let expected_ws = proj_dir.canonicalize().unwrap();
    assert_eq!(h._app.workspace(), expected_ws);
    let on_disk = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(on_disk.contains("active_project: demo"), "{on_disk}");

    // O workspace novo vale já: @project:demo expande a pasta do projeto e
    // o system prompt passa a citar o workspace ativo.
    let s = h.session();
    h.send(&s.id, "veja @project:demo");
    let events = h.drive(&s.id, None);
    let text = events.last().unwrap().payload["text"]
        .as_str()
        .unwrap_or("");
    assert!(text.contains("notas/"), "{text}");
    assert!(h
        ._app
        .system_prompt(kai_core::Profile::Interactive)
        .contains(&format!("Workspace: {}", expected_ws.display())));

    let removed = h.call(methods::PROJECT_REMOVE, json!({"name": "demo"}));
    assert_eq!(removed["removed"], "demo");
    assert!(removed["active_project"].is_null(), "{removed}");
}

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

#[test]
fn interactive_system_prompt_teaches_widgets_but_jobs_do_not() {
    let h = setup("widgets_prompt");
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
}

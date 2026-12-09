//! Token optimization end to end: Ponytail in the prompt/doctor, RTK
//! transparent rewrite of shell commands, Headroom compression (native and
//! external) of tool outputs with reversible retrieval, and the savings
//! ledger — against a real daemon, socket and SQLite.

use kai_client::Client;
use kai_daemon::app::App;
use kai_daemon::config::{Config, MemoryCfg, ProviderCfg, RoutingCfg, TokenOptCfg};
use kai_daemon::server;
use kai_protocol::{methods, EventEnvelope, SessionInfo};
use kai_providers::RouteTarget;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Harness {
    dir: PathBuf,
    ws: PathBuf,
    client: Client,
    _app: Arc<App>,
}

fn setup(name: &str, token_opt: TokenOptCfg) -> Harness {
    let dir = std::env::temp_dir().join(format!("kai-e2e-tokens-{}-{}", std::process::id(), name));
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
        routing: RoutingCfg {
            default: vec![RouteTarget {
                provider: "mock".into(),
                model: "mock".into(),
            }],
            local_only: vec![],
            rules: vec![],
            decision: None,
        },
        token_opt,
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
        ws: dir.join("ws"),
        dir,
        client: client.expect("daemon"),
        _app: app,
    }
}

const NOISY: &str = "SHELL: python3 -c 'import sys; [print(f\"INFO step {i} ok\") for i in range(3000)]; print(\"FATAL disk full\")'";

impl Harness {
    fn call(&self, method: &str, params: Value) -> Value {
        self.client
            .call(method, params)
            .unwrap_or_else(|e| panic!("{method}: {e}"))
    }
    fn session(&self) -> SessionInfo {
        serde_json::from_value(self.call(methods::SESSION_CREATE, json!({"title": "tokens"})))
            .unwrap()
    }
    fn drive(&self, sid: &str, approve: bool) -> Vec<EventEnvelope> {
        let deadline = Instant::now() + Duration::from_secs(40);
        let mut events = Vec::new();
        loop {
            assert!(Instant::now() < deadline, "timeout: {events:?}");
            let Some(ev) = self.client.next_event(Duration::from_secs(5)) else {
                continue;
            };
            if ev.session_id != sid {
                continue;
            }
            match ev.kind.as_str() {
                "approval.requested" => {
                    let id = ev.payload["approval_id"].as_str().unwrap_or("").to_string();
                    self.call(
                        methods::APPROVAL_DECIDE,
                        json!({"approval_id": id, "decision": if approve {"approve"} else {"deny"}, "scope": "once"}),
                    );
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
    fn run_shell(&self, prompt: &str) -> Vec<EventEnvelope> {
        let s = self.session();
        self.call(
            methods::SESSION_SEND,
            json!({"session_id": s.id, "prompt": prompt}),
        );
        self.drive(&s.id, true)
    }
}

#[test]
fn native_headroom_compresses_shell_logs_and_keeps_fatal() {
    let h = setup("native", TokenOptCfg::default());
    let events = h.run_shell(NOISY);
    assert_eq!(
        events.last().unwrap().kind,
        "run.finished",
        "{:?}",
        events.last()
    );

    let saved = events
        .iter()
        .find(|e| e.kind == "tokens.saved")
        .expect("tokens.saved");
    assert_eq!(saved.payload["kind"], "headroom-native");
    assert!(
        saved.payload["after"].as_u64().unwrap() < saved.payload["before"].as_u64().unwrap() / 4
    );
    let id = saved.payload["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("hr_"));

    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    let out = result.payload["output"].as_str().unwrap();
    assert!(out.contains("FATAL disk full"), "FATAL preservado: {out}");
    assert!(out.contains("headroom:"), "marcador: {out}");
    assert!(
        out.lines().count() < 60,
        "linhas colapsadas: {}",
        out.lines().count()
    );

    // Reversible: the original comes back intact.
    let got = h.call(methods::TOKENS_RETRIEVE, json!({"id": id}));
    let original = got["original"].as_str().unwrap();
    assert!(original.contains("INFO step 2999 ok"), "original completo");
    assert!(original.contains("FATAL disk full"));

    // Ledger recorded the saving.
    let stats = h.call(methods::TOKENS_STATS, json!({}));
    assert!(
        stats["savings"]["total_saved"].as_i64().unwrap() > 1000,
        "{stats}"
    );
    assert_eq!(stats["ponytail"], "full");
}

#[test]
fn ponytail_level_is_configurable_and_in_doctor() {
    let cfg = TokenOptCfg {
        ponytail: Some("ultra".into()),
        ..Default::default()
    };
    let h = setup("ponytail", cfg);
    let doctor = h.call(methods::DOCTOR, json!({}));
    assert_eq!(doctor["token_opt"]["ponytail"], "ultra");
    // The built-in skill installs into the skills dir and loads.
    let installed = h.call(methods::TOKENS_PONYTAIL_INSTALL, json!({}));
    assert_eq!(installed["ok"], true, "{installed}");
    assert!(installed["path"].as_str().unwrap().ends_with("ponytail.md"));
    assert!(installed["skills"].as_u64().unwrap() >= 1);
    assert!(
        h.dir.join("skills/ponytail.md").exists()
            || installed["path"].as_str().unwrap().contains("skills")
    );
}

#[test]
fn rtk_rewrite_fires_for_git_status_when_rtk_present() {
    if kai_tokens::Rtk::detect(None).is_none() {
        eprintln!("rtk não encontrado neste ambiente; teste pulado");
        return;
    }
    let h = setup("rtk", TokenOptCfg::default());
    // Turn the workspace into a git repo so `git status` has real output.
    let git = |args: &[&str]| {
        let _ = std::process::Command::new("git")
            .args(args)
            .current_dir(&h.ws)
            .output();
    };
    git(&["init"]);
    git(&["config", "user.email", "t@t.t"]);
    git(&["config", "user.name", "t"]);
    std::fs::write(h.ws.join("arquivo.txt"), "conteúdo\n").unwrap();
    git(&["add", "."]);
    let events = h.run_shell("SHELL: git status");
    assert_eq!(
        events.last().unwrap().kind,
        "run.finished",
        "{:?}",
        events.last()
    );
    assert!(
        events.iter().any(|e| e.kind == "tokens.rtk"),
        "esperava evento tokens.rtk: {:?}",
        events.iter().map(|e| &e.kind).collect::<Vec<_>>()
    );
    let stats = h.call(methods::TOKENS_STATS, json!({}));
    assert_eq!(stats["rtk"]["found"], true, "{stats}");
}

#[test]
fn external_headroom_when_available() {
    let py = match std::env::var("KAI_HEADROOM_PYTHON") {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => {
            let candidate =
                kai_tokens::ExternalHeadroom::venv_python(&kai_client::paths::data_dir());
            if candidate.exists() {
                candidate
            } else {
                eprintln!("headroom externo indisponível (instale com `kai tokens headroom-install`); teste pulado");
                return;
            }
        }
    };
    if !kai_tokens::ExternalHeadroom::available(&py) {
        eprintln!(
            "python {} sem headroom importável; teste pulado",
            py.display()
        );
        return;
    }
    let cfg = TokenOptCfg {
        headroom: Some("external".into()),
        headroom_python: Some(py.display().to_string()),
        ..Default::default()
    };
    let h = setup("external", cfg);
    let events = h.run_shell(NOISY);
    assert_eq!(
        events.last().unwrap().kind,
        "run.finished",
        "{:?}",
        events.last()
    );
    let saved = events
        .iter()
        .find(|e| e.kind == "tokens.saved")
        .expect("tokens.saved");
    assert_eq!(saved.payload["kind"], "external", "{saved:?}");
    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    assert!(result.payload["output"]
        .as_str()
        .unwrap()
        .contains("FATAL disk full"));
}

#[test]
fn retrieve_unknown_id_errors_cleanly() {
    let h = setup("unknown", TokenOptCfg::default());
    let err = h
        .client
        .call(methods::TOKENS_RETRIEVE, json!({"id": "hr_naoexiste"}));
    assert!(err.is_err(), "id inexistente deve errar: {err:?}");
}

#[test]
fn headroom_off_leaves_output_untouched() {
    let cfg = TokenOptCfg {
        headroom: Some("off".into()),
        ..Default::default()
    };
    let h = setup("off", cfg);
    let events = h.run_shell("SHELL: echo curto e direto");
    assert!(!events.iter().any(|e| e.kind == "tokens.saved"));
}

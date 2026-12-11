//! Provider presets end to end: each subscription plan resolves its own base
//! URL, protocol and auth style, and a real run goes through the daemon to a
//! local stub server — no external accounts, no network.

use kai_client::Client;
use kai_daemon::app::App;
use kai_daemon::config::{Config, MemoryCfg, ModelCfg, ProviderCfg, RoutingCfg};
use kai_daemon::server;
use kai_protocol::{methods, EventEnvelope, SessionInfo};
use kai_providers::RouteTarget;
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

enum Wire {
    OpenAi,
    Anthropic,
}

/// One-shot chat server. Returns the base URL and a handle yielding the raw
/// request, so the test can assert path and auth header.
fn stub(wire: Wire, reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request = String::new();
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                content_length = v.trim().parse().unwrap_or(0);
            }
            request.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0u8; content_length];
        let _ = reader.read_exact(&mut body);
        let body_text = String::from_utf8_lossy(&body).to_string();
        request.push_str(&body_text);

        let sse = match wire {
            Wire::OpenAi => format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{reply}\"}},\"finish_reason\":\"stop\"}}]}}\n\n\
                 data: {{\"choices\":[],\"usage\":{{\"prompt_tokens\":3,\"completion_tokens\":2}}}}\n\n\
                 data: [DONE]\n\n"
            ),
            Wire::Anthropic => format!(
                "data: {{\"type\":\"message_start\",\"message\":{{\"usage\":{{\"input_tokens\":3}}}}}}\n\n\
                 data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\"}}}}\n\n\
                 data: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{reply}\"}}}}\n\n\
                 data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"output_tokens\":2}}}}\n\n\
                 data: {{\"type\":\"message_stop\"}}\n\n"
            ),
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sse.len(),
            sse
        );
        let _ = stream.write_all(resp.as_bytes());
        request
    });
    (format!("http://{addr}"), handle)
}

struct Harness {
    client: Client,
    _app: Arc<App>,
}

fn setup(name: &str, provider: ProviderCfg, model: &str) -> Harness {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("kai-e2e-preset-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    std::fs::create_dir_all(dir.join("memory")).unwrap();
    std::fs::create_dir_all(dir.join("skills")).unwrap();
    let cfg = Config {
        workspace: Some(dir.join("ws").display().to_string()),
        providers: vec![provider.clone()],
        routing: RoutingCfg {
            default: vec![RouteTarget {
                provider: provider.name.clone(),
                model: model.into(),
            }],
            local_only: vec![],
            rules: vec![],
            decision: None,
        },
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
        client: client.expect("daemon"),
        _app: app,
    }
}

impl Harness {
    fn call(&self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.client
            .call(method, params)
            .unwrap_or_else(|e| panic!("{method}: {e}"))
    }
    fn session(&self) -> SessionInfo {
        serde_json::from_value(self.call(methods::SESSION_CREATE, json!({"title":"preset"})))
            .unwrap()
    }
    fn run_text(&self, prompt: &str) -> (String, Vec<EventEnvelope>) {
        let s = self.session();
        self.call(
            methods::SESSION_SEND,
            json!({"session_id": s.id, "prompt": prompt}),
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut events = Vec::new();
        loop {
            assert!(Instant::now() < deadline, "timeout: {events:?}");
            let Some(ev) = self.client.next_event(Duration::from_secs(5)) else {
                continue;
            };
            if ev.session_id != s.id {
                continue;
            }
            if ev.kind == "run.finished" || ev.kind == "run.error" {
                events.push(ev);
                break;
            }
            events.push(ev);
        }
        let last = events.last().unwrap();
        assert_eq!(last.kind, "run.finished", "{:?}", last.payload);
        (
            last.payload["text"].as_str().unwrap_or("").to_string(),
            events,
        )
    }
}

fn provider(name: &str, kind: &str, base_url: &str, key: &str) -> ProviderCfg {
    // `api_key` literal é recusado: a chave de teste vai para uma env var
    // dedicada e o provedor guarda só a referência `env://`.
    let env_var = format!(
        "KAI_TEST_PRESET_KEY_{}",
        key.to_uppercase().replace(['-', '.'], "_")
    );
    std::env::set_var(&env_var, key);
    ProviderCfg {
        name: name.into(),
        kind: kind.into(),
        base_url: Some(base_url.into()),
        api_key: Some(format!("env://{env_var}")),
        model: Some("test-model".into()),
        include_usage: None,
        referer: None,
        title: None,
        routing: None,
        auth: None,
        headers: Default::default(),
        models: vec![ModelCfg {
            id: "test-model".into(),
            context: 128000,
            input: vec!["text".into()],
            output: vec!["text".into()],
            ..Default::default()
        }],
    }
}

#[test]
fn opencode_go_is_openai_compatible_with_bearer() {
    let (url, handle) = stub(Wire::OpenAi, "resposta do opencode go");
    let h = setup(
        "oc",
        provider("opencode-go", "opencode-go", &url, "oc-key"),
        "test-model",
    );
    let (text, _) = h.run_text("oi");
    assert_eq!(text, "resposta do opencode go");
    let req = handle.join().unwrap().to_lowercase();
    assert!(req.contains("/chat/completions"), "{req}");
    assert!(req.contains("authorization: bearer oc-key"), "{req}");
}

#[test]
fn opencode_go_envia_x_opencode_session_nao_vazio() {
    // Sem o header o endpoint real responde 400 MissingSessionID; o stub só
    // captura a requisição, então a asserção é sobre o valor enviado.
    let (url, handle) = stub(Wire::OpenAi, "resposta do opencode go");
    let h = setup(
        "oc-sessao",
        provider("opencode-go", "opencode-go", &url, "oc-key"),
        "test-model",
    );
    let (text, _) = h.run_text("oi");
    assert_eq!(text, "resposta do opencode go");
    let req = handle.join().unwrap();
    let sessao = req.lines().find_map(|linha| {
        let (chave, valor) = linha.split_once(':')?;
        chave
            .trim()
            .eq_ignore_ascii_case("x-opencode-session")
            .then(|| valor.trim().to_string())
    });
    let sessao = sessao.unwrap_or_else(|| panic!("sem x-opencode-session: {req}"));
    assert!(!sessao.is_empty(), "x-opencode-session vazio: {req}");
    assert!(sessao.starts_with("kai-"), "x-opencode-session: {sessao}");
}

#[test]
fn ollama_cloud_is_openai_compatible_with_bearer() {
    let (url, handle) = stub(Wire::OpenAi, "resposta do ollama cloud");
    let h = setup(
        "ollama-cloud",
        provider("ollama-cloud", "ollama-cloud", &url, "ol-key"),
        "test-model",
    );
    let (text, _) = h.run_text("oi");
    assert_eq!(text, "resposta do ollama cloud");
    let req = handle.join().unwrap().to_lowercase();
    assert!(req.contains("/chat/completions"), "{req}");
    assert!(req.contains("authorization: bearer ol-key"), "{req}");
}

#[test]
fn minimax_token_plan_is_openai_compatible() {
    let (url, handle) = stub(Wire::OpenAi, "resposta minimax");
    let h = setup(
        "minimax",
        provider("minimax", "minimax-token-plan", &url, "mm-key"),
        "MiniMax-M2.7",
    );
    let (text, _) = h.run_text("oi");
    assert_eq!(text, "resposta minimax");
    let req = handle.join().unwrap().to_lowercase();
    assert!(req.contains("/chat/completions"), "{req}");
    assert!(req.contains("bearer mm-key"), "{req}");
}

#[test]
fn kimi_for_coding_uses_anthropic_messages_with_bearer() {
    let (url, handle) = stub(Wire::Anthropic, "resposta kimi");
    // Real Kimi base ends in /anthropic; the adapter appends /v1/messages.
    let base = format!("{url}/anthropic");
    let h = setup(
        "kimi",
        provider("kimi", "kimi-for-coding", &base, "moon-key"),
        "kimi-k2.7-code",
    );
    let (text, _) = h.run_text("oi");
    assert_eq!(text, "resposta kimi");
    let req = handle.join().unwrap().to_lowercase();
    assert!(req.contains("/anthropic/v1/messages"), "{req}");
    assert!(req.contains("authorization: bearer moon-key"), "{req}");
    assert!(!req.contains("x-api-key:"), "Kimi usa Bearer: {req}");
}

#[test]
fn claude_agent_uses_anthropic_protocol() {
    let (url, handle) = stub(Wire::Anthropic, "resposta claude agent");
    let h = setup(
        "claude",
        provider("claude-agent", "claude-agent", &url, "claude-token"),
        "claude-sonnet-4-5",
    );
    let (text, _) = h.run_text("oi");
    assert_eq!(text, "resposta claude agent");
    let req = handle.join().unwrap().to_lowercase();
    assert!(req.contains("/v1/messages"), "{req}");
    assert!(req.contains("authorization: bearer claude-token"), "{req}");
}

#[test]
fn auth_style_is_configurable_per_provider() {
    // Same preset, but the plan wants x-api-key.
    let (url, handle) = stub(Wire::Anthropic, "ok");
    let mut p = provider("claude-agent", "claude-agent", &url, "anthropic-key");
    p.auth = Some("api_key".into());
    let h = setup("claude-key", p, "claude-sonnet-4-5");
    let (text, _) = h.run_text("oi");
    assert_eq!(text, "ok");
    let req = handle.join().unwrap().to_lowercase();
    assert!(req.contains("x-api-key: anthropic-key"), "{req}");
    assert!(!req.contains("authorization:"), "{req}");
}

#[test]
fn custom_headers_are_sent() {
    let (url, handle) = stub(Wire::OpenAi, "ok");
    let mut p = provider("go", "opencode-go", &url, "k");
    p.headers.insert("X-Plan".into(), "zen-go".into());
    let h = setup("headers", p, "test-model");
    let (_, _) = h.run_text("oi");
    let req = handle.join().unwrap().to_lowercase();
    assert!(req.contains("x-plan: zen-go"), "{req}");
}

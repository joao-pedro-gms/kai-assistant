//! Decision-model routing, end to end: config routes, guards, confidence,
//! cache, fallback to rules, the `routing.explain` method and the event the
//! UI sees. All offline against the mock `decisions` provider.

use kai_client::Client;
use kai_daemon::app::App;
use kai_daemon::config::{Config, MemoryCfg, ProviderCfg, RoutingCfg};
use kai_daemon::server;
use kai_protocol::{methods, EventEnvelope, SessionInfo};
use kai_providers::{DecisionRoute, DecisionRouter, RouteTarget};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn target(provider: &str, model: &str) -> RouteTarget {
    RouteTarget {
        provider: provider.into(),
        model: model.into(),
    }
}

fn route(name: &str, description: &str, model: &str) -> DecisionRoute {
    DecisionRoute {
        name: name.into(),
        description: description.into(),
        chain: vec![target("mock", model)],
        ..Default::default()
    }
}

struct Harness {
    client: Client,
    _app: Arc<App>,
}

fn setup(name: &str, decision: DecisionRouter) -> Harness {
    let dir = std::env::temp_dir().join(format!("kai-e2e-route-{}-{}", std::process::id(), name));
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
            default: vec![target("mock", "mock")],
            local_only: vec![target("mock", "mock")],
            rules: vec![],
            decision: Some(decision),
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
    let _ = dir;
    Harness {
        client: client.expect("daemon"),
        _app: app,
    }
}

impl Harness {
    fn call(&self, method: &str, params: Value) -> Value {
        self.client
            .call(method, params)
            .unwrap_or_else(|e| panic!("{method}: {e}"))
    }
    fn explain(&self, prompt: &str) -> Value {
        self.call(
            methods::ROUTING_EXPLAIN,
            json!({"prompt": prompt, "needs_tools": true}),
        )
    }
    fn session(&self) -> SessionInfo {
        serde_json::from_value(self.call(methods::SESSION_CREATE, json!({"title": "route"})))
            .unwrap()
    }
    fn drive(&self, sid: &str) -> Vec<EventEnvelope> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut events = Vec::new();
        loop {
            assert!(Instant::now() < deadline, "timeout: {events:?}");
            let Some(ev) = self.client.next_event(Duration::from_secs(5)) else {
                continue;
            };
            if ev.session_id != sid {
                continue;
            }
            if ev.kind == "run.finished" || ev.kind == "run.error" {
                events.push(ev);
                return events;
            }
            events.push(ev);
        }
    }
}

fn decision_router(min_confidence: f64) -> DecisionRouter {
    DecisionRouter {
        enabled: true,
        provider: "mock".into(),
        model: "mock-decision".into(),
        instructions: String::new(),
        efforts: vec!["low".into(), "high".into()],
        default_effort: Some("low".into()),
        effort_instructions: String::new(),
        min_confidence,
        cache_secs: 300,
        routes: vec![
            route("coding", "editar código, compilar, rodar testes", "mock"),
            route("image", "gerar ou analisar imagens e fotos", "mock-image"),
            route("chat", "conversa simples e perguntas gerais", "mock-vision"),
        ],
        fallback_route: None,
    }
}

#[test]
fn explain_reports_decision_and_chain() {
    let h = setup("explain", decision_router(0.0));
    let coding = h.explain("preciso compilar o código e rodar testes");
    assert_eq!(coding["route"], "coding", "{coding}");
    assert_eq!(coding["source"], "decision");
    assert_eq!(coding["chain"][0]["model"], "mock");
    assert!(coding["detail"]["probabilities"].is_object(), "{coding}");
    assert!(
        coding["effort"].is_string(),
        "o modelo de decisão deve escolher/herdar um esforço: {coding}"
    );
    let cfg = h.call(methods::CONFIG_GET, json!({}));
    assert_eq!(cfg["routing"]["decision"]["efforts"][0], "low", "{cfg}");
    assert_eq!(cfg["routing"]["decision"]["default_effort"], "low");

    let image = h.explain("gere uma imagem de um gato astronauta");
    assert_eq!(image["route"], "image", "{image}");
    assert_eq!(image["chain"][0]["model"], "mock-image");
}

#[test]
fn confidence_threshold_falls_back_to_rules() {
    let h = setup("confidence", decision_router(0.99));
    let v = h.explain("compilar código");
    assert_eq!(v["source"], "rules", "{v}");
    assert_eq!(v["chain"][0]["model"], "mock");
    assert!(
        v["detail"]["reason"]
            .as_str()
            .unwrap()
            .contains("confiança"),
        "{v}"
    );
}

#[test]
fn static_guards_restrict_routes_without_asking_the_model() {
    let mut d = decision_router(0.0);
    // Image output is mutually exclusive: every route declares whether it can
    // serve such a turn, so exactly one route is eligible per modality.
    d.routes[0].needs_image_output = Some(false);
    d.routes[1].needs_image_output = Some(true);
    d.routes[2].needs_image_output = Some(false);
    let h = setup("guards", d);
    let text = h.call(
        methods::ROUTING_EXPLAIN,
        json!({"prompt": "gere uma imagem", "needs_tools": true}),
    );
    assert_ne!(text["route"], "image", "{text}");
    let eligible = text["detail"]["eligible"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(!eligible.iter().any(|n| n == "image"), "{text}");
    let img = h.call(
        methods::ROUTING_EXPLAIN,
        json!({"prompt": "gere uma imagem", "needs_image_output": true, "needs_tools": false}),
    );
    assert_eq!(img["route"], "image", "{img}");
    assert_eq!(img["source"], "guards", "{img}");
}

#[test]
fn identical_prompts_hit_the_decision_cache() {
    let h = setup("cache", decision_router(0.0));
    let a = h.explain("rodar testes do código");
    let b = h.explain("rodar testes do código");
    assert_eq!(a["route"], b["route"]);
    assert_eq!(b["source"], "cache", "{b}");
}

#[test]
fn a_run_emits_routing_decided_and_uses_the_route_model() {
    let h = setup("event", decision_router(0.0));
    let s = h.session();
    h.call(
        methods::SESSION_SEND,
        json!({"session_id": s.id, "prompt": "conversa fiada sobre o clima"}),
    );
    let events = h.drive(&s.id);
    let routed = events
        .iter()
        .find(|e| e.kind == "routing.decided")
        .expect("routing.decided");
    assert_eq!(routed.payload["route"], "chat", "{routed:?}");
    assert_eq!(routed.payload["source"], "decision");
    assert!(routed.payload["effort"].is_string(), "{routed:?}");
    assert!(routed.payload["chain"]
        .as_str()
        .unwrap()
        .contains("mock-vision"));
    assert_eq!(
        events.last().unwrap().kind,
        "run.finished",
        "{:?}",
        events.last()
    );
}

#[test]
fn broken_decision_provider_never_breaks_the_run() {
    let mut d = decision_router(0.0);
    d.provider = "nao-existe".into();
    let h = setup("broken", d);
    let v = h.explain("compilar código");
    assert_eq!(v["source"], "rules", "{v}");
    let s = h.session();
    h.call(
        methods::SESSION_SEND,
        json!({"session_id": s.id, "prompt": "oi"}),
    );
    let events = h.drive(&s.id);
    assert_eq!(
        events.last().unwrap().kind,
        "run.finished",
        "{:?}",
        events.last()
    );
    assert!(events.iter().any(|e| e.kind == "routing.decided"));
}

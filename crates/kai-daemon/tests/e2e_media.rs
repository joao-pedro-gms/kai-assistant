//! Media end-to-end: tools governed by policy, direct daemon methods,
//! attachments in turns, and embedding-backed memory search — all offline
//! against the mock provider (which implements every media operation).

use kai_client::Client;
use kai_daemon::app::App;
use kai_daemon::config::{
    Config, MediaCfg, MediaRouteCfg, MediaRoutesCfg, MemoryCfg, ProviderCfg, RoutingCfg,
};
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

fn test_routes() -> MediaRoutesCfg {
    let mut routes = MediaRoutesCfg::default();
    routes.image.insert(
        "icon".into(),
        MediaRouteCfg {
            provider: Some("mock".into()),
            model: Some("mock-image".into()),
            ..Default::default()
        },
    );
    routes.image.insert(
        "capa".into(),
        MediaRouteCfg {
            model: Some("mock-image".into()),
            ..Default::default()
        },
    );
    routes.tts.insert(
        "aviso".into(),
        MediaRouteCfg {
            voice: Some("echo".into()),
            ..Default::default()
        },
    );
    routes
}

fn setup(name: &str, with_embeddings: bool) -> Harness {
    setup_media(name, with_embeddings, MediaCfg::default())
}

fn setup_routes(name: &str) -> Harness {
    setup_media(
        name,
        false,
        MediaCfg {
            routes: test_routes(),
            ..Default::default()
        },
    )
}

fn setup_media(name: &str, with_embeddings: bool, media: MediaCfg) -> Harness {
    let dir = std::env::temp_dir().join(format!("kai-e2e-media-{}-{}", std::process::id(), name));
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
                model: "mock-vision".into(),
            }],
            local_only: vec![],
            rules: vec![],
            decision: None,
        },
        memory: MemoryCfg {
            dirs: vec![dir.join("memory").display().to_string()],
            skills_dir: Some(dir.join("skills").display().to_string()),
            watch_secs: 3600,
            embedding_provider: if with_embeddings {
                Some("mock".into())
            } else {
                None
            },
            embedding_model: if with_embeddings {
                Some("mock-embed".into())
            } else {
                None
            },
            rerank_provider: None,
            rerank_model: None,
        },
        media,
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
        dir: dir.clone(),
        ws: dir.join("ws"),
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

    fn session(&self) -> SessionInfo {
        serde_json::from_value(self.call(methods::SESSION_CREATE, json!({"title": "media"})))
            .unwrap()
    }

    fn drive(&self, sid: &str, approve: Option<bool>) -> Vec<EventEnvelope> {
        let mut events = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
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
}

#[test]
fn tts_tool_is_governed_and_saves_audio() {
    let h = setup("tts", false);
    let s = h.session();
    h.call(
        methods::SESSION_SEND,
        json!({"session_id": s.id, "prompt": "TTS: olá mundo"}),
    );
    let events = h.drive(&s.id, Some(true));
    assert!(events.iter().any(|e| e.kind == "approval.requested"));
    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    assert!(
        result.payload["output"]
            .as_str()
            .unwrap()
            .contains("áudio gerado"),
        "{:?}",
        result.payload
    );
    let audio = std::fs::read(h.ws.join("speech.mp3")).expect("speech.mp3 salvo");
    assert!(String::from_utf8_lossy(&audio).contains("MOCK-TTS"));
    assert_eq!(events.last().unwrap().kind, "run.finished");
}

#[test]
fn image_tool_saves_real_png_bytes() {
    let h = setup("image", false);
    let s = h.session();
    h.call(
        methods::SESSION_SEND,
        json!({"session_id": s.id, "prompt": "IMAGE: um gato astronauta"}),
    );
    let events = h.drive(&s.id, Some(true));
    assert_eq!(events.last().unwrap().kind, "run.finished", "{events:?}");
    let png = std::fs::read(h.ws.join("generated.png")).expect("generated.png salvo");
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
}

#[test]
fn denied_media_tool_does_not_write_file() {
    let h = setup("tts-deny", false);
    let s = h.session();
    h.call(
        methods::SESSION_SEND,
        json!({"session_id": s.id, "prompt": "TTS: não deve gravar"}),
    );
    let events = h.drive(&s.id, Some(false));
    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    assert!(result.payload["is_error"].as_bool().unwrap());
    assert!(!h.ws.join("speech.mp3").exists());
}

#[test]
fn job_profile_denies_media_without_asking() {
    let h = setup("job-media", false);
    let s = h.session();
    h.call(
        methods::SESSION_SEND,
        json!({"session_id": s.id, "prompt": "TTS: rotina noturna", "profile": "job"}),
    );
    let events = h.drive(&s.id, None);
    assert!(
        !events.iter().any(|e| e.kind == "approval.requested"),
        "job não pode pedir aprovação"
    );
    let result = events.iter().find(|e| e.kind == "tool.result").unwrap();
    assert!(
        result.payload["output"]
            .as_str()
            .unwrap()
            .contains("negada"),
        "{:?}",
        result.payload
    );
    assert!(!h.ws.join("speech.mp3").exists());
}

#[test]
fn direct_media_methods_cover_the_surface() {
    let h = setup("direct", false);

    let models = h.call(
        methods::MEDIA_MODELS,
        json!({"provider": "mock", "modality": "image"}),
    );
    let ids: Vec<String> = models["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(ids.contains(&"mock-image".to_string()), "{ids:?}");

    let tts = h.call(
        methods::MEDIA_TTS,
        json!({"provider": "mock", "text": "direto", "out": "direto.mp3"}),
    );
    assert!(
        tts["path"].as_str().unwrap().contains("direto.mp3"),
        "{tts}"
    );
    assert!(h.ws.join("direto.mp3").exists());

    std::fs::write(h.ws.join("audio.wav"), b"RIFF-fake-audio").unwrap();
    let stt = h.call(
        methods::MEDIA_TRANSCRIBE,
        json!({"provider": "mock", "path": "audio.wav", "language": "pt"}),
    );
    assert!(
        stt["text"]
            .as_str()
            .unwrap()
            .contains("transcrição de áudio wav"),
        "{stt}"
    );

    let emb = h.call(
        methods::MEDIA_EMBED,
        json!({"provider": "mock", "model": "mock-embed", "text": "café forte"}),
    );
    assert_eq!(emb["dim"], 16, "{emb}");
    assert_eq!(emb["count"], 1);

    let decide = h.call(
        methods::MEDIA_DECIDE,
        json!({
            "provider": "mock",
            "model": "mock-decision",
            "state": {"ticket": "checkout quebrou"},
            "questions": {
                "is_bug": {"type": "noul", "instructions": "É bug?", "criteria": {"true": "quebrou", "false": "pergunta"}},
                "team": {"type": "choice", "instructions": "Qual time?", "criteria": {"payments": "checkout", "frontend": "layout"}}
            }
        }),
    );
    assert_eq!(
        decide["result"]["answers"]["is_bug"]["noul"], 0.5,
        "{decide}"
    );
    assert_eq!(decide["result"]["answers"]["team"]["choice"], "payments");

    let rerank = h.call(
        methods::MEDIA_RERANK,
        json!({"provider": "mock", "model": "mock-rerank", "query": "café", "documents": ["chá verde", "café forte", "suco"], "top_n": 2}),
    );
    assert_eq!(rerank["results"][0]["index"], 1, "{rerank}");
}

#[test]
fn attachment_turn_reaches_the_model() {
    let h = setup("attach", false);
    // 8-byte PNG signature is enough for the mock; bytes never leave the machine.
    std::fs::write(h.ws.join("foto.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
    let s = h.session();
    h.call(
        methods::SESSION_SEND,
        json!({
            "session_id": s.id,
            "prompt": "o que é isto?",
            "attachments": [{"kind": "image", "path": "foto.png"}]
        }),
    );
    let events = h.drive(&s.id, None);
    assert_eq!(events.last().unwrap().kind, "run.finished", "{events:?}");
    let text = events.last().unwrap().payload["text"].as_str().unwrap();
    assert!(text.contains("Recebi uma imagem"), "{text}");
    // Attachment is recorded in the stored transcript.
    let got = h.call(methods::SESSION_GET, json!({"session_id": s.id}));
    assert!(got["turns"][0]["content"]
        .as_str()
        .unwrap()
        .contains("[anexo imagem]"));
}

#[test]
fn embedding_memory_search_is_hybrid() {
    let h = setup("embed", true);
    std::fs::write(
        h.dir.join("memory").join("notas.md"),
        "# Preferências\nO usuário gosta de café forte e respostas curtas.\n\n## Rotina\nDeploy sempre às terças.\n",
    )
    .unwrap();
    let v = h.call(methods::MEMORY_INDEX, json!({}));
    assert!(v["chunks"].as_u64().unwrap() >= 2, "{v}");
    let doctor = h.call(methods::DOCTOR, json!({}));
    assert!(
        doctor["memory"]["embeddings_indexed"].as_i64().unwrap_or(0) >= 2,
        "{doctor}"
    );
    let hits = h.call(methods::MEMORY_SEARCH, json!({"query": "café", "limit": 5}));
    let arr = hits.as_array().unwrap();
    assert!(!arr.is_empty(), "{hits:?}");
    assert!(
        arr.iter()
            .any(|x| x["path"].as_str().unwrap_or("").contains("notas.md")),
        "{hits:?}"
    );
}

#[test]
fn describe_image_tool_uses_vision_chat() {
    let h = setup("describe", false);
    std::fs::write(h.ws.join("foto.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
    // Exercise through a direct method; the agent-tool path shares this core.
    let v = h.call(
        methods::MEDIA_DESCRIBE,
        json!({"provider": "mock", "model": "mock-vision", "path": "foto.png", "prompt": "descreva"}),
    );
    assert!(
        v["text"].as_str().unwrap().contains("Recebi uma imagem"),
        "{v}"
    );
}

#[test]
fn route_profile_resolves_provider_model_and_audits() {
    let h = setup_routes("route-icon");
    let v = h.call(
        methods::MEDIA_IMAGE,
        json!({"profile": "icon", "prompt": "um ícone de farol", "out": "icon.png"}),
    );
    assert_eq!(v["provider"], "mock", "{v}");
    assert_eq!(v["model"], "mock-image", "{v}");
    assert_eq!(v["profile"], "icon", "{v}");
    assert!(v.get("warning").is_none(), "{v}");
    assert!(h.ws.join("icon.png").exists());

    let audit = h.call(methods::AUDIT_LIST, json!({"limit": 50}));
    assert!(
        audit.as_array().unwrap().iter().any(|r| {
            r["decision"] == "media.direct"
                && r["detail"]["profile"] == "icon"
                && r["detail"]["model"] == "mock-image"
        }),
        "{audit}"
    );
}

#[test]
fn route_profile_defaults_merge_and_unknown_falls_back_with_warning() {
    let h = setup_routes("route-tts");
    // aviso configurado (voz) mescla com o preset (speed): sem aviso.
    let v = h.call(
        methods::MEDIA_TTS,
        json!({"profile": "aviso", "text": "cuidado", "out": "aviso.mp3"}),
    );
    assert_eq!(v["voice"], "echo", "{v}");
    assert_eq!(v["profile"], "aviso", "{v}");
    assert!(v.get("warning").is_none(), "{v}");

    // perfil inexistente: padrão atual + aviso no resultado.
    let v = h.call(
        methods::MEDIA_TTS,
        json!({"use_case": "fantasma", "text": "oi", "out": "fallback.mp3"}),
    );
    assert_eq!(v["profile"], "fantasma", "{v}");
    assert!(
        v["warning"].as_str().unwrap().contains("fantasma"),
        "{v}"
    );
    assert!(v["text"].as_str().unwrap().contains("aviso"), "{v}");
    assert!(h.ws.join("fallback.mp3").exists());
}

#[test]
fn tool_list_schema_exposes_route_profiles_as_enum() {
    let h = setup_routes("route-enum");
    let tools = h.call(methods::TOOL_LIST, json!({}));
    let image = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "media.image_generate")
        .expect("media.image_generate na lista");
    let enumv = &image["schema"]["properties"]["profile"]["enum"];
    let names: Vec<&str> = enumv
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(names.contains(&"icon"), "{names:?}");
    assert!(names.contains(&"thumb"), "{names:?}");
    assert!(names.contains(&"capa"), "{names:?} (perfil customizado)");
}

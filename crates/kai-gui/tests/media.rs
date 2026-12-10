//! Mídia: cada operação chama o método media.* certo com os parâmetros do
//! formulário; resultado, erro e ocupado ficam por operação.

mod common;
use common::{daemon_with_session, exists, press, type_into, H};
use kai_gui::sound::Sfx;
use kai_gui::ui::{AppState, MediaResult, MediaState};
use serde_json::json;
use slint::{ComponentHandle, Model};

fn open_media(h: &H) {
    // Janela alta: o resultado fica abaixo do formulário (fora da rolagem a 800px).
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 2400.0));
    h.ctx.navigate("media");
    h.settle();
}

fn st(h: &H) -> MediaState<'_> {
    h.ui.global::<MediaState>()
}

fn result(h: &H, op: usize) -> MediaResult {
    st(h).get_results().row_data(op).unwrap()
}

/// PNG 1×1 válido, para a imagem "gerada".
const PNG: [u8; 67] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn temp_png(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("kai-gui-media-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("generated.png");
    std::fs::write(&p, PNG).unwrap();
    p.display().to_string()
}

#[test]
fn every_operation_calls_its_method_with_form_params() {
    // (botão da operação, preparo do formulário, método, verificação dos params)
    type Fill = fn(&MediaState);
    type Check = fn(&serde_json::Value);
    let cases: Vec<(&str, Fill, &str, Check)> = vec![
        (
            "Gerar imagem",
            |s| {
                s.set_image_prompt("um farol".into());
                s.set_image_aspect("16:9".into());
                s.set_image_n("2".into());
                s.set_image_out("farol.png".into());
            },
            "media.image",
            |p| {
                assert_eq!(p["prompt"], "um farol");
                assert_eq!(p["aspect_ratio"], "16:9");
                assert_eq!(p["n"], 2);
                assert_eq!(p["out"], "farol.png");
            },
        ),
        (
            "Texto em fala",
            |s| {
                s.set_tts_text("olá".into());
                s.set_tts_voice("alloy".into());
                s.set_tts_format("wav".into());
            },
            "media.tts",
            |p| {
                assert_eq!(p["text"], "olá");
                assert_eq!(p["voice"], "alloy");
                assert_eq!(p["format"], "wav");
                assert!(p.get("out").is_none());
            },
        ),
        (
            "Transcrever",
            |s| {
                s.set_audio_path("/w/a.mp3".into());
                s.set_language("pt".into());
            },
            "media.transcribe",
            |p| {
                assert_eq!(p["path"], "/w/a.mp3");
                assert_eq!(p["language"], "pt");
            },
        ),
        (
            "Descrever imagem",
            |s| {
                s.set_image_path("/w/foto.png".into());
                s.set_describe_prompt("o que há escrito?".into());
            },
            "media.describe",
            |p| {
                assert_eq!(p["path"], "/w/foto.png");
                assert_eq!(p["prompt"], "o que há escrito?");
            },
        ),
        (
            "Ouvir áudio",
            |s| {
                s.set_audio_path("/w/b.wav".into());
                s.set_listen_prompt("resuma".into());
            },
            "media.listen",
            |p| {
                assert_eq!(p["path"], "/w/b.wav");
                assert_eq!(p["prompt"], "resuma");
            },
        ),
        (
            "Embeddings",
            |s| s.set_embed_texts("primeiro\n\n segundo \n".into()),
            "media.embed",
            |p| assert_eq!(p["texts"], json!(["primeiro", "segundo"])),
        ),
        (
            "Decisões",
            |s| {
                s.set_decide_state("pedido urgente".into());
                s.set_decide_questions(r#"[{"id":"u","type":"boolean"}]"#.into());
            },
            "media.decide",
            |p| {
                assert_eq!(p["state"], "pedido urgente");
                assert_eq!(p["questions"][0]["id"], "u");
            },
        ),
        (
            "Modelos",
            |s| {
                s.set_models_modality("image".into());
                s.set_models_query("flux".into());
            },
            "media.models",
            |p| {
                assert_eq!(p["modality"], "image");
                assert_eq!(p["query"], "flux");
            },
        ),
        (
            "Reordenar",
            |s| {
                s.set_rerank_query("gatos".into());
                s.set_rerank_docs("sobre cães\nsobre gatos".into());
                s.set_rerank_top("1".into());
            },
            "media.rerank",
            |p| {
                assert_eq!(p["query"], "gatos");
                assert_eq!(p["documents"], json!(["sobre cães", "sobre gatos"]));
                assert_eq!(p["top_n"], 1);
            },
        ),
    ];
    for (i, (label, fill, method, check)) in cases.into_iter().enumerate() {
        let h = H::new();
        h.fake.respond_with(|c| match c.method.as_str() {
            m if m.starts_with("media.") => Ok(json!({"provider": "mock", "text": "pronto"})),
            _ => daemon_with_session()(c),
        });
        h.connect();
        open_media(&h);
        press(&h.ui, label);
        assert_eq!(st(&h).get_op(), i as i32, "{label}");
        st(&h).set_provider("mock".into());
        fill(&st(&h));
        h.fake.clear();
        press(&h.ui, "Executar");
        assert!(result(&h, i).busy, "{label}: ocupado durante a chamada");
        h.settle();
        assert_eq!(h.fake.methods(), vec![method.to_string()], "{label}");
        let p = h.fake.last(method).unwrap().params;
        assert_eq!(p["provider"], "mock", "{label}");
        assert!(p.get("model").is_none(), "{label}: modelo vazio não vai");
        check(&p);
        let r = result(&h, i);
        assert!(!r.busy, "{label}");
        assert_eq!(r.text, "pronto", "{label}");
        assert_eq!(r.error, "", "{label}");
    }
}

#[test]
fn fields_are_reachable_by_label() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    open_media(&h);
    type_into(&h.ui, "Descrição da imagem", "um gato");
    type_into(&h.ui, "Modelo (opcional)", "flux-2");
    press(&h.ui, "Executar");
    h.settle();
    let p = h.fake.last("media.image").unwrap().params;
    assert_eq!(p["prompt"], "um gato");
    assert_eq!(p["model"], "flux-2");
}

#[test]
fn local_validation_blocks_the_call() {
    for (label, fill) in [
        ("Gerar imagem", (|_s: &MediaState| {}) as fn(&MediaState)),
        ("Texto em fala", |_s| {}),
        ("Transcrever", |_s| {}),
        ("Descrever imagem", |_s| {}),
        ("Embeddings", |_s| {}),
        ("Decisões", |s| s.set_decide_questions("não é json".into())),
        ("Reordenar", |s| s.set_rerank_query("x".into())),
        ("Gerar imagem", |s| {
            s.set_image_prompt("ok".into());
            s.set_image_n("99".into());
        }),
    ] {
        let h = H::new();
        h.fake.respond_with(daemon_with_session());
        h.connect();
        open_media(&h);
        press(&h.ui, label);
        fill(&st(&h));
        h.fake.clear();
        press(&h.ui, "Executar");
        h.settle();
        assert!(h.fake.methods().is_empty(), "{label}: não deveria chamar");
        let op = st(&h).get_op() as usize;
        assert!(!result(&h, op).error.is_empty(), "{label}: erro visível");
        assert!(h.played().contains(&Sfx::Error));
    }
}

#[test]
fn daemon_error_is_shown_per_operation() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "media.tts" => Err("nenhum provedor de tts".into()),
        _ => daemon_with_session()(c),
    });
    h.connect();
    open_media(&h);
    press(&h.ui, "Texto em fala");
    st(&h).set_tts_text("olá".into());
    press(&h.ui, "Executar");
    h.settle();
    let r = result(&h, 1);
    assert!(!r.busy);
    assert!(r.error.contains("nenhum provedor de tts"));
    assert!(h.played().contains(&Sfx::Error));
    assert!(exists(&h.ui, "A operação falhou: nenhum provedor de tts"));
    // A outra operação não herda o erro.
    press(&h.ui, "Gerar imagem");
    assert_eq!(result(&h, 0).error, "");
}

#[test]
fn busy_operation_ignores_a_second_run() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    open_media(&h);
    st(&h).set_image_prompt("x".into());
    h.fake.clear();
    press(&h.ui, "Executar");
    press(&h.ui, "Executar");
    assert_eq!(h.fake.methods(), vec!["media.image"]);
    h.settle();
}

#[test]
fn generated_image_is_shown_and_opens() {
    let path = temp_png("img");
    let h = H::new();
    let p2 = path.clone();
    h.fake.respond_with(move |c| match c.method.as_str() {
        "media.image" => Ok(json!({"provider": "mock", "model": "m",
            "images": [{"path": p2, "media_type": "image/png", "bytes": 67}],
            "text": format!("imagem gerada: {p2}")})),
        _ => daemon_with_session()(c),
    });
    h.connect();
    open_media(&h);
    st(&h).set_image_prompt("um farol".into());
    press(&h.ui, "Executar");
    h.settle();
    let r = result(&h, 0);
    assert!(r.has_image, "imagem carregada do caminho");
    assert_eq!(r.file, path.as_str());
    assert!(r.detail.contains("\"images\""));
    assert!(exists(&h.ui, "Imagem gerada"));
    h.fake.clear();
    press(&h.ui, "Abrir arquivo gerado");
    h.settle();
    let call = h.fake.last("local.open_path").unwrap();
    assert_eq!(call.params["path"], path.as_str());
}

#[test]
fn generated_audio_opens_and_open_error_toasts() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "media.tts" => Ok(
            json!({"provider": "mock", "path": "/w/speech.mp3", "bytes": 10,
            "format": "mp3", "text": "áudio gerado"}),
        ),
        "local.open_path" => Err("caminho inexistente: /w/speech.mp3".into()),
        _ => daemon_with_session()(c),
    });
    h.connect();
    open_media(&h);
    press(&h.ui, "Texto em fala");
    st(&h).set_tts_text("olá".into());
    press(&h.ui, "Executar");
    h.settle();
    let r = result(&h, 1);
    assert_eq!(r.file, "/w/speech.mp3");
    assert!(!r.has_image);
    press(&h.ui, "Abrir arquivo gerado");
    h.settle();
    assert_eq!(
        h.fake.last("local.open_path").unwrap().params["path"],
        "/w/speech.mp3"
    );
    assert!(h
        .ui
        .global::<AppState>()
        .get_toast()
        .contains("Não foi possível abrir"));
}

#[test]
fn embeddings_detail_hides_vectors() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "media.embed" => Ok(json!({"provider": "mock", "count": 1, "dim": 3,
            "preview": [[0.1, 0.2, 0.3]], "vectors": [[0.1, 0.2, 0.3]], "text": "1 texto"})),
        _ => daemon_with_session()(c),
    });
    h.connect();
    open_media(&h);
    press(&h.ui, "Embeddings");
    st(&h).set_embed_texts("a".into());
    press(&h.ui, "Executar");
    h.settle();
    let r = result(&h, 5);
    assert!(r.detail.contains("\"dim\""));
    assert!(!r.detail.contains("vectors"));
}

#[test]
fn pick_buttons_fill_the_input_path() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "local.pick_file" if c.params["kinds"][0] == "audio" => Ok(json!({"path": "/w/a.ogg"})),
        "local.pick_file" => Ok(json!({"path": "/w/f.png"})),
        "daemon.status" => Ok(json!({"version": "0.1.0", "workspace": "/w"})),
        _ => daemon_with_session()(c),
    });
    h.connect();
    open_media(&h);
    press(&h.ui, "Transcrever");
    press(&h.ui, "Escolher áudio");
    h.settle();
    let call = h.fake.last("local.pick_file").unwrap();
    assert_eq!(call.params["kinds"], json!(["audio"]));
    assert_eq!(call.params["start_dir"], "/w");
    assert_eq!(st(&h).get_audio_path(), "/w/a.ogg");
    press(&h.ui, "Descrever imagem");
    press(&h.ui, "Escolher imagem");
    h.settle();
    assert_eq!(
        h.fake.last("local.pick_file").unwrap().params["kinds"],
        json!(["image"])
    );
    assert_eq!(st(&h).get_image_path(), "/w/f.png");
}

#[test]
fn pick_cancel_is_silent_and_failure_toasts() {
    for (err, toast) in [("cancelado", false), ("nenhum seletor de arquivos", true)] {
        let h = H::new();
        let e = err.to_string();
        h.fake.respond_with(move |c| match c.method.as_str() {
            "local.pick_file" => Err(e.clone()),
            _ => daemon_with_session()(c),
        });
        h.connect();
        open_media(&h);
        press(&h.ui, "Ouvir áudio");
        press(&h.ui, "Escolher áudio");
        h.settle();
        assert_eq!(st(&h).get_audio_path(), "");
        let t = h.ui.global::<AppState>().get_toast();
        assert_eq!(!t.is_empty(), toast, "{err}: {t}");
    }
}

#[test]
fn route_crud_edits_models_and_saves_whole_media_section() {
    use slint::Model as _;
    let h = H::new();
    let media_state = std::sync::Arc::new(std::sync::Mutex::new(json!({
        "provider": "mock", "image_model": "padrao",
        "routes": {"image": {"icon": {"model": "mock-image", "size": "512x512"}}}}
    )));
    let ms = media_state.clone();
    h.fake.respond_with(move |c| match c.method.as_str() {
        "config.get" => Ok(json!({
            "providers": [{"name": "mock"}, {"name": "openai"}],
            "media": ms.lock().unwrap().clone()
        })),
        "config.section_set" => {
            *ms.lock().unwrap() = c.params["value"].clone();
            Ok(json!({"ok": true, "reloaded": true, "warnings": [], "restart_required": []}))
        }
        "media.models" => Ok(json!({"models": [{"id": "mock-image"}, {"id": "flux-2"}]})),
        _ => daemon_with_session()(c),
    });
    h.connect();
    open_media(&h);
    // A rota existente aparece e o provedor vem do config.get.
    assert_eq!(st(&h).get_route_rows().row_count(), 1);
    assert_eq!(st(&h).get_route_rows().row_data(0).unwrap().name, "icon");
    // Editar carrega o formulário (modelo manual recolhido aberto com o valor).
    press(&h.ui, "Editar perfil de rota");
    h.settle();
    assert_eq!(st(&h).get_route_name(), "icon");
    assert_eq!(st(&h).get_route_model_manual(), "mock-image");
    // Modelo via media.models no dropdown; manual limpo para valer o dropdown.
    press(&h.ui, "Carregar modelos do provedor");
    h.settle();
    assert_eq!(st(&h).get_route_model_options().row_count(), 3);
    st(&h).set_route_model_manual("".into());
    st(&h).set_route_model_index(2); // flux-2
    st(&h).set_route_size_index(3); // 1024x1024
    st(&h).set_route_name("capa".into());
    press(&h.ui, "Salvar perfil de rota");
    h.settle();
    let save = h.fake.last("config.section_set").expect("salvou a seção");
    assert_eq!(save.params["section"], "media");
    let media = &save.params["value"];
    // O resto da seção media é preservado; a rota icon continua.
    assert_eq!(media["provider"], "mock");
    assert_eq!(media["image_model"], "padrao");
    assert_eq!(media["routes"]["image"]["icon"]["model"], "mock-image");
    assert_eq!(media["routes"]["image"]["capa"]["model"], "flux-2", "{media}");
    assert_eq!(media["routes"]["image"]["capa"]["size"], "1024x1024");
    // Remover tira o perfil da seção (linhas ordenadas: capa, depois icon;
    // o botão acessível atua na primeira linha).
    press(&h.ui, "Remover perfil de rota");
    h.settle();
    let save = h.fake.last("config.section_set").expect("salvou a remoção");
    assert!(save.params["value"]["routes"]["image"].get("capa").is_none());
    assert_eq!(save.params["value"]["routes"]["image"]["icon"]["model"], "mock-image");
}

#[test]
fn profile_field_is_sent_with_the_operation() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        m if m.starts_with("media.") => Ok(json!({"provider": "mock", "text": "pronto", "profile": "icon"})),
        _ => daemon_with_session()(c),
    });
    h.connect();
    open_media(&h);
    st(&h).set_image_prompt("um farol".into());
    st(&h).set_profile("icon".into());
    press(&h.ui, "Executar");
    h.settle();
    let p = h.fake.last("media.image").unwrap().params;
    assert_eq!(p["profile"], "icon");
}

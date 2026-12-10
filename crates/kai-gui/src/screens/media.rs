//! Mídia: os 9 métodos `media.*` do daemon. Cada operação tem o próprio
//! resultado (ocupado, erro, texto, imagem/arquivo gerado) em
//! `MediaState.results[op]`; a etiqueta de resposta é `media:run:<op>`.

use super::Reply;
use crate::sound::Sfx;
use crate::ui::{MediaResult, MediaState, RouteRow};
use crate::{with, Ctx};
use kai_protocol::methods;
use serde_json::{json, Map, Value};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

/// Operações roteáveis, na ordem dos dropdowns da tela.
const ROUTE_OPS: [&str; 8] = [
    "image", "tts", "transcribe", "describe", "listen", "embed", "decide", "rerank",
];
/// Opções dos dropdowns de defaults (sem o sentinela "(padrão)", índice 0 na
/// tela). Manter em sincronia com `media.slint`.
const SIZE_OPTS: &[&str] = &["256x256", "512x512", "1024x1024", "1536x1024", "1024x1536", "2048x2048"];
const ASPECT_OPTS: &[&str] = &["1:1", "4:3", "3:2", "16:9", "9:16", "3:4", "2:3"];
const RESOLUTION_OPTS: &[&str] = &["1K", "2K", "4K"];
const QUALITY_OPTS: &[&str] = &["standard", "high", "low", "auto"];
const FORMAT_OPTS: &[&str] = &["mp3", "wav", "flac", "ogg", "opus", "aac"];
const LANGUAGE_OPTS: &[&str] = &["pt", "en", "es", "fr", "de", "auto"];

#[derive(Default)]
struct RoutesModel {
    /// Seção `media` como veio do último `config.get` (preserva o resto).
    media: Value,
    providers: Vec<String>,
    /// Ids do último `media.models` (sem o sentinela da tela).
    model_ids: Vec<String>,
}

thread_local! {
    static ROUTES: RefCell<RoutesModel> = RefCell::new(RoutesModel::default());
}

fn routes_model<R>(f: impl FnOnce(&mut RoutesModel) -> R) -> R {
    ROUTES.with(|m| f(&mut m.borrow_mut()))
}

/// Ordem das operações na tela (índice = `MediaState.op`).
pub const OPS: [(&str, &str); 9] = [
    ("image", methods::MEDIA_IMAGE),
    ("tts", methods::MEDIA_TTS),
    ("transcribe", methods::MEDIA_TRANSCRIBE),
    ("describe", methods::MEDIA_DESCRIBE),
    ("listen", methods::MEDIA_LISTEN),
    ("embed", methods::MEDIA_EMBED),
    ("decide", methods::MEDIA_DECIDE),
    ("models", methods::MEDIA_MODELS),
    ("rerank", methods::MEDIA_RERANK),
];

pub fn wire(ctx: &Rc<Ctx>) {
    routes_model(|m| *m = RoutesModel::default());
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    st.set_results(ModelRc::new(VecModel::from(vec![
        MediaResult::default();
        OPS.len()
    ])));
    let w = ctx.weak();
    st.on_route_save(move || with(&w, save_route));
    let w = ctx.weak();
    st.on_route_edit(move |op, name| {
        with(&w, |c| edit_route(c, op.as_str(), name.as_str()))
    });
    let w = ctx.weak();
    st.on_route_remove(move |op, name| {
        with(&w, |c| remove_route(c, op.as_str(), name.as_str()))
    });
    let w = ctx.weak();
    st.on_route_load_models(move || with(&w, load_models));
    let w = ctx.weak();
    st.on_run(move |op| with(&w, |c| run(c, op)));
    let w = ctx.weak();
    st.on_pick(move |kind| with(&w, |c| pick(c, kind.as_str())));
    let w = ctx.weak();
    st.on_open(move |path| {
        with(&w, |c| {
            c.call(
                "media:open",
                "local.open_path",
                json!({"path": path.as_str()}),
            )
        })
    });
}

pub fn on_enter(ctx: &Ctx) {
    ctx.call("media:routes", methods::CONFIG_GET, json!({}));
}

fn result_at(ctx: &Ctx, op: usize) -> MediaResult {
    ctx.ui()
        .global::<MediaState>()
        .get_results()
        .row_data(op)
        .unwrap_or_default()
}

fn set_result(ctx: &Ctx, op: usize, r: MediaResult) {
    ctx.ui()
        .global::<MediaState>()
        .get_results()
        .set_row_data(op, r);
}

fn fail(ctx: &Ctx, op: usize, msg: impl Into<String>) {
    let mut r = result_at(ctx, op);
    r.busy = false;
    r.error = msg.into().into();
    set_result(ctx, op, r);
    ctx.play(Sfx::Error);
}

/// Insere `key` só se o valor (aparado) não estiver vazio.
fn opt(m: &mut Map<String, Value>, key: &str, v: &str) {
    let v = v.trim();
    if !v.is_empty() {
        m.insert(key.into(), json!(v));
    }
}

fn lines(s: &str) -> Vec<String> {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

/// Monta os parâmetros da operação a partir do formulário; `Err` = validação local.
fn params(st: &MediaState, op: usize) -> Result<Value, String> {
    let mut p = Map::new();
    opt(&mut p, "provider", &st.get_provider());
    opt(&mut p, "model", &st.get_model());
    if OPS[op].0 != "models" {
        opt(&mut p, "profile", &st.get_profile());
    }
    match OPS[op].0 {
        "image" => {
            let prompt = st.get_image_prompt();
            if prompt.trim().is_empty() {
                return Err("Escreva a descrição da imagem.".into());
            }
            p.insert("prompt".into(), json!(prompt.trim()));
            opt(&mut p, "aspect_ratio", &st.get_image_aspect());
            let n = st.get_image_n();
            if !n.trim().is_empty() {
                let n: u64 = n
                    .trim()
                    .parse()
                    .ok()
                    .filter(|n| (1..=10).contains(n))
                    .ok_or("Quantidade deve ser um número de 1 a 10.")?;
                p.insert("n".into(), json!(n));
            }
            opt(&mut p, "out", &st.get_image_out());
        }
        "tts" => {
            let text = st.get_tts_text();
            if text.trim().is_empty() {
                return Err("Escreva o texto para falar.".into());
            }
            p.insert("text".into(), json!(text.as_str()));
            opt(&mut p, "voice", &st.get_tts_voice());
            opt(&mut p, "format", &st.get_tts_format());
            opt(&mut p, "out", &st.get_tts_out());
        }
        "transcribe" | "listen" => {
            let path = st.get_audio_path();
            if path.trim().is_empty() {
                return Err("Escolha um arquivo de áudio.".into());
            }
            p.insert("path".into(), json!(path.trim()));
            if OPS[op].0 == "transcribe" {
                opt(&mut p, "language", &st.get_language());
            } else {
                opt(&mut p, "prompt", &st.get_listen_prompt());
            }
        }
        "describe" => {
            let path = st.get_image_path();
            if path.trim().is_empty() {
                return Err("Escolha um arquivo de imagem.".into());
            }
            p.insert("path".into(), json!(path.trim()));
            opt(&mut p, "prompt", &st.get_describe_prompt());
        }
        "embed" => {
            let texts = lines(&st.get_embed_texts());
            if texts.is_empty() {
                return Err("Escreva ao menos um texto.".into());
            }
            p.insert("texts".into(), json!(texts));
        }
        "decide" => {
            let q = st.get_decide_questions();
            let questions: Value = serde_json::from_str(q.trim())
                .map_err(|e| format!("Perguntas não são JSON válido: {e}"))?;
            p.insert("questions".into(), questions);
            // Como a CLI: estado em JSON se for JSON, senão texto.
            let raw = st.get_decide_state().to_string();
            let state = serde_json::from_str::<Value>(raw.trim()).unwrap_or(json!(raw));
            p.insert("state".into(), state);
        }
        "models" => {
            opt(&mut p, "modality", &st.get_models_modality());
            opt(&mut p, "query", &st.get_models_query());
        }
        "rerank" => {
            let query = st.get_rerank_query();
            let docs = lines(&st.get_rerank_docs());
            if query.trim().is_empty() || docs.is_empty() {
                return Err("Informe a consulta e ao menos um documento.".into());
            }
            p.insert("query".into(), json!(query.trim()));
            p.insert("documents".into(), json!(docs));
            let top = st.get_rerank_top();
            if !top.trim().is_empty() {
                let n: u64 = top
                    .trim()
                    .parse()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or("Quantos manter deve ser um número positivo.")?;
                p.insert("top_n".into(), json!(n));
            }
        }
        _ => {}
    }
    Ok(Value::Object(p))
}

fn run(ctx: &Ctx, op: i32) {
    let Some(op) = usize::try_from(op).ok().filter(|o| *o < OPS.len()) else {
        return;
    };
    if result_at(ctx, op).busy {
        return;
    }
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    match params(&st, op) {
        Err(e) => fail(ctx, op, e),
        Ok(p) => {
            // Limpa o resultado anterior desta operação e marca ocupado.
            set_result(
                ctx,
                op,
                MediaResult {
                    busy: true,
                    ..Default::default()
                },
            );
            ctx.call(&format!("media:run:{}", OPS[op].0), OPS[op].1, p);
        }
    }
}

fn pick(ctx: &Ctx, kind: &str) {
    let kind = if kind == "image" { "image" } else { "audio" };
    ctx.call(
        &format!("media:pick:{kind}"),
        "local.pick_file",
        json!({"kinds": [kind], "start_dir": ctx.workspace.borrow().as_str()}),
    );
}

/// JSON resumido para "Detalhes": sem o texto (já mostrado) e sem listas enormes.
fn detail(v: &Value) -> String {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        for k in ["text", "vectors", "models", "segments"] {
            o.remove(k);
        }
        if o.is_empty() {
            return String::new();
        }
    }
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

fn show(ctx: &Ctx, op: usize, v: &Value) {
    let mut r = MediaResult {
        text: v["text"].as_str().unwrap_or("").into(),
        detail: detail(v).into(),
        ..Default::default()
    };
    match OPS[op].0 {
        "image" => {
            if let Some(path) = v["images"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|i| i["path"].as_str())
            {
                r.file = path.into();
                if let Ok(img) = slint::Image::load_from_path(std::path::Path::new(path)) {
                    r.image = img;
                    r.has_image = true;
                }
            }
        }
        "tts" => {
            if let Some(path) = v["path"].as_str() {
                r.file = path.into();
            }
        }
        _ => {}
    }
    set_result(ctx, op, r);
}

// ------------------------------------------------------------------- rotas --

fn pick_opt<'a>(opts: &'a [&str], index: i32) -> Option<&'a str> {
    if index >= 1 {
        opts.get(index as usize - 1).copied()
    } else {
        None
    }
}

fn opt_index(opts: &[&str], value: &str) -> i32 {
    opts.iter()
        .position(|o| *o == value)
        .map(|i| i as i32 + 1)
        .unwrap_or(0)
}

fn route_detail(route: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    for k in [
        "provider", "model", "size", "aspect_ratio", "resolution", "quality", "voice",
        "format", "speed", "language",
    ] {
        if let Some(v) = route.get(k) {
            if !v.is_null() {
                let s = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                if !s.is_empty() {
                    parts.push(format!("{k}={s}"));
                }
            }
        }
    }
    parts.join(" · ")
}

/// Recarrega a lista de rotas e as opções de provedor a partir do modelo.
fn sync_routes(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    let (media, providers) = routes_model(|m| (m.media.clone(), m.providers.clone()));
    let mut opts: Vec<slint::SharedString> =
        vec!["(padrão do daemon)".into()];
    for p in &providers {
        opts.push(p.as_str().into());
    }
    st.set_route_provider_options(ModelRc::new(VecModel::from(opts)));
    let mut rows: Vec<RouteRow> = Vec::new();
    if let Some(routes) = media["routes"].as_object() {
        for op in ROUTE_OPS {
            if let Some(profiles) = routes.get(op).and_then(|r| r.as_object()) {
                let mut names: Vec<&String> = profiles.keys().collect();
                names.sort();
                for name in names {
                    rows.push(RouteRow {
                        op: op.into(),
                        name: name.as_str().into(),
                        detail: route_detail(&profiles[name]).into(),
                    });
                }
            }
        }
    }
    st.set_route_rows(ModelRc::new(VecModel::from(rows)));
}

fn load_config_routes(ctx: &Ctx, v: &Value) {
    let providers: Vec<String> = v["providers"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| p["name"].as_str())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let media = if v["media"].is_object() {
        v["media"].clone()
    } else {
        json!({})
    };
    routes_model(|m| {
        m.media = media;
        m.providers = providers;
    });
    sync_routes(ctx);
}

fn valid_route_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
}

/// `(op, nome, rota)` a partir do formulário; `Err` = validação local.
fn route_from_form(st: &MediaState) -> Result<(String, String, Value), String> {
    let op_idx = st.get_route_op_index();
    let op = ROUTE_OPS
        .get(op_idx as usize)
        .copied()
        .ok_or("Escolha a operação da rota.")?;
    let name = st.get_route_name().trim().to_string();
    if !valid_route_name(&name) {
        return Err("Nome do perfil inválido: use letras minúsculas, dígitos, . _ -, de 1 a 64 caracteres.".into());
    }
    let mut route = Map::new();
    let p_idx = st.get_route_provider_index();
    if p_idx > 0 {
        let provider = routes_model(|m| m.providers.get(p_idx as usize - 1).cloned())
            .ok_or("Escolha um provedor válido da lista.")?;
        route.insert("provider".into(), json!(provider));
    }
    let manual = st.get_route_model_manual();
    if !manual.trim().is_empty() {
        route.insert("model".into(), json!(manual.trim()));
    } else {
        let m_idx = st.get_route_model_index();
        if m_idx > 0 {
            let model = routes_model(|m| m.model_ids.get(m_idx as usize - 1).cloned())
                .ok_or("Escolha um modelo válido da lista (ou use o campo manual).")?;
            route.insert("model".into(), json!(model));
        }
    }
    match op {
        "image" => {
            if let Some(v) = pick_opt(SIZE_OPTS, st.get_route_size_index()) {
                route.insert("size".into(), json!(v));
            }
            if let Some(v) = pick_opt(ASPECT_OPTS, st.get_route_aspect_index()) {
                route.insert("aspect_ratio".into(), json!(v));
            }
            if let Some(v) = pick_opt(RESOLUTION_OPTS, st.get_route_resolution_index()) {
                route.insert("resolution".into(), json!(v));
            }
            if let Some(v) = pick_opt(QUALITY_OPTS, st.get_route_quality_index()) {
                route.insert("quality".into(), json!(v));
            }
        }
        "tts" => {
            opt(&mut route, "voice", &st.get_route_voice());
            if let Some(v) = pick_opt(FORMAT_OPTS, st.get_route_format_index()) {
                route.insert("format".into(), json!(v));
            }
            let speed = st.get_route_speed();
            if !speed.trim().is_empty() {
                let n: f64 = speed
                    .trim()
                    .replace(',', ".")
                    .parse()
                    .map_err(|_| "Velocidade padrão deve ser um número (ex.: 0.95).")?;
                if !n.is_finite() || n <= 0.0 || n > 4.0 {
                    return Err("Velocidade padrão deve estar entre 0 e 4.".into());
                }
                route.insert("speed".into(), json!(n));
            }
        }
        "transcribe" => {
            if let Some(v) = pick_opt(LANGUAGE_OPTS, st.get_route_language_index()) {
                if v != "auto" {
                    route.insert("language".into(), json!(v));
                }
            }
        }
        _ => {}
    }
    Ok((op.to_string(), name, Value::Object(route)))
}

fn save_media_section(ctx: &Ctx, media: Value) {
    ctx.call(
        "media:routes-saved",
        methods::CONFIG_SECTION_SET,
        json!({"section": "media", "value": media}),
    );
}

fn route_fail(ctx: &Ctx, msg: String) {
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    st.set_route_error(msg.into());
    st.set_route_notice("".into());
    ctx.play(Sfx::Error);
}

fn save_route(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    match route_from_form(&st) {
        Err(e) => route_fail(ctx, e),
        Ok((op, name, route)) => {
            let mut media = routes_model(|m| m.media.clone());
            if !media.is_object() {
                media = json!({});
            }
            let obj = media.as_object_mut().unwrap();
            let routes = obj
                .entry("routes".to_string())
                .or_insert_with(|| json!({}));
            if !routes.is_object() {
                *routes = json!({});
            }
            let profiles = routes
                .as_object_mut()
                .unwrap()
                .entry(op.clone().to_string())
                .or_insert_with(|| json!({}));
            if !profiles.is_object() {
                *profiles = json!({});
            }
            profiles
                .as_object_mut()
                .unwrap()
                .insert(name.clone(), route);
            st.set_route_error("".into());
            st.set_route_notice("".into());
            save_media_section(ctx, media);
        }
    }
}

fn remove_route(ctx: &Ctx, op: &str, name: &str) {
    let mut media = routes_model(|m| m.media.clone());
    if let Some(profiles) = media["routes"][op].as_object_mut() {
        profiles.remove(name);
    }
    save_media_section(ctx, media);
}

fn edit_route(ctx: &Ctx, op: &str, name: &str) {
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    let route = routes_model(|m| m.media["routes"][op][name].clone());
    if !route.is_object() {
        route_fail(ctx, format!("Perfil '{name}' não está mais configurado."));
        return;
    }
    st.set_route_name(name.into());
    st.set_route_op_index(
        ROUTE_OPS.iter().position(|o| *o == op).unwrap_or(0) as i32,
    );
    let provider = route["provider"].as_str().unwrap_or("");
    let p_idx = routes_model(|m| {
        m.providers
            .iter()
            .position(|p| p == provider)
            .map(|i| i as i32 + 1)
            .unwrap_or(0)
    });
    st.set_route_provider_index(p_idx);
    let model = route["model"].as_str().unwrap_or("").to_string();
    st.set_route_model_manual(model.into());
    st.set_route_manual_open(true);
    st.set_route_model_index(0);
    st.set_route_size_index(opt_index(SIZE_OPTS, route["size"].as_str().unwrap_or("")));
    st.set_route_aspect_index(opt_index(
        ASPECT_OPTS,
        route["aspect_ratio"].as_str().unwrap_or(""),
    ));
    st.set_route_resolution_index(opt_index(
        RESOLUTION_OPTS,
        route["resolution"].as_str().unwrap_or(""),
    ));
    st.set_route_quality_index(opt_index(
        QUALITY_OPTS,
        route["quality"].as_str().unwrap_or(""),
    ));
    st.set_route_voice(route["voice"].as_str().unwrap_or("").into());
    st.set_route_format_index(opt_index(
        FORMAT_OPTS,
        route["format"].as_str().unwrap_or(""),
    ));
    st.set_route_speed(
        route["speed"]
            .as_f64()
            .map(|n| n.to_string())
            .unwrap_or_default()
            .into(),
    );
    st.set_route_language_index(opt_index(
        LANGUAGE_OPTS,
        route["language"].as_str().unwrap_or(""),
    ));
    st.set_route_error("".into());
    st.set_route_notice(format!("Editando {op} · {name}; Salvar atualiza este perfil.").into());
}

fn load_models(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    let op = ROUTE_OPS
        .get(st.get_route_op_index() as usize)
        .copied()
        .unwrap_or("image");
    let modality = match op {
        "image" | "describe" => "image",
        "tts" => "speech",
        "transcribe" => "transcription",
        "listen" => "audio",
        "embed" => "embeddings",
        "decide" => "decisions",
        _ => "rerank",
    };
    let p_idx = st.get_route_provider_index();
    let provider = if p_idx > 0 {
        routes_model(|m| m.providers.get(p_idx as usize - 1).cloned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    ctx.call(
        "media:routes-models",
        methods::MEDIA_MODELS,
        json!({"provider": provider, "modality": modality, "limit": 200}),
    );
}

fn show_route_models(ctx: &Ctx, v: &Value) {
    let ids: Vec<String> = v["models"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| m["id"].as_str())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    routes_model(|m| m.model_ids = ids.clone());
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    let mut opts: Vec<slint::SharedString> =
        vec!["(padrão da configuração)".into()];
    for id in &ids {
        opts.push(id.as_str().into());
    }
    st.set_route_model_options(ModelRc::new(VecModel::from(opts)));
    st.set_route_model_index(0);
    st.set_route_notice(
        format!("{} modelo(s) carregados do provedor.", ids.len()).into(),
    );
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let (kind, arg) = action.split_once(':').unwrap_or((action, ""));
    match kind {
        "run" => {
            let Some(op) = OPS.iter().position(|(id, _)| *id == arg) else {
                return;
            };
            match result {
                Ok(v) => show(ctx, op, &v),
                Err(e) => fail(ctx, op, format!("A operação falhou: {e}")),
            }
        }
        "pick" => match result {
            Ok(v) => {
                let path = v["path"].as_str().unwrap_or("");
                let ui = ctx.ui();
                let st = ui.global::<MediaState>();
                if arg == "image" {
                    st.set_image_path(path.into());
                } else {
                    st.set_audio_path(path.into());
                }
            }
            // Cancelar o diálogo não é erro.
            Err(e) if e == "cancelado" => {}
            Err(e) => ctx.toast("error", format!("Não foi possível escolher o arquivo: {e}")),
        },
        "open" => {
            if let Err(e) = result {
                ctx.toast("error", format!("Não foi possível abrir: {e}"));
            }
        }
        "routes" => match result {
            Ok(v) => load_config_routes(ctx, &v),
            Err(e) => route_fail(ctx, format!("Não foi possível ler as rotas: {e}")),
        },
        "routes-saved" => match result {
            Ok(_) => {
                let ui = ctx.ui();
                let st = ui.global::<MediaState>();
                st.set_route_notice("Perfil de rota salvo.".into());
                ctx.call("media:routes", methods::CONFIG_GET, json!({}));
            }
            Err(e) => route_fail(ctx, format!("O daemon recusou salvar a rota: {e}")),
        },
        "routes-models" => match result {
            Ok(v) => show_route_models(ctx, &v),
            Err(e) => route_fail(
                ctx,
                format!("Não foi possível listar os modelos: {e} (use o modelo manual)"),
            ),
        },
        _ => {}
    }
}

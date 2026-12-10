//! Mídia: os 9 métodos `media.*` do daemon. Cada operação tem o próprio
//! resultado (ocupado, erro, texto, imagem/arquivo gerado) em
//! `MediaState.results[op]`; a etiqueta de resposta é `media:run:<op>`.

use super::Reply;
use crate::sound::Sfx;
use crate::ui::{MediaResult, MediaState};
use crate::{with, Ctx};
use kai_protocol::methods;
use serde_json::{json, Map, Value};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::rc::Rc;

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
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    st.set_results(ModelRc::new(VecModel::from(vec![
        MediaResult::default();
        OPS.len()
    ])));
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

pub fn on_enter(_ctx: &Ctx) {}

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
            // Mantém o resultado anterior legível enquanto a nova execução aguarda.
            let mut previous = result_at(ctx, op);
            previous.busy = true;
            previous.error = "".into();
            set_result(ctx, op, previous);
            ctx.call(&format!("media:run:{}", OPS[op].0), OPS[op].1, p);
        }
    }
}

fn pick(ctx: &Ctx, kind: &str) {
    let kind = if kind == "image" { "image" } else { "audio" };
    let ui = ctx.ui();
    let st = ui.global::<MediaState>();
    if !st.get_picking().is_empty() {
        return;
    }
    st.set_picking(kind.into());
    st.set_pick_error("".into());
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
        "pick" => {
            let ui = ctx.ui();
            let st = ui.global::<MediaState>();
            st.set_picking("".into());
            match result {
                Ok(v) => {
                    let path = v["path"].as_str().unwrap_or("");
                    if arg == "image" {
                        st.set_image_path(path.into());
                    } else {
                        st.set_audio_path(path.into());
                    }
                }
                // Cancelar o diálogo não é erro.
                Err(e) if e == "cancelado" => st.set_pick_error("".into()),
                Err(e) => {
                    ctx.toast("error", format!("Não foi possível escolher o arquivo: {e}"));
                    st.set_pick_error(format!("Não foi possível escolher o arquivo: {e}").into());
                    ctx.play(Sfx::Error);
                }
            }
        }
        "open" => {
            let ui = ctx.ui();
            let st = ui.global::<MediaState>();
            match result {
                Ok(_) => st.set_open_error("".into()),
                Err(e) => {
                    let file = st
                        .get_results()
                        .row_data(st.get_op().max(0) as usize)
                        .map(|r| r.file.to_string())
                        .unwrap_or_default();
                    ctx.toast("error", format!("Não foi possível abrir: {e}"));
                    st.set_open_error(format!("Não foi possível abrir {file}: {e}").into());
                    ctx.play(Sfx::Error);
                }
            }
        }
        _ => {}
    }
}

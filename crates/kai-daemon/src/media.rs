//! Media operations against providers: image generation, TTS, transcription,
//! embeddings, vision/audio chat, decisions, reranking and model catalogues.
//!
//! The same core functions back (a) agent tools `media.*` — executed by the
//! daemon after policy classification — and (b) direct daemon methods used by
//! `kai media ...`. Files are always confined to the workspace, inputs read
//! from disk are capped, and every operation resolves its provider through
//! the same config (`media.*` defaults + `first_supporting`).

use crate::app::App;
use crate::config::MediaRouteCfg;
use anyhow::{anyhow, bail, Result};
use kai_providers::{
    b64, Block, ChatRequest, GeneratedImage, ImageRequest, Message, Provider, StreamEvent,
    TtsRequest,
};
use kai_tools::ToolOutput;
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;

const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;

fn arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn resolve_provider(
    app: &App,
    explicit: &str,
    operation: &str,
) -> Result<(String, Arc<dyn Provider>)> {
    let name = if !explicit.is_empty() {
        explicit.to_string()
    } else if let Some(p) = &app.cfg().media.provider {
        p.clone()
    } else {
        app.registry()
            .first_supporting(operation)
            .ok_or_else(|| anyhow!("nenhum provedor configurado para {operation}"))?
    };
    let provider = app.registry().get(&name).ok_or_else(|| {
        anyhow!(
            "provedor '{name}' não configurado (disponíveis: {})",
            app.registry().names().join(", ")
        )
    })?;
    Ok((name, provider))
}

/// Resultado da resolução do perfil (`profile`/`use_case`) de uma chamada.
#[derive(Debug, Clone)]
struct Resolved {
    profile: Option<String>,
    route: Option<MediaRouteCfg>,
    warning: Option<String>,
}

impl Resolved {
    fn route_str(&self, f: impl Fn(&MediaRouteCfg) -> &Option<String>) -> Option<String> {
        self.route
            .as_ref()
            .and_then(|r| f(r).clone())
            .filter(|s| !s.trim().is_empty())
    }
}

/// `profile`, com `use_case` como apelido. Vazio = sem perfil (padrão atual).
fn resolve_profile(app: &App, op: &str, args: &Value) -> Resolved {
    let raw = arg(args, "profile");
    let raw = if raw.trim().is_empty() {
        arg(args, "use_case")
    } else {
        raw
    };
    let name = raw.trim();
    if name.is_empty() {
        return Resolved {
            profile: None,
            route: None,
            warning: None,
        };
    }
    match app.cfg().media.resolve_route(op, name) {
        Some(route) => Resolved {
            profile: Some(name.to_string()),
            route: Some(route),
            warning: None,
        },
        None => Resolved {
            profile: Some(name.to_string()),
            route: None,
            warning: Some(format!(
                "perfil '{name}' não configurado para {op}; usando o padrão atual"
            )),
        },
    }
}

/// Provedor: argumento explícito > perfil > `media.provider`/`first_supporting`.
fn route_provider_arg(args: &Value, r: &Resolved) -> String {
    let explicit = arg(args, "provider");
    if !explicit.trim().is_empty() {
        return explicit.to_string();
    }
    r.route_str(|c| &c.provider).unwrap_or_default()
}

/// Modelo: argumento explícito > perfil > `media.<op>_model` atual.
fn route_model(app: &App, cfg_op: &str, args: &Value, r: &Resolved) -> String {
    let explicit = arg(args, "model");
    if !explicit.trim().is_empty() {
        return explicit.to_string();
    }
    if let Some(m) = r.route_str(|c| &c.model) {
        return m;
    }
    cfg_model(app, cfg_op, "")
}

/// Default da operação: argumento explícito > default do perfil.
fn pick_default(
    args: &Value,
    key: &str,
    r: &Resolved,
    f: impl Fn(&MediaRouteCfg) -> &Option<String>,
) -> Option<String> {
    let explicit = arg(args, key);
    if !explicit.trim().is_empty() {
        return Some(explicit.to_string());
    }
    r.route_str(f)
}

fn finish(mut text: String, mut detail: Value, r: &Resolved) -> Result<(String, Value)> {
    if let Some(warning) = &r.warning {
        text = format!("[aviso: {warning}]\n{text}");
    }
    if let Some(o) = detail.as_object_mut() {
        o.insert(
            "profile".into(),
            r.profile.as_ref().map(|p| json!(p)).unwrap_or(Value::Null),
        );
        if let Some(warning) = &r.warning {
            o.insert("warning".into(), json!(warning));
        }
    }
    Ok((text, detail))
}

fn cfg_model(app: &App, op: &str, explicit: &str) -> String {
    if !explicit.is_empty() {
        return explicit.to_string();
    }
    let m = &app.cfg().media;
    let v = match op {
        "image" => m.image_model.clone(),
        "tts" => m.tts_model.clone(),
        "transcribe" => m.transcription_model.clone(),
        "embeddings" => m.embedding_model.clone(),
        "vision" => m.vision_model.clone(),
        "audio" => m.audio_model.clone(),
        "decisions" => m.decision_model.clone(),
        "rerank" => m.rerank_model.clone(),
        _ => None,
    };
    v.unwrap_or_default()
}

fn read_workspace_file(app: &App, raw: &str) -> Result<(Vec<u8>, String)> {
    if raw.trim().is_empty() {
        bail!("path vazio");
    }
    let path = kai_tools::confine(raw, &app.workspace())?;
    let meta = std::fs::metadata(&path)?;
    if meta.is_dir() {
        bail!("{} é um diretório", path.display());
    }
    if meta.len() > MAX_FILE_BYTES {
        bail!(
            "arquivo de {} MiB excede o limite de {} MiB",
            meta.len() / (1024 * 1024),
            MAX_FILE_BYTES / (1024 * 1024)
        );
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)?.read_to_end(&mut bytes)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "arquivo".into());
    Ok((bytes, name))
}

fn extension_of(name: &str) -> String {
    name.rsplit('.').next().unwrap_or("").to_lowercase()
}

pub fn media_type_for(path: &str) -> &'static str {
    match extension_of(path).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "webm" => "audio/webm",
        "m4a" | "mp4" => "audio/mp4",
        _ => "application/octet-stream",
    }
}

fn audio_format_for(path: &str) -> String {
    match extension_of(path).as_str() {
        "mp3" => "mp3".into(),
        "wav" => "wav".into(),
        "ogg" | "opus" => "ogg".into(),
        "flac" => "flac".into(),
        "webm" => "webm".into(),
        "m4a" | "mp4" => "mp4".into(),
        other => other.to_string(),
    }
}

fn save_bytes(app: &App, raw: &str, bytes: &[u8]) -> Result<PathBuf> {
    let path = kai_tools::confine_write(raw, &app.workspace())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, bytes)?;
    Ok(path)
}

fn download(url: &str) -> Result<Vec<u8>> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        bail!("URL não-http(s): {url}");
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(120))
        .build();
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| anyhow!("download falhou: {e}"))?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(MAX_DOWNLOAD_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| anyhow!("download falhou: {e}"))?;
    Ok(bytes)
}

fn image_bytes(img: &GeneratedImage) -> Result<Vec<u8>> {
    if let Some(b64) = &img.b64_json {
        return b64::decode(b64).map_err(|e| anyhow!("imagem base64 inválida: {e}"));
    }
    if let Some(url) = &img.url {
        return download(url);
    }
    bail!("provedor não retornou URL nem base64 da imagem")
}

fn provider_err(op: &str, name: &str, e: kai_providers::ProviderError) -> anyhow::Error {
    anyhow!("{op} via {name} falhou [{:?}]: {}", e.kind, e.message)
}

fn num_arg(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(|v| v.as_f64())
}

// --- operations: each returns (human text, structured JSON) ----------------

pub fn image_generate(app: &App, args: &Value) -> Result<(String, Value)> {
    let prompt = arg(args, "prompt");
    if prompt.trim().is_empty() {
        bail!("prompt vazio");
    }
    let r = resolve_profile(app, "image", args);
    let (pname, provider) = resolve_provider(app, &route_provider_arg(args, &r), "image")?;
    let model = route_model(app, "image", args, &r);
    let mut references = Vec::new();
    if let Some(arr) = args.get("references").and_then(|r| r.as_array()) {
        for r in arr {
            let s = r.as_str().unwrap_or("");
            if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("data:") {
                references.push(s.to_string());
            } else if !s.is_empty() {
                let (bytes, _name) = read_workspace_file(app, s)?;
                references.push(format!(
                    "data:{};base64,{}",
                    media_type_for(s),
                    b64::encode(&bytes)
                ));
            }
        }
    }
    let req = ImageRequest {
        prompt: prompt.to_string(),
        model: model.clone(),
        n: args
            .get("n")
            .and_then(|n| n.as_u64())
            .unwrap_or(1)
            .clamp(1, 10) as u32,
        aspect_ratio: pick_default(args, "aspect_ratio", &r, |c| &c.aspect_ratio),
        resolution: pick_default(args, "resolution", &r, |c| &c.resolution),
        size: pick_default(args, "size", &r, |c| &c.size),
        quality: pick_default(args, "quality", &r, |c| &c.quality),
        output_format: owned_none(arg(args, "output_format")),
        seed: args.get("seed").and_then(|v| v.as_i64()),
        input_references: references,
    };
    let imgs = provider
        .generate_image(&req)
        .map_err(|e| provider_err("geração de imagem", &pname, e))?;
    if imgs.is_empty() {
        bail!("provedor não retornou nenhuma imagem");
    }
    let out = if arg(args, "out").is_empty() {
        "generated.png"
    } else {
        arg(args, "out")
    };
    let mut saved = Vec::new();
    for (i, img) in imgs.iter().enumerate() {
        let bytes = image_bytes(img)?;
        let target = if imgs.len() > 1 {
            let ext = extension_of(out);
            let stem = out.rsplit_once('.').map(|(s, _)| s).unwrap_or(out);
            if ext.is_empty() {
                format!("{stem}-{i}")
            } else {
                format!("{stem}-{i}.{ext}")
            }
        } else {
            out.to_string()
        };
        let path = save_bytes(app, &target, &bytes)?;
        saved.push(json!({
            "path": path.display().to_string(),
            "media_type": img.media_type,
            "bytes": bytes.len(),
            "url": img.url,
        }));
    }
    let text = format!(
        "imagem gerada via {pname} (modelo {}): {}",
        if model.is_empty() {
            "(padrão do provedor)"
        } else {
            &model
        },
        saved
            .iter()
            .filter_map(|s| s["path"].as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    finish(
        text,
        json!({"provider": pname, "model": model, "images": saved}),
        &r,
    )
}

pub fn tts(app: &App, args: &Value) -> Result<(String, Value)> {
    let text = if !arg(args, "text").is_empty() {
        arg(args, "text")
    } else {
        arg(args, "input")
    };
    if text.trim().is_empty() {
        bail!("texto vazio para TTS");
    }
    let r = resolve_profile(app, "tts", args);
    let (pname, provider) = resolve_provider(app, &route_provider_arg(args, &r), "tts")?;
    let format =
        pick_default(args, "format", &r, |c| &c.format).unwrap_or_else(|| "mp3".to_string());
    let voice = if !arg(args, "voice").is_empty() {
        arg(args, "voice").to_string()
    } else {
        r.route_str(|c| &c.voice)
            .or_else(|| app.cfg().media.tts_voice.clone())
            .unwrap_or_default()
    };
    let req = TtsRequest {
        input: text.to_string(),
        model: route_model(app, "tts", args, &r),
        voice,
        format: format.to_string(),
        speed: num_arg(args, "speed")
            .map(|s| s as f32)
            .or_else(|| r.route.as_ref().and_then(|c| c.speed).map(|s| s as f32)),
        instructions: owned_none(arg(args, "instructions")),
    };
    let bytes = provider
        .text_to_speech(&req)
        .map_err(|e| provider_err("TTS", &pname, e))?;
    let out = if arg(args, "out").is_empty() {
        format!("speech.{format}")
    } else {
        arg(args, "out").to_string()
    };
    let path = save_bytes(app, &out, &bytes)?;
    finish(
        format!(
            "áudio gerado via {pname}: {} ({} bytes)",
            path.display(),
            bytes.len()
        ),
        json!({"provider": pname, "model": req.model, "voice": req.voice, "path": path.display().to_string(), "bytes": bytes.len(), "format": format}),
        &r,
    )
}

pub fn transcribe(app: &App, args: &Value) -> Result<(String, Value)> {
    let path = arg(args, "path");
    let (bytes, _name) = read_workspace_file(app, path)?;
    let r = resolve_profile(app, "transcribe", args);
    let (pname, provider) = resolve_provider(app, &route_provider_arg(args, &r), "transcribe")?;
    let model = route_model(app, "transcribe", args, &r);
    let format = audio_format_for(path);
    let verbose = args
        .get("verbose")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let language = pick_default(args, "language", &r, |c| &c.language);
    let out = provider
        .transcribe(
            &model,
            &b64::encode(&bytes),
            &format,
            language.as_deref(),
            verbose,
        )
        .map_err(|e| provider_err("transcrição", &pname, e))?;
    let mut text = format!(
        "[transcrição via {pname} ({})]\n{}",
        if model.is_empty() { "padrão" } else { &model },
        out.text
    );
    if let Some(lang) = &out.language {
        text.push_str(&format!("\n[idioma: {lang}]"));
    }
    if let Some(d) = out.duration {
        text.push_str(&format!("\n[duração: {d:.1}s]"));
    }
    finish(
        text.clone(),
        json!({
            "provider": pname, "model": model, "text": out.text,
            "language": out.language, "duration": out.duration, "segments": out.segments,
        }),
        &r,
    )
}

fn chat_with_blocks(
    app: &App,
    provider_name: &str,
    provider: &Arc<dyn Provider>,
    model: &str,
    blocks: Vec<Block>,
) -> Result<String> {
    let req = ChatRequest {
        model: model.to_string(),
        system: app.system_prompt(kai_core::Profile::Interactive),
        messages: vec![Message {
            role: kai_providers::Role::User,
            blocks,
        }],
        tools: vec![],
        ..ChatRequest::default()
    };
    let completion = provider
        .chat(&req, &mut |_: StreamEvent| {})
        .map_err(|e| provider_err("chat multimodal", provider_name, e))?;
    let text = completion.text();
    if text.trim().is_empty() {
        bail!("modelo não retornou texto");
    }
    Ok(text)
}

pub fn describe_image(app: &App, args: &Value) -> Result<(String, Value)> {
    let path = arg(args, "path");
    let prompt = if arg(args, "prompt").is_empty() {
        "Descreva esta imagem em detalhes, incluindo texto visível."
    } else {
        arg(args, "prompt")
    };
    let r = resolve_profile(app, "describe", args);
    let (pname, provider) = resolve_provider(app, &route_provider_arg(args, &r), "vision")?;
    let model = route_model(app, "vision", args, &r);
    let (bytes, _name) = read_workspace_file(app, path)?;
    let blocks = vec![
        Block::text(prompt.to_string()),
        Block::image_b64(media_type_for(path), b64::encode(&bytes)),
    ];
    let text = chat_with_blocks(app, &pname, &provider, &model, blocks)?;
    finish(
        text.clone(),
        json!({"provider": pname, "model": model, "path": path, "text": text}),
        &r,
    )
}

pub fn listen_audio(app: &App, args: &Value) -> Result<(String, Value)> {
    let path = arg(args, "path");
    let prompt = if arg(args, "prompt").is_empty() {
        "Transcreva e resuma este áudio."
    } else {
        arg(args, "prompt")
    };
    let r = resolve_profile(app, "listen", args);
    let (pname, provider) = resolve_provider(app, &route_provider_arg(args, &r), "audio")?;
    let model = route_model(app, "audio", args, &r);
    let (bytes, _name) = read_workspace_file(app, path)?;
    let blocks = vec![
        Block::text(prompt.to_string()),
        Block::audio(b64::encode(&bytes), audio_format_for(path)),
    ];
    let text = chat_with_blocks(app, &pname, &provider, &model, blocks)?;
    finish(
        text.clone(),
        json!({"provider": pname, "model": model, "path": path, "text": text}),
        &r,
    )
}

pub fn embed(app: &App, args: &Value) -> Result<(String, Value)> {
    let mut texts: Vec<String> = Vec::new();
    if let Some(arr) = args.get("texts").and_then(|t| t.as_array()) {
        texts = arr
            .iter()
            .filter_map(|t| t.as_str().map(|s| s.to_string()))
            .collect();
    }
    if texts.is_empty() && !arg(args, "text").is_empty() {
        texts.push(arg(args, "text").to_string());
    }
    if texts.is_empty() {
        bail!("nenhum texto para embedding");
    }
    let r = resolve_profile(app, "embed", args);
    let (pname, provider) = resolve_provider(app, &route_provider_arg(args, &r), "embeddings")?;
    let model = route_model(app, "embeddings", args, &r);
    let vecs = provider
        .embeddings(&model, &texts)
        .map_err(|e| provider_err("embeddings", &pname, e))?;
    let dim = vecs.first().map(|v| v.len()).unwrap_or(0);
    let preview: Vec<Value> = vecs
        .iter()
        .map(|v| Value::Array(v.iter().take(4).map(|x| json!(x)).collect()))
        .collect();
    finish(
        format!(
            "embeddings via {pname}: {n} texto(s), dimensão {dim}",
            n = vecs.len()
        ),
        json!({"provider": pname, "model": model, "count": vecs.len(), "dim": dim, "preview": preview, "vectors": vecs}),
        &r,
    )
}

pub fn decide(app: &App, args: &Value) -> Result<(String, Value)> {
    let questions = args
        .get("questions")
        .cloned()
        .ok_or_else(|| anyhow!("questions obrigatório"))?;
    let state = args
        .get("state")
        .cloned()
        .unwrap_or_else(|| json!(arg(args, "state_text")));
    let r = resolve_profile(app, "decide", args);
    let (pname, provider) = resolve_provider(app, &route_provider_arg(args, &r), "decisions")?;
    let model = route_model(app, "decisions", args, &r);
    if model.is_empty() && provider.kind() != "mock" {
        bail!("modele de decisions não configurado (media.decision_model ou arg model)");
    }
    let answers = provider
        .decisions(&model, state, questions)
        .map_err(|e| provider_err("decisions", &pname, e))?;
    let text = format!(
        "decisões via {pname}: {}",
        serde_json::to_string_pretty(&answers["answers"]).unwrap_or_default()
    );
    finish(
        text,
        json!({"provider": pname, "model": model, "result": answers}),
        &r,
    )
}

pub fn models(app: &App, args: &Value) -> Result<(String, Value)> {
    let modality = empty_none(arg(args, "modality"));
    let query = empty_none(arg(args, "query"));
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "embeddings")?;
    let list = provider
        .list_models(modality, query)
        .map_err(|e| provider_err("listagem de modelos", &pname, e))?;
    let limit = args.get("limit").and_then(|l| l.as_u64()).unwrap_or(60) as usize;
    let mut lines = vec![format!("{} modelo(s) via {pname}:", list.len())];
    for m in list.iter().take(limit.max(1)) {
        let price = match (m.price_in_per_1m, m.price_out_per_1m) {
            (Some(i), Some(o)) => format!(" ${i:.2}/${o:.2} por 1M"),
            (Some(i), None) => format!(" ${i:.2} por 1M (entrada)"),
            (None, Some(o)) => format!(" ${o:.2} por 1M (saída)"),
            (None, None) => String::new(),
        };
        let intel = m
            .intelligence_index
            .map(|v| format!(" inteligência {v}"))
            .unwrap_or_default();
        lines.push(format!(
            "{}  in:[{}] out:[{}] ctx={}{}{}",
            m.id,
            m.input_modalities.join(","),
            m.output_modalities.join(","),
            m.context_length,
            price,
            intel,
        ));
        if m.is_free() {
            lines.last_mut().unwrap().push_str(" [free]");
        }
    }
    Ok((
        lines.join("\n"),
        json!({"provider": pname, "count": list.len(), "models": list}),
    ))
}

pub fn rerank(app: &App, args: &Value) -> Result<(String, Value)> {
    let query = arg(args, "query");
    let documents: Vec<String> = args
        .get("documents")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|d| d.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if query.is_empty() || documents.is_empty() {
        bail!("query e documents são obrigatórios");
    }
    let r = resolve_profile(app, "rerank", args);
    let (pname, provider) = resolve_provider(app, &route_provider_arg(args, &r), "rerank")?;
    let model = route_model(app, "rerank", args, &r);
    let top_n = args.get("top_n").and_then(|n| n.as_u64()).unwrap_or(5) as usize;
    let hits = provider
        .rerank(&model, query, &documents, top_n)
        .map_err(|e| provider_err("rerank", &pname, e))?;
    let mut lines = Vec::new();
    let detail: Vec<Value> = hits
        .iter()
        .map(|h| {
            let doc = documents
                .get(h.index)
                .map(|d| d.chars().take(120).collect::<String>())
                .unwrap_or_default();
            lines.push(format!("{:.4}  [{}] {}", h.score, h.index, doc));
            json!({"index": h.index, "score": h.score, "document": doc})
        })
        .collect();
    finish(
        lines.join("\n"),
        json!({"provider": pname, "model": model, "results": detail}),
        &r,
    )
}

fn owned_none(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn empty_none(s: &str) -> Option<&str> {
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Entry point used by the agent tool executor.
pub fn exec_tool(app: &App, tool: &str, args: &Value) -> ToolOutput {
    let result = match tool {
        "media.image_generate" => image_generate(app, args),
        "media.tts" => tts(app, args),
        "media.transcribe" => transcribe(app, args),
        "media.describe_image" => describe_image(app, args),
        "media.listen" => listen_audio(app, args),
        "media.embed" => embed(app, args),
        "media.decide" => decide(app, args),
        "media.models" => models(app, args),
        "media.rerank" => rerank(app, args),
        other => return ToolOutput::err(format!("ferramenta de mídia desconhecida: {other}")),
    };
    match result {
        Ok((text, detail)) => {
            {
                let mut st = app.store.lock().unwrap();
                let _ = st.audit(
                    "agent",
                    "",
                    "media.tool",
                    &json!({
                        "tool": tool,
                        "provider": detail.get("provider"),
                        "model": detail.get("model"),
                        "profile": detail.get("profile"),
                        "warning": detail.get("warning"),
                    }),
                );
            }
            ToolOutput::ok(text)
        }
        Err(e) => ToolOutput::err(format!("{tool} falhou: {e}")),
    }
}

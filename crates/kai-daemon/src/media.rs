//! Media operations against providers: image generation, TTS, transcription,
//! embeddings, vision/audio chat, decisions, reranking and model catalogues.
//!
//! The same core functions back (a) agent tools `media.*` — executed by the
//! daemon after policy classification — and (b) direct daemon methods used by
//! `kai media ...`. Files are always confined to the workspace, inputs read
//! from disk are capped, and every operation resolves its provider through
//! the same config (`media.*` defaults + `first_supporting`).

use crate::app::App;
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
    // Anti-SSRF (issue #13): a URL devolvida pelo provedor precisa ser
    // http(s) para host público e cada redirect é revalidado antes do GET
    // (CDNs públicas seguem permitidas; IPs privados/loopback, não).
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(120))
        .redirects(0)
        .build();
    kai_tools::net::fetch_limited(&agent, url, MAX_DOWNLOAD_BYTES)
        .map_err(|e| anyhow!("download falhou: {e}"))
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
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "image")?;
    let model = cfg_model(app, "image", arg(args, "model"));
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
        aspect_ratio: owned_none(arg(args, "aspect_ratio")),
        resolution: owned_none(arg(args, "resolution")),
        size: owned_none(arg(args, "size")),
        quality: owned_none(arg(args, "quality")),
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
    Ok((
        text,
        json!({"provider": pname, "model": model, "images": saved}),
    ))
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
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "tts")?;
    let format = if arg(args, "format").is_empty() {
        "mp3"
    } else {
        arg(args, "format")
    };
    let voice = if !arg(args, "voice").is_empty() {
        arg(args, "voice").to_string()
    } else {
        app.cfg().media.tts_voice.clone().unwrap_or_default()
    };
    let req = TtsRequest {
        input: text.to_string(),
        model: cfg_model(app, "tts", arg(args, "model")),
        voice,
        format: format.to_string(),
        speed: num_arg(args, "speed").map(|s| s as f32),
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
    Ok((
        format!(
            "áudio gerado via {pname}: {} ({} bytes)",
            path.display(),
            bytes.len()
        ),
        json!({"provider": pname, "model": req.model, "voice": req.voice, "path": path.display().to_string(), "bytes": bytes.len(), "format": format}),
    ))
}

pub fn transcribe(app: &App, args: &Value) -> Result<(String, Value)> {
    let path = arg(args, "path");
    let (bytes, _name) = read_workspace_file(app, path)?;
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "transcribe")?;
    let model = cfg_model(app, "transcribe", arg(args, "model"));
    let format = audio_format_for(path);
    let verbose = args
        .get("verbose")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let out = provider
        .transcribe(
            &model,
            &b64::encode(&bytes),
            &format,
            empty_none(arg(args, "language")),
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
    Ok((
        text.clone(),
        json!({
            "provider": pname, "model": model, "text": out.text,
            "language": out.language, "duration": out.duration, "segments": out.segments,
        }),
    ))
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
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "vision")?;
    let model = cfg_model(app, "vision", arg(args, "model"));
    let (bytes, _name) = read_workspace_file(app, path)?;
    let blocks = vec![
        Block::text(prompt.to_string()),
        Block::image_b64(media_type_for(path), b64::encode(&bytes)),
    ];
    let text = chat_with_blocks(app, &pname, &provider, &model, blocks)?;
    Ok((
        text.clone(),
        json!({"provider": pname, "model": model, "path": path, "text": text}),
    ))
}

pub fn listen_audio(app: &App, args: &Value) -> Result<(String, Value)> {
    let path = arg(args, "path");
    let prompt = if arg(args, "prompt").is_empty() {
        "Transcreva e resuma este áudio."
    } else {
        arg(args, "prompt")
    };
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "audio")?;
    let model = cfg_model(app, "audio", arg(args, "model"));
    let (bytes, _name) = read_workspace_file(app, path)?;
    let blocks = vec![
        Block::text(prompt.to_string()),
        Block::audio(b64::encode(&bytes), audio_format_for(path)),
    ];
    let text = chat_with_blocks(app, &pname, &provider, &model, blocks)?;
    Ok((
        text.clone(),
        json!({"provider": pname, "model": model, "path": path, "text": text}),
    ))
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
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "embeddings")?;
    let model = cfg_model(app, "embeddings", arg(args, "model"));
    let vecs = provider
        .embeddings(&model, &texts)
        .map_err(|e| provider_err("embeddings", &pname, e))?;
    let dim = vecs.first().map(|v| v.len()).unwrap_or(0);
    let preview: Vec<Value> = vecs
        .iter()
        .map(|v| Value::Array(v.iter().take(4).map(|x| json!(x)).collect()))
        .collect();
    Ok((
        format!(
            "embeddings via {pname}: {n} texto(s), dimensão {dim}",
            n = vecs.len()
        ),
        json!({"provider": pname, "model": model, "count": vecs.len(), "dim": dim, "preview": preview, "vectors": vecs}),
    ))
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
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "decisions")?;
    let model = cfg_model(app, "decisions", arg(args, "model"));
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
    Ok((
        text,
        json!({"provider": pname, "model": model, "result": answers}),
    ))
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
        lines.push(format!(
            "{}  in:[{}] out:[{}] ctx={}{}",
            m.id,
            m.input_modalities.join(","),
            m.output_modalities.join(","),
            m.context_length,
            if m.is_free() { " [free]" } else { "" }
        ));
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
    let (pname, provider) = resolve_provider(app, arg(args, "provider"), "rerank")?;
    let model = cfg_model(app, "rerank", arg(args, "model"));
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
    Ok((
        lines.join("\n"),
        json!({"provider": pname, "model": model, "results": detail}),
    ))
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
        Ok((text, _detail)) => ToolOutput::ok(text),
        Err(e) => ToolOutput::err(format!("{tool} falhou: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regressão (issue #13): URL de provedor para IP privado/loopback é
    /// recusada antes de qualquer conexão (validação literal, sem rede).
    #[test]
    fn download_recusa_url_privada_do_provedor() {
        for url in [
            "http://127.0.0.1:9999/imagem.png",
            "https://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/imagem.png",
            "http://192.168.1.1/imagem.png",
            "https://[::1]/imagem.png",
            "http://localhost/imagem.png",
            "file:///etc/passwd",
        ] {
            let err = download(url).expect_err(&format!("deveria recusar {url}"));
            assert!(err.to_string().contains("download falhou"), "{url}: {err}");
        }
    }
}

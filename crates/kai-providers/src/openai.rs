//! OpenAI Chat Completions adapter. Also covers every OpenAI-compatible
//! endpoint: OpenRouter, vLLM, llama.cpp server, LM Studio, etc.

use crate::{
    map_ureq_error, read_limited, read_limited_json, usage_or_estimate, AuthStyle, Block,
    ChatRequest, Completion, ErrorKind, GeneratedImage, ImageRequest, Message, ModelInfo, Provider,
    ProviderError, Role, SseLines, StopReason, StreamEvent, Transcription, TtsRequest,
    MAX_RESPONSE_BYTES,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::time::Duration;
use url::{Host, Url};

pub struct OpenAiCompat {
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub default_model: String,
    pub include_usage: bool,
    /// Extra headers on every request (OpenRouter attribution headers).
    pub extra_headers: Vec<(String, String)>,
    /// OpenRouter `provider` routing object, sent when set.
    pub provider_routing: Option<Value>,
    /// Explicit auth scheme; defaults to Bearer.
    pub auth: AuthStyle,
    /// Models declared in config (needed when the gateway has no catalogue).
    pub static_models: Vec<ModelInfo>,
}

impl OpenAiCompat {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        default_model: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            base_url: base_url.into(),
            api_key: api_key.into(),
            default_model: default_model.into(),
            include_usage: true,
            extra_headers: Vec::new(),
            provider_routing: None,
            auth: AuthStyle::Bearer,
            static_models: Vec::new(),
        }
    }

    pub fn endpoint(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }

    pub fn url(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.base_url.trim_end_matches('/'))
    }

    /// Apply auth + extra headers to a ureq request builder.
    pub fn authorize(&self, call: ureq::Request) -> ureq::Request {
        let mut call = call;
        match &self.auth {
            AuthStyle::None => {}
            AuthStyle::Bearer if !self.api_key.is_empty() => {
                call = call.set("authorization", &format!("Bearer {}", self.api_key));
            }
            AuthStyle::Header(name) if !self.api_key.is_empty() => {
                call = call.set(name, &self.api_key);
            }
            _ => {}
        }
        for (k, v) in &self.extra_headers {
            call = call.set(k, v);
        }
        call
    }

    pub fn agent(&self) -> ureq::Agent {
        let builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(300));
        if self.is_local() {
            return builder.redirects(0).try_proxy_from_env(false).build();
        }
        builder.build()
    }

    fn with_routing(&self, body: &mut Value) {
        if let Some(r) = &self.provider_routing {
            if !r.is_null() {
                body["provider"] = r.clone();
            }
        }
    }
}

#[derive(Default)]
struct CallAcc {
    id: String,
    name: String,
    args: String,
}

#[derive(Default)]
struct Acc {
    text: String,
    thinking: String,
    images: Vec<Block>,
    calls: BTreeMap<usize, CallAcc>,
    usage_in: Option<u64>,
    usage_out: Option<u64>,
    finish: Option<String>,
}

impl Acc {
    fn finish(&self, req: &ChatRequest) -> Completion {
        let mut blocks = Vec::new();
        if !self.thinking.is_empty() {
            blocks.push(Block::thinking(self.thinking.clone()));
        }
        if !self.text.is_empty() {
            blocks.push(Block::text(self.text.clone()));
        }
        for c in self.calls.values() {
            let args: Value =
                serde_json::from_str(&c.args).unwrap_or_else(|_| json!({"_raw": c.args}));
            blocks.push(Block::tool_call(c.name.clone(), c.id.clone(), args));
        }
        blocks.extend(self.images.iter().cloned());
        let stop = if !self.calls.is_empty() {
            StopReason::ToolCalls
        } else if self.finish.as_deref() == Some("length") {
            StopReason::Length
        } else {
            StopReason::Stop
        };
        let usage = usage_or_estimate(req, &blocks, self.usage_in, self.usage_out);
        Completion {
            blocks,
            usage,
            stop,
        }
    }
}

impl Provider for OpenAiCompat {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> &'static str {
        "openai-compatible"
    }

    fn is_local(&self) -> bool {
        ureq::post(&self.endpoint()).request_url().is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url
                    .host()
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    }

    fn chat(
        &self,
        req: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<Completion, ProviderError> {
        let model = if req.model.is_empty() {
            self.default_model.clone()
        } else {
            req.model.clone()
        };
        let mut body = json!({
            "model": model,
            "messages": to_openai_messages(req),
            "stream": true,
        });
        if !req.tools.is_empty() {
            body["tools"] = Value::Array(req.tools.iter().map(|t| json!({
                "type": "function",
                "function": {"name": t.name, "description": t.description, "parameters": t.schema}
            })).collect());
        }
        if req.max_tokens > 0 {
            body["max_tokens"] = json!(req.max_tokens);
        }
        if req.temperature > 0.0 {
            body["temperature"] = json!(req.temperature);
        }
        if self.include_usage {
            body["stream_options"] = json!({"include_usage": true});
        }
        if !req.modalities.is_empty() {
            body["modalities"] = json!(req.modalities);
        }
        if let Some(cfg) = &req.image_config {
            body["image_config"] = cfg.clone();
        }
        if let Some(effort) = &req.reasoning_effort {
            body["reasoning"] = json!({"effort": effort});
        }
        if let Some(rf) = &req.response_format {
            body["response_format"] = rf.clone();
        }
        if let Some(pr) = &req.provider_routing {
            body["provider"] = pr.clone();
        }
        self.with_routing(&mut body);

        let agent = self.agent();
        let call = self
            .authorize(agent.post(&self.endpoint()))
            .set("content-type", "application/json");
        let resp = call.send_json(body).map_err(map_ureq_error)?;
        let ctype = resp.header("content-type").unwrap_or("").to_string();

        if ctype.contains("text/event-stream") {
            let mut acc = Acc::default();
            let reader = BufReader::new(resp.into_reader());
            for line in SseLines::new(reader) {
                let line = line?;
                let data = match line.strip_prefix("data:") {
                    Some(d) => d.trim(),
                    None => continue,
                };
                if data.is_empty() {
                    continue;
                }
                if data == "[DONE]" {
                    break;
                }
                let v: Value = match serde_json::from_str(data) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if let Some(err) = v.get("error") {
                    return Err(ProviderError::new(ErrorKind::Server, err.to_string()));
                }
                ingest(&v, &mut acc, on_event);
            }
            Ok(acc.finish(req))
        } else {
            let bytes = read_limited(resp.into_reader(), MAX_RESPONSE_BYTES)?;
            let text = String::from_utf8(bytes)
                .map_err(|e| ProviderError::new(ErrorKind::Transport, e.to_string()))?;
            let v: Value = serde_json::from_str(&text).map_err(|e| {
                ProviderError::new(ErrorKind::Server, format!("resposta não-JSON: {e}: {text}"))
            })?;
            if let Some(err) = v.get("error") {
                return Err(ProviderError::new(ErrorKind::Server, err.to_string()));
            }
            parse_full(&v, req)
        }
    }

    fn operations(&self) -> &'static [&'static str] {
        &["embeddings", "tts", "image"]
    }

    fn capabilities(&self, model: &str) -> Option<crate::ModelCaps> {
        self.static_models
            .iter()
            .find(|m| m.id == model)
            .map(|m| m.caps())
    }

    fn list_models(
        &self,
        modality: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<ModelInfo>, ProviderError> {
        if !self.static_models.is_empty() {
            let q = query.unwrap_or("");
            let m = modality.map(|m| m.to_lowercase());
            let list: Vec<ModelInfo> = self
                .static_models
                .iter()
                .filter(|info| {
                    let mod_ok = m
                        .as_deref()
                        .map(|modality| {
                            modality == "all"
                                || info.input_modalities.iter().any(|x| x == modality)
                                || info.output_modalities.iter().any(|x| x == modality)
                        })
                        .unwrap_or(true);
                    let q_ok = q.is_empty() || info.id.contains(q) || info.name.contains(q);
                    mod_ok && q_ok
                })
                .cloned()
                .collect();
            return Ok(list);
        }
        let mut url = self.url("/models");
        if let Some(q) = query {
            if !q.is_empty() {
                url.push_str(&format!("?q={}", urlencoding(q)));
            }
        }
        let resp = self
            .authorize(self.agent().get(&url))
            .call()
            .map_err(map_ureq_error)?;
        let v: Value = read_limited_json(resp.into_reader(), MAX_RESPONSE_BYTES)?;
        let mut out = Vec::new();
        if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
            for m in arr {
                let id = m.get("id").and_then(|i| i.as_str()).unwrap_or("");
                if id.is_empty() {
                    continue;
                }
                out.push(ModelInfo {
                    id: id.to_string(),
                    name: m
                        .get("id")
                        .and_then(|n| n.as_str())
                        .unwrap_or(id)
                        .to_string(),
                    input_modalities: vec!["text".into()],
                    output_modalities: vec!["text".into()],
                    ..ModelInfo::default()
                });
            }
        }
        Ok(out)
    }

    fn embeddings(&self, model: &str, inputs: &[String]) -> Result<Vec<Vec<f32>>, ProviderError> {
        if inputs.is_empty() {
            return Ok(vec![]);
        }
        let model = if model.is_empty() {
            self.default_model.clone()
        } else {
            model.to_string()
        };
        let mut body = json!({"model": model, "input": inputs, "encoding_format": "float"});
        self.with_routing(&mut body);
        let resp = self
            .authorize(self.agent().post(&self.url("/embeddings")))
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(map_ureq_error)?;
        let v: Value = read_limited_json(resp.into_reader(), MAX_RESPONSE_BYTES)?;
        parse_embeddings(&v)
    }

    fn text_to_speech(&self, req: &TtsRequest) -> Result<Vec<u8>, ProviderError> {
        let model = if req.model.is_empty() {
            self.default_model.clone()
        } else {
            req.model.clone()
        };
        let mut body = json!({
            "model": model,
            "input": req.input,
            "response_format": if req.format.is_empty() { "mp3" } else { &req.format },
        });
        if !req.voice.is_empty() {
            body["voice"] = json!(req.voice);
        }
        if let Some(speed) = req.speed {
            body["speed"] = json!(speed);
        }
        if let Some(ins) = &req.instructions {
            if !ins.is_empty() {
                body["instructions"] = json!(ins);
            }
        }
        self.with_routing(&mut body);
        let resp = self
            .authorize(self.agent().post(&self.url("/audio/speech")))
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(map_ureq_error)?;
        let ctype = resp.header("content-type").unwrap_or("").to_string();
        let mut bytes = Vec::new();
        resp.into_reader()
            .take(64 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|e| ProviderError::new(ErrorKind::Transport, e.to_string()))?;
        if ctype.contains("application/json") {
            // Some gateways wrap audio in JSON ({audio: b64} or {url}).
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(b64) = v.get("audio").and_then(|a| a.as_str()) {
                    return crate::b64::decode(b64)
                        .map_err(|e| ProviderError::new(ErrorKind::Server, e));
                }
                if let Some(url) = v.get("url").and_then(|u| u.as_str()) {
                    return download_public_https_url(url);
                }
            }
        }
        Ok(bytes)
    }

    fn generate_image(&self, req: &ImageRequest) -> Result<Vec<GeneratedImage>, ProviderError> {
        if !req.input_references.is_empty() {
            return Err(ProviderError::new(
                ErrorKind::Unsupported,
                "referências de imagem exigem o provedor openrouter",
            ));
        }
        let model = if req.model.is_empty() {
            self.default_model.clone()
        } else {
            req.model.clone()
        };
        let mut body = json!({
            "model": model,
            "prompt": req.prompt,
            "n": req.n.max(1),
            "response_format": "b64_json",
        });
        if let Some(size) = &req.size {
            body["size"] = json!(size);
        }
        if let Some(q) = &req.quality {
            body["quality"] = json!(q);
        }
        self.with_routing(&mut body);
        let resp = self
            .authorize(self.agent().post(&self.url("/images/generations")))
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(map_ureq_error)?;
        let v: Value = read_limited_json(resp.into_reader(), MAX_RESPONSE_BYTES)?;
        Ok(parse_generated_images(&v, req))
    }
}

/// Teto do áudio baixado da URL devolvida pelo provedor de TTS.
const TTS_MAX_AUDIO_BYTES: u64 = 64 * 1024 * 1024;
const TTS_MAX_REDIRECT_HOPS: usize = 5;

/// Validação anti-SSRF local (issue #13) da URL de mídia do TTS: exige
/// `https` para host público — mesma lista de IPs recusados de
/// `kai-tools::net`, duplicada aqui porque `kai-providers` não depende
/// de `kai-tools`. Domínios são resolvidos e **qualquer** IP não público
/// (loopback, privado, link-local, unique-local, não-especificado,
/// multicast, broadcast) recusa a URL, antes de qualquer GET.
fn validate_public_https_url(raw: &str) -> Result<(), ProviderError> {
    let url = Url::parse(raw).map_err(|e| {
        ProviderError::new(ErrorKind::Server, format!("URL de áudio TTS inválida: {e}"))
    })?;
    if url.scheme() != "https" {
        return Err(ProviderError::new(
            ErrorKind::Server,
            format!("URL de áudio TTS deve ser https: {raw}"),
        ));
    }
    let port = url.port_or_known_default().unwrap_or(443);
    match url.host() {
        Some(Host::Ipv4(ip)) => ensure_public_ip(IpAddr::V4(ip), raw),
        Some(Host::Ipv6(ip)) => ensure_public_ip(IpAddr::V6(ip), raw),
        Some(Host::Domain(domain)) => {
            let name = domain.trim_end_matches('.').to_lowercase();
            if name.is_empty()
                || name == "localhost"
                || name.ends_with(".localhost")
                || name.ends_with(".local")
                || name.ends_with(".internal")
            {
                return Err(ProviderError::new(
                    ErrorKind::Server,
                    format!("URL de áudio TTS para host local '{name}': {raw}"),
                ));
            }
            let resolved: Vec<IpAddr> = (domain, port)
                .to_socket_addrs()
                .map_err(|e| {
                    ProviderError::new(
                        ErrorKind::Server,
                        format!("não foi possível resolver host de áudio TTS '{name}': {e}"),
                    )
                })?
                .map(|sa| sa.ip())
                .collect();
            if resolved.is_empty() {
                return Err(ProviderError::new(
                    ErrorKind::Server,
                    format!("não foi possível resolver host de áudio TTS '{name}'"),
                ));
            }
            if let Some(ip) = resolved.iter().find(|ip| is_disallowed_ip(**ip)) {
                return Err(ProviderError::new(
                    ErrorKind::Server,
                    format!("URL de áudio TTS resolve para IP não público {ip}: {raw}"),
                ));
            }
            Ok(())
        }
        None => Err(ProviderError::new(
            ErrorKind::Server,
            format!("URL de áudio TTS sem host: {raw}"),
        )),
    }
}

fn ensure_public_ip(ip: IpAddr, raw: &str) -> Result<(), ProviderError> {
    if is_disallowed_ip(ip) {
        return Err(ProviderError::new(
            ErrorKind::Server,
            format!("URL de áudio TTS para IP não público {ip}: {raw}"),
        ));
    }
    Ok(())
}

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => is_disallowed_ipv6(v6),
    }
}

fn is_disallowed_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || o[0] == 0
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        || o[0] >= 240
}

fn is_disallowed_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_disallowed_ipv4(v4);
    }
    let seg = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xffc0) == 0xfe80
        || (seg[0] & 0xfe00) == 0xfc00
        || (seg[0] & 0xffc0) == 0xfec0
        || (seg[..6] == [0, 0, 0, 0, 0, 0]
            && is_disallowed_ipv4(Ipv4Addr::new(
                (seg[6] >> 8) as u8,
                (seg[6] & 0xff) as u8,
                (seg[7] >> 8) as u8,
                (seg[7] & 0xff) as u8,
            )))
}

/// Baixa a URL de áudio do TTS com redirects manuais (`redirects(0)`),
/// revalidando `https` público em cada salto — um redirect para
/// `http://169.254.169.254/` ou loopback é recusado antes do GET.
fn download_public_https_url(raw: &str) -> Result<Vec<u8>, ProviderError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(300))
        .redirects(0)
        .build();
    let mut current = Url::parse(raw).map_err(|e| {
        ProviderError::new(ErrorKind::Server, format!("URL de áudio TTS inválida: {e}"))
    })?;
    for hop in 0..=TTS_MAX_REDIRECT_HOPS {
        validate_public_https_url(current.as_str())?;
        let resp = agent.get(current.as_str()).call().map_err(map_ureq_error)?;
        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = resp.header("location").map(str::to_owned).ok_or_else(|| {
                ProviderError::new(
                    ErrorKind::Server,
                    format!("redirect HTTP {status} sem Location em {current}"),
                )
            })?;
            if hop == TTS_MAX_REDIRECT_HOPS {
                return Err(ProviderError::new(
                    ErrorKind::Server,
                    format!(
                        "áudio TTS: mais de {TTS_MAX_REDIRECT_HOPS} redirects (para '{location}')"
                    ),
                ));
            }
            current = current.join(&location).map_err(|e| {
                ProviderError::new(
                    ErrorKind::Server,
                    format!("Location de redirect TTS inválida '{location}': {e}"),
                )
            })?;
            continue;
        }
        if (300..400).contains(&status) {
            return Err(ProviderError::new(
                ErrorKind::Server,
                format!("áudio TTS: status HTTP {status} sem redirect utilizável em {current}"),
            ));
        }
        let mut bytes = Vec::new();
        resp.into_reader()
            .take(TTS_MAX_AUDIO_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|e| ProviderError::new(ErrorKind::Transport, e.to_string()))?;
        if bytes.len() as u64 > TTS_MAX_AUDIO_BYTES {
            return Err(ProviderError::new(
                ErrorKind::Server,
                format!("áudio TTS excede o limite de {TTS_MAX_AUDIO_BYTES} bytes"),
            ));
        }
        return Ok(bytes);
    }
    Err(ProviderError::new(
        ErrorKind::Server,
        format!("áudio TTS: mais de {TTS_MAX_REDIRECT_HOPS} redirects"),
    ))
}

pub fn urlencoding_pub(q: &str) -> String {
    urlencoding(q)
}

fn urlencoding(q: &str) -> String {
    let mut out = String::new();
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn parse_embeddings(v: &Value) -> Result<Vec<Vec<f32>>, ProviderError> {
    let Some(data) = v.get("data").and_then(|d| d.as_array()) else {
        return Err(ProviderError::new(
            ErrorKind::Server,
            format!("resposta de embeddings sem data: {v}"),
        ));
    };
    let mut indexed: Vec<(usize, Vec<f32>)> = Vec::new();
    for item in data {
        let idx = item.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
        let vec: Vec<f32> = item
            .get("embedding")
            .and_then(|e| e.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|n| n.as_f64().map(|f| f as f32))
                    .collect()
            })
            .unwrap_or_default();
        indexed.push((idx, vec));
    }
    indexed.sort_by_key(|(i, _)| *i);
    Ok(indexed.into_iter().map(|(_, vec)| vec).collect())
}

pub fn parse_generated_images(v: &Value, req: &ImageRequest) -> Vec<GeneratedImage> {
    let default_mt = match req.output_format.as_deref() {
        Some("jpeg") | Some("jpg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => "image/png",
    };
    let mut out = Vec::new();
    if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
        for img in arr {
            out.push(GeneratedImage {
                media_type: img
                    .get("media_type")
                    .and_then(|m| m.as_str())
                    .unwrap_or(default_mt)
                    .to_string(),
                url: img
                    .get("url")
                    .and_then(|u| u.as_str())
                    .map(|s| s.to_string()),
                b64_json: img
                    .get("b64_json")
                    .and_then(|b| b.as_str())
                    .map(|s| s.to_string()),
            });
        }
    }
    out
}

pub fn parse_transcription(v: &Value) -> Transcription {
    Transcription {
        text: v
            .get("text")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string(),
        language: v
            .get("language")
            .and_then(|l| l.as_str())
            .map(|s| s.to_string()),
        duration: v.get("duration").and_then(|d| d.as_f64()),
        segments: v
            .get("segments")
            .and_then(|s| s.as_array())
            .cloned()
            .unwrap_or_default(),
    }
}

fn ingest(v: &Value, acc: &mut Acc, on_event: &mut dyn FnMut(StreamEvent)) {
    if let Some(u) = v.get("usage") {
        if let Some(n) = u.get("prompt_tokens").and_then(|n| n.as_u64()) {
            acc.usage_in = Some(n);
        }
        if let Some(n) = u.get("completion_tokens").and_then(|n| n.as_u64()) {
            acc.usage_out = Some(n);
        }
    }
    let Some(choices) = v.get("choices").and_then(|c| c.as_array()) else {
        return;
    };
    for ch in choices {
        let Some(delta) = ch.get("delta") else {
            continue;
        };
        if let Some(s) = delta.get("content").and_then(|c| c.as_str()) {
            if !s.is_empty() {
                acc.text.push_str(s);
                on_event(StreamEvent::TextDelta(s.to_string()));
            }
        }
        if let Some(s) = delta.get("reasoning_content").and_then(|c| c.as_str()) {
            if !s.is_empty() {
                acc.thinking.push_str(s);
                on_event(StreamEvent::ThinkingDelta(s.to_string()));
            }
        }
        if let Some(calls) = delta.get("tool_calls").and_then(|c| c.as_array()) {
            for tc in calls {
                let idx = tc.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                let entry = acc.calls.entry(idx).or_default();
                if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                    entry.id = id.to_string();
                }
                if let Some(f) = tc.get("function") {
                    if let Some(n) = f.get("name").and_then(|n| n.as_str()) {
                        if !n.is_empty() {
                            entry.name = n.to_string();
                        }
                    }
                    if let Some(a) = f.get("arguments").and_then(|a| a.as_str()) {
                        entry.args.push_str(a);
                    }
                }
            }
        }
        if let Some(r) = ch.get("finish_reason").and_then(|r| r.as_str()) {
            acc.finish = Some(r.to_string());
        }
        // Image outputs can arrive via `delta.images` or inside content parts.
        let mut seen: Vec<String> = acc.images.iter().map(image_key).collect();
        let mut push_img = |b: Block, acc: &mut Acc| {
            let k = image_key(&b);
            if !seen.contains(&k) {
                seen.push(k);
                acc.images.push(b);
            }
        };
        if let Some(imgs) = delta.get("images").and_then(|i| i.as_array()) {
            for img in imgs {
                if let Some(b) = parse_image_block(img) {
                    push_img(b, acc);
                }
            }
        }
        if let Some(parts) = delta.get("content").and_then(|c| c.as_array()) {
            for part in parts {
                if let Some(b) = parse_image_block(part) {
                    push_img(b, acc);
                }
            }
        }
    }
}

fn image_key(b: &Block) -> String {
    match b {
        Block::Image { url: Some(u), .. } => format!("url:{u}"),
        Block::Image {
            data_b64: Some(d), ..
        } => format!("b64:{}:{}", d.len(), &d[..d.len().min(48)]),
        _ => String::new(),
    }
}

/// Parse one image-part JSON (`{"type":"image_url","image_url":{"url":...}}`,
/// `{"image_url": {...}}` inside `images[]`, or a `data:` URL string).
pub fn parse_image_block(v: &Value) -> Option<Block> {
    let url = v
        .get("url")
        .and_then(|u| u.as_str())
        .or_else(|| v.pointer("/image_url/url").and_then(|u| u.as_str()))
        .or_else(|| v.get("image_url").and_then(|u| u.as_str()));
    let media_type = v
        .get("media_type")
        .and_then(|m| m.as_str())
        .map(|s| s.to_string());
    let b64 = v.get("b64_json").and_then(|b| b.as_str());
    if let Some(b64) = b64 {
        return Some(Block::Image {
            url: None,
            media_type: media_type.or_else(|| Some("image/png".into())),
            data_b64: Some(b64.to_string()),
            detail: None,
        });
    }
    let url = url?;
    if let Some(rest) = url.strip_prefix("data:") {
        if let Some((mt, data)) = rest.split_once(';') {
            if let Some(data) = data.strip_prefix("base64,") {
                return Some(Block::Image {
                    url: None,
                    media_type: media_type.or_else(|| Some(mt.to_string())),
                    data_b64: Some(data.to_string()),
                    detail: None,
                });
            }
        }
    }
    Some(Block::Image {
        url: Some(url.to_string()),
        media_type,
        data_b64: None,
        detail: None,
    })
}

fn parse_full(v: &Value, req: &ChatRequest) -> Result<Completion, ProviderError> {
    let msg = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .ok_or_else(|| ProviderError::new(ErrorKind::Server, "resposta sem choices[0].message"))?;
    let mut blocks = Vec::new();
    if let Some(s) = msg.get("reasoning_content").and_then(|s| s.as_str()) {
        if !s.is_empty() {
            blocks.push(Block::thinking(s));
        }
    }
    if let Some(s) = msg.get("content").and_then(|s| s.as_str()) {
        if !s.is_empty() {
            blocks.push(Block::text(s));
        }
    }
    if let Some(parts) = msg.get("content").and_then(|c| c.as_array()) {
        for part in parts {
            match part.get("type").and_then(|t| t.as_str()) {
                Some("text") | Some("output_text") => {
                    if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                        if !t.is_empty() {
                            blocks.push(Block::text(t));
                        }
                    }
                }
                _ => {
                    if let Some(b) = parse_image_block(part) {
                        blocks.push(b);
                    }
                }
            }
        }
    }
    if let Some(imgs) = msg.get("images").and_then(|i| i.as_array()) {
        for img in imgs {
            if let Some(b) = parse_image_block(img) {
                blocks.push(b);
            }
        }
    }
    let mut calls = 0;
    if let Some(tcs) = msg.get("tool_calls").and_then(|t| t.as_array()) {
        for tc in tcs {
            let id = tc.get("id").and_then(|i| i.as_str()).unwrap_or("");
            let name = tc
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("");
            let args = tc
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(|a| a.as_str())
                .unwrap_or("{}");
            let args: Value = serde_json::from_str(args).unwrap_or_else(|_| json!({"_raw": args}));
            blocks.push(Block::tool_call(name, id, args));
            calls += 1;
        }
    }
    let usage = usage_or_estimate(
        req,
        &blocks,
        v.pointer("/usage/prompt_tokens").and_then(Value::as_u64),
        v.pointer("/usage/completion_tokens")
            .and_then(Value::as_u64),
    );
    Ok(Completion {
        blocks,
        usage,
        stop: if calls > 0 {
            StopReason::ToolCalls
        } else if v
            .pointer("/choices/0/finish_reason")
            .and_then(|f| f.as_str())
            == Some("length")
        {
            StopReason::Length
        } else {
            StopReason::Stop
        },
    })
}

fn image_part(b: &Block) -> Value {
    match b {
        Block::Image {
            url: Some(u),
            detail,
            ..
        } => {
            let mut inner = json!({"url": u});
            if let Some(d) = detail {
                inner["detail"] = json!(d);
            }
            json!({"type": "image_url", "image_url": inner})
        }
        Block::Image {
            media_type,
            data_b64: Some(d),
            ..
        } => json!({
            "type": "image_url",
            "image_url": {"url": format!("data:{};base64,{d}", media_type.clone().unwrap_or_else(|| "image/png".into()))}
        }),
        Block::Image { .. } => json!({"type": "text", "text": "[imagem]"}),
        _ => json!({"type": "text", "text": "[media]"}),
    }
}

fn audio_format_of(media_type: &str) -> String {
    match media_type {
        "audio/mpeg" | "audio/mp3" => "mp3".into(),
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav".into(),
        "audio/ogg" => "ogg".into(),
        "audio/flac" | "audio/x-flac" => "flac".into(),
        "audio/webm" => "webm".into(),
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "mp4".into(),
        other => other.to_string(),
    }
}

/// User content: plain string for text-only turns (widest compatibility),
/// typed parts as soon as any block is multimodal.
fn user_content(m: &Message) -> Value {
    let has_media = m.blocks.iter().any(|b| b.is_image() || b.is_audio());
    if !has_media {
        return json!(m.text());
    }
    let mut parts: Vec<Value> = Vec::new();
    for b in &m.blocks {
        match b {
            Block::Text { text } => parts.push(json!({"type": "text", "text": text})),
            Block::Image { .. } => parts.push(image_part(&b.clone())),
            Block::Audio { data_b64, format } => parts.push(json!({
                "type": "input_audio",
                "input_audio": {"data": data_b64, "format": audio_format_of(format.as_str())}
            })),
            _ => {}
        }
    }
    if parts.is_empty() {
        return json!(m.text());
    }
    Value::Array(parts)
}

fn to_openai_messages(req: &ChatRequest) -> Vec<Value> {
    let mut out = Vec::new();
    let mut system = req.system.clone();
    for m in &req.messages {
        match m.role {
            Role::System => {
                if !system.is_empty() {
                    system.push('\n');
                }
                system.push_str(&m.text());
            }
            Role::User => out.push(json!({"role": "user", "content": user_content(m)})),
            Role::Assistant => {
                let text = m
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        Block::Text { text } => Some(text.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("");
                let calls: Vec<Value> = m
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        Block::ToolCall { id, name, args } => Some(json!({
                            "id": id, "type": "function",
                            "function": {"name": name, "arguments": args.to_string()}
                        })),
                        _ => None,
                    })
                    .collect();
                let mut msg = json!({"role": "assistant"});
                let images: Vec<Value> = m
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        Block::Image { .. } => Some(image_part(b)),
                        _ => None,
                    })
                    .collect();
                if !images.is_empty() {
                    let mut parts: Vec<Value> = Vec::new();
                    if !text.is_empty() {
                        parts.push(json!({"type": "text", "text": text}));
                    }
                    parts.extend(images);
                    msg["content"] = Value::Array(parts);
                } else {
                    msg["content"] = if text.is_empty() {
                        Value::Null
                    } else {
                        json!(text)
                    };
                }
                if !calls.is_empty() {
                    msg["tool_calls"] = Value::Array(calls);
                }
                out.push(msg);
            }
            Role::Tool => {
                for b in &m.blocks {
                    if let Block::ToolResult {
                        tool_call_id,
                        content,
                        ..
                    } = b
                    {
                        out.push(json!({"role": "tool", "tool_call_id": tool_call_id, "content": content}));
                    }
                }
            }
        }
    }
    if !system.is_empty() {
        out.insert(0, json!({"role": "system", "content": system}));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::serve_once;
    use crate::Message;
    use kai_protocol::ToolSpec;

    fn req() -> ChatRequest {
        ChatRequest {
            model: "test-model".into(),
            system: "be brief".into(),
            messages: vec![Message::user("hello")],
            tools: vec![ToolSpec {
                name: "shell.exec".into(),
                description: "run".into(),
                schema: json!({"type":"object"}),
            }],
            max_tokens: 100,
            temperature: 0.0,
            ..ChatRequest::default()
        }
    }

    fn sse(chunks: Vec<Value>) -> String {
        let mut s = chunks
            .iter()
            .map(|v| format!("data: {v}\n\n"))
            .collect::<String>();
        s.push_str("data: [DONE]\n\n");
        s
    }

    #[test]
    fn sends_reasoning_effort_in_the_chat_body() {
        let sse = sse(vec![json!({"choices":[{"delta":{"content":"ok"}}]})]);
        let (url, handle) = serve_once(200, "text/event-stream", &sse);
        let p = OpenAiCompat::new("t", url, "k", "fallback");
        let mut request = req();
        request.reasoning_effort = Some("high".into());
        let _ = p.chat(&request, &mut |_| {}).unwrap();
        let sent = handle.join().unwrap();
        assert!(
            sent.contains("\"reasoning\":{\"effort\":\"high\"}"),
            "{sent}"
        );
    }

    #[test]
    fn preserva_zero_reportado_e_estima_apenas_o_campo_ausente() {
        let response = json!({
            "choices": [{"message": {"role": "assistant", "content": "abcde"}}],
            "usage": {"prompt_tokens": 0}
        });
        let full = parse_full(&response, &req()).unwrap();
        assert_eq!(full.usage.input, 0);
        assert_eq!(full.usage.output, 2);

        let mut acc = Acc::default();
        ingest(
            &json!({"choices":[{"delta":{"content":"abcde"}}]}),
            &mut acc,
            &mut |_| {},
        );
        ingest(&json!({"usage":{"prompt_tokens":0}}), &mut acc, &mut |_| {});
        assert_eq!(acc.finish(&req()).usage, full.usage);
    }

    #[test]
    fn streams_text_and_usage() {
        let sse = sse(vec![
            json!({"choices":[{"delta":{"content":"Olá "}}]}),
            json!({"choices":[{"delta":{"content":"mundo"},"finish_reason":"stop"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3}}),
        ]);
        let (url, handle) = serve_once(200, "text/event-stream", &sse);
        let p = OpenAiCompat::new("t", url, "k", "fallback");
        let mut deltas = String::new();
        let out = p
            .chat(&req(), &mut |e| {
                if let StreamEvent::TextDelta(t) = e {
                    deltas.push_str(&t);
                }
            })
            .unwrap();
        assert_eq!(deltas, "Olá mundo");
        assert_eq!(out.text(), "Olá mundo");
        assert_eq!(out.usage.input, 7);
        assert_eq!(out.usage.output, 3);
        let request = handle.join().unwrap();
        assert!(request.contains("test-model"));
        assert!(request.contains("shell.exec"));
    }

    #[test]
    fn parses_tool_calls_incrementally() {
        let sse = sse(vec![
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"shell.exec","arguments":"{\"comm"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"and\":\"pwd\"}"}}]},"finish_reason":"tool_calls"}]}),
        ]);
        let (url, _h) = serve_once(200, "text/event-stream", &sse);
        let p = OpenAiCompat::new("t", url, "", "m");
        let out = p.chat(&req(), &mut |_| {}).unwrap();
        let calls = out.tool_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, "shell.exec");
        assert_eq!(calls[0].2["command"], "pwd");
        assert_eq!(out.stop, StopReason::ToolCalls);
    }

    #[test]
    fn non_stream_json_is_accepted() {
        let body = r#"{"choices":[{"message":{"content":"pronto"},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":1}}"#;
        let (url, _h) = serve_once(200, "application/json", body);
        let p = OpenAiCompat::new("t", url, "", "m");
        let out = p.chat(&req(), &mut |_| {}).unwrap();
        assert_eq!(out.text(), "pronto");
    }

    #[test]
    fn static_models_drive_capabilities_and_catalogue() {
        let mut p = OpenAiCompat::new("go", "http://127.0.0.1:9/v1", "", "m");
        p.static_models = vec![
            crate::ModelInfo {
                id: "deepseek-v4-pro".into(),
                input_modalities: vec!["text".into()],
                output_modalities: vec!["text".into()],
                context_length: 128000,
                ..Default::default()
            },
            crate::ModelInfo {
                id: "mimo-v2-omni".into(),
                input_modalities: vec!["text".into(), "image".into(), "audio".into()],
                output_modalities: vec!["text".into()],
                context_length: 64000,
                ..Default::default()
            },
        ];
        let caps = p.capabilities("mimo-v2-omni").unwrap();
        assert!(caps.supports_input("image"));
        assert!(caps.supports_input("audio"));
        assert!(!p.capabilities("nope").is_some());
        let vis = p.list_models(Some("image"), None).unwrap();
        assert_eq!(vis.len(), 1);
        assert_eq!(vis[0].id, "mimo-v2-omni");
        let text = p.list_models(Some("text"), Some("deepseek")).unwrap();
        assert_eq!(text.len(), 1);
    }

    #[test]
    fn auth_style_header_is_used_when_configured() {
        let (url, handle) = serve_once(
            200,
            "application/json",
            r#"{"choices":[{"message":{"content":"ok"}}]}"#,
        );
        let mut p = OpenAiCompat::new("x", url, "sekret", "m");
        p.auth = crate::AuthStyle::Header("x-api-key".into());
        p.chat(&req(), &mut |_| {}).unwrap();
        let sent = handle.join().unwrap().to_lowercase();
        assert!(sent.contains("x-api-key: sekret"), "{sent}");
        assert!(!sent.contains("authorization:"), "{sent}");
    }

    /// Regressão (issue #13): a URL de mídia do TTS exige https público;
    /// http, loopback, privados e link-local são recusados sem rede.
    #[test]
    fn tts_url_recusa_http_e_ip_privado() {
        for url in [
            "http://example.com/audio.mp3",
            "https://127.0.0.1/audio.mp3",
            "http://127.0.0.1/audio.mp3",
            "https://10.0.0.1/audio.mp3",
            "https://192.168.1.1/audio.mp3",
            "https://169.254.169.254/audio.mp3",
            "https://[::1]/audio.mp3",
            "https://[::ffff:127.0.0.1]/audio.mp3",
            "https://localhost/audio.mp3",
            "https://servico.local/audio.mp3",
            "https://banco.internal/audio.mp3",
            "file:///etc/passwd",
        ] {
            assert!(
                validate_public_https_url(url).is_err(),
                "deveria recusar {url}"
            );
        }
        // IP literal público passa sem DNS.
        assert!(validate_public_https_url("https://8.8.8.8/audio.mp3").is_ok());
        // Domínio público: aceito se o DNS estiver disponível; sem DNS o
        // erro é de resolução (skip condicional, como em kai-tools::net).
        match validate_public_https_url("https://example.com/audio.mp3") {
            Ok(()) => {}
            Err(e) if e.message.contains("resolver") => {
                eprintln!("skip condicional (DNS indisponível): {}", e.message);
            }
            Err(e) => panic!("example.com deveria ser aceito: {}", e.message),
        }
    }

    #[test]
    fn linha_sse_gigante_falha_como_transporte() {
        // Linha única de 2 MiB (acima do teto de 1 MiB): falha como
        // transporte, sem acumular a linha inteira (issue #15).
        let mut body = String::from("data: {\"choices\":[{\"delta\":{\"content\":\"");
        body.push_str(&"a".repeat(2 * 1024 * 1024));
        body.push_str("\"}}]}\n\n");
        let (url, _h) = serve_once(200, "text/event-stream", &body);
        let p = OpenAiCompat::new("t", url, "", "m");
        let err = p.chat(&req(), &mut |_| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Transport);
        assert!(
            err.message.contains(&crate::MAX_SSE_LINE_BYTES.to_string()),
            "{}",
            err.message
        );
    }

    #[test]
    fn maps_429_to_rate_limit() {
        let (url, _h) = serve_once(429, "application/json", r#"{"error":"slow down"}"#);
        let p = OpenAiCompat::new("t", url, "", "m");
        let err = p.chat(&req(), &mut |_| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::RateLimit);
        assert!(err.retryable());
    }

    #[test]
    fn history_maps_tool_results() {
        let mut r = req();
        r.messages.push(Message::assistant(vec![Block::tool_call(
            "shell.exec",
            "c1",
            json!({"command":"pwd"}),
        )]));
        r.messages.push(Message::tool(vec![Block::tool_result(
            "shell.exec",
            "c1",
            "/tmp",
            false,
        )]));
        let msgs = to_openai_messages(&r);
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[2]["tool_calls"][0]["id"], "c1");
        assert_eq!(msgs[3]["role"], "tool");
        assert_eq!(msgs[3]["tool_call_id"], "c1");
    }
}

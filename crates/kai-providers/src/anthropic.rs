//! Anthropic Messages adapter (streaming).

use crate::{
    map_ureq_error, read_limited, read_limited_json, usage_or_estimate, AuthStyle, Block,
    ChatRequest, Completion, ErrorKind, ModelInfo, Provider, ProviderError, Role, SseLines,
    StopReason, StreamEvent, MAX_RESPONSE_BYTES,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::BufReader;
use std::time::Duration;

pub struct Anthropic {
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub default_model: String,
    /// `x-api-key` (Anthropic) or `Bearer` (Ollama Cloud, Kimi, Claude Agent).
    pub auth: AuthStyle,
    pub extra_headers: Vec<(String, String)>,
    pub static_models: Vec<ModelInfo>,
    /// Optional model catalogue URL; static models take precedence.
    pub models_url: Option<String>,
}

impl Anthropic {
    pub fn new(
        name: impl Into<String>,
        api_key: impl Into<String>,
        default_model: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            base_url: "https://api.anthropic.com".into(),
            api_key: api_key.into(),
            default_model: default_model.into(),
            auth: AuthStyle::Header("x-api-key".into()),
            extra_headers: Vec::new(),
            static_models: Vec::new(),
            models_url: None,
        }
    }

    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        self.base_url = base.into();
        self
    }

    fn endpoint(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/messages") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        }
    }
}

enum PartialBlock {
    Text(String),
    Thinking(String),
    Tool {
        id: String,
        name: String,
        args: String,
    },
}

#[derive(Default)]
struct Acc {
    blocks: BTreeMap<usize, PartialBlock>,
    usage_in: Option<u64>,
    usage_out: Option<u64>,
    stop: Option<String>,
}

// A Anthropic informa os tokens de cache à parte. O detalhamento por TTL
// já faz parte de cache_creation_input_tokens e não deve entrar de novo.
fn input_tokens(usage: &Value) -> Option<u64> {
    [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .into_iter()
    .filter_map(|field| usage.get(field)?.as_u64())
    .reduce(u64::saturating_add)
}

impl Acc {
    fn finish(self, req: &ChatRequest) -> Completion {
        let mut blocks = Vec::new();
        let mut has_tool = false;
        for (_, b) in self.blocks {
            match b {
                PartialBlock::Text(t) => {
                    if !t.is_empty() {
                        blocks.push(Block::text(t));
                    }
                }
                PartialBlock::Thinking(t) => {
                    if !t.is_empty() {
                        blocks.push(Block::thinking(t));
                    }
                }
                PartialBlock::Tool { id, name, args } => {
                    has_tool = true;
                    let args: Value = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
                    blocks.push(Block::tool_call(name, id, args));
                }
            }
        }
        let stop = if has_tool {
            StopReason::ToolCalls
        } else if self.stop.as_deref() == Some("max_tokens") {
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

impl Provider for Anthropic {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> &'static str {
        "anthropic"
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
        let q = query.unwrap_or("");
        let m = modality.map(|x| x.to_lowercase());
        let keep = |info: &ModelInfo| {
            let mod_ok = m
                .as_deref()
                .map(|modality| {
                    modality == "all" || info.output_modalities.iter().any(|x| x == modality)
                })
                .unwrap_or(true);
            mod_ok && (q.is_empty() || info.id.contains(q))
        };
        if !self.static_models.is_empty() {
            return Ok(self
                .static_models
                .iter()
                .filter(|i| keep(i))
                .cloned()
                .collect());
        }
        let Some(url) = &self.models_url else {
            return Ok(vec![]);
        };
        let resp = Self::request(url, &self.auth, &self.api_key, &self.extra_headers)
            .call()
            .map_err(map_ureq_error)?;
        let v: Value = read_limited_json(resp.into_reader(), MAX_RESPONSE_BYTES)?;
        Ok(parse_anthropic_models(&v)
            .into_iter()
            .filter(|i| keep(i))
            .collect())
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
            "max_tokens": if req.max_tokens > 0 { req.max_tokens } else { 4096 },
            "messages": to_anthropic_messages(req),
            "stream": true,
        });
        if !req.system.is_empty() {
            body["system"] = json!(req.system);
        }
        if !req.tools.is_empty() {
            body["tools"] = Value::Array(
                req.tools
                    .iter()
                    .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.schema}))
                    .collect(),
            );
        }
        if req.temperature > 0.0 {
            body["temperature"] = json!(req.temperature);
        }

        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(180))
            .build();
        let mut call = agent
            .post(&self.endpoint())
            .set("content-type", "application/json")
            .set("anthropic-version", "2023-06-01");
        match &self.auth {
            AuthStyle::None => {}
            AuthStyle::Bearer if !self.api_key.is_empty() => {
                call = call.set("authorization", &format!("Bearer {}", self.api_key));
            }
            AuthStyle::Header(header) if !self.api_key.is_empty() => {
                call = call.set(header, &self.api_key);
            }
            _ => {}
        }
        for (k, v) in &self.extra_headers {
            call = call.set(k, v);
        }
        let resp = call.send_json(body).map_err(map_ureq_error)?;

        let ctype = resp.header("content-type").unwrap_or("").to_string();
        if !ctype.contains("text/event-stream") {
            let bytes = read_limited(resp.into_reader(), MAX_RESPONSE_BYTES)?;
            let text = String::from_utf8(bytes)
                .map_err(|e| ProviderError::new(ErrorKind::Transport, e.to_string()))?;
            return parse_full(&text, req);
        }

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
            let v: Value = match serde_json::from_str(data) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match ty {
                "error" => {
                    return Err(ProviderError::new(
                        ErrorKind::Server,
                        v.get("error").map(|e| e.to_string()).unwrap_or_default(),
                    ));
                }
                "message_start" => {
                    acc.usage_in = v.pointer("/message/usage").and_then(input_tokens);
                }
                "content_block_start" => {
                    let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                    let cb = v.get("content_block").cloned().unwrap_or(Value::Null);
                    match cb.get("type").and_then(|t| t.as_str()) {
                        Some("tool_use") => {
                            acc.blocks.insert(
                                idx,
                                PartialBlock::Tool {
                                    id: cb.get("id").and_then(|i| i.as_str()).unwrap_or("").into(),
                                    name: cb
                                        .get("name")
                                        .and_then(|n| n.as_str())
                                        .unwrap_or("")
                                        .into(),
                                    args: String::new(),
                                },
                            );
                        }
                        Some("thinking") => {
                            acc.blocks
                                .insert(idx, PartialBlock::Thinking(String::new()));
                        }
                        _ => {
                            acc.blocks.insert(idx, PartialBlock::Text(String::new()));
                        }
                    }
                }
                "content_block_delta" => {
                    let idx = v.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                    let d = v.get("delta").cloned().unwrap_or(Value::Null);
                    match d.get("type").and_then(|t| t.as_str()) {
                        Some("text_delta") => {
                            let s = d.get("text").and_then(|t| t.as_str()).unwrap_or("");
                            if let Some(PartialBlock::Text(buf)) = acc.blocks.get_mut(&idx) {
                                buf.push_str(s);
                            } else {
                                acc.blocks.insert(idx, PartialBlock::Text(s.to_string()));
                            }
                            if !s.is_empty() {
                                on_event(StreamEvent::TextDelta(s.to_string()));
                            }
                        }
                        Some("thinking_delta") => {
                            let s = d.get("thinking").and_then(|t| t.as_str()).unwrap_or("");
                            if let Some(PartialBlock::Thinking(buf)) = acc.blocks.get_mut(&idx) {
                                buf.push_str(s);
                            } else {
                                acc.blocks
                                    .insert(idx, PartialBlock::Thinking(s.to_string()));
                            }
                            if !s.is_empty() {
                                on_event(StreamEvent::ThinkingDelta(s.to_string()));
                            }
                        }
                        Some("input_json_delta") => {
                            let s = d.get("partial_json").and_then(|t| t.as_str()).unwrap_or("");
                            if let Some(PartialBlock::Tool { args, .. }) = acc.blocks.get_mut(&idx)
                            {
                                args.push_str(s);
                            }
                        }
                        _ => {}
                    }
                }
                "message_delta" => {
                    if let Some(n) = v.pointer("/usage/output_tokens").and_then(|n| n.as_u64()) {
                        acc.usage_out = Some(n);
                    }
                    if let Some(r) = v.pointer("/delta/stop_reason").and_then(|r| r.as_str()) {
                        acc.stop = Some(r.to_string());
                    }
                }
                _ => {}
            }
        }
        Ok(acc.finish(req))
    }
}

impl Anthropic {
    fn request(
        models_url: &str,
        auth: &AuthStyle,
        key: &str,
        headers: &[(String, String)],
    ) -> ureq::Request {
        let mut call = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(60))
            .build()
            .get(models_url)
            .set("anthropic-version", "2023-06-01");
        match auth {
            AuthStyle::None => {}
            AuthStyle::Bearer if !key.is_empty() => {
                call = call.set("authorization", &format!("Bearer {key}"));
            }
            AuthStyle::Header(h) if !key.is_empty() => call = call.set(h, key),
            _ => {}
        }
        for (k, v) in headers {
            call = call.set(k, v);
        }
        call
    }
}

fn parse_anthropic_models(v: &Value) -> Vec<ModelInfo> {
    let Some(arr) = v
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| v.as_array())
    else {
        return vec![];
    };
    arr.iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(|i| i.as_str())?;
            Some(ModelInfo {
                id: id.to_string(),
                name: m
                    .get("display_name")
                    .and_then(|n| n.as_str())
                    .unwrap_or(id)
                    .to_string(),
                context_length: m
                    .get("context_length")
                    .or_else(|| m.get("max_input_tokens"))
                    .and_then(|c| c.as_u64())
                    .unwrap_or(0),
                input_modalities: vec!["text".into()],
                output_modalities: vec!["text".into()],
                supported_parameters: vec![],
                price_prompt: 0.0,
                price_completion: 0.0,
            })
        })
        .collect()
}

fn parse_full(text: &str, req: &ChatRequest) -> Result<Completion, ProviderError> {
    let v: Value = serde_json::from_str(text)
        .map_err(|e| ProviderError::new(ErrorKind::Server, format!("resposta não-JSON: {e}")))?;
    if let Some(err) = v.get("error") {
        return Err(ProviderError::new(ErrorKind::Server, err.to_string()));
    }
    let mut blocks = Vec::new();
    let mut has_tool = false;
    for b in v
        .get("content")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default()
    {
        match b.get("type").and_then(|t| t.as_str()) {
            Some("text") => blocks.push(Block::text(
                b.get("text").and_then(|t| t.as_str()).unwrap_or(""),
            )),
            Some("tool_use") => {
                has_tool = true;
                blocks.push(Block::tool_call(
                    b.get("name").and_then(|n| n.as_str()).unwrap_or(""),
                    b.get("id").and_then(|i| i.as_str()).unwrap_or(""),
                    b.get("input").cloned().unwrap_or(json!({})),
                ));
            }
            _ => {}
        }
    }
    let usage = usage_or_estimate(
        req,
        &blocks,
        v.get("usage").and_then(input_tokens),
        v.pointer("/usage/output_tokens").and_then(Value::as_u64),
    );
    Ok(Completion {
        blocks,
        usage,
        stop: if has_tool {
            StopReason::ToolCalls
        } else {
            StopReason::Stop
        },
    })
}

fn to_anthropic_messages(req: &ChatRequest) -> Vec<Value> {
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for m in &req.messages {
        let (role, blocks): (String, Vec<Value>) = match m.role {
            Role::Assistant => {
                let blocks = m
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        Block::Text { text } => Some(json!({"type": "text", "text": text})),
                        Block::ToolCall { id, name, args } => Some(json!({"type": "tool_use", "id": id, "name": name, "input": args})),
                        Block::Image { url: Some(u), .. } => {
                            Some(json!({"type": "image", "source": {"type": "url", "url": u}}))
                        }
                        Block::Image { media_type, data_b64: Some(d), .. } => Some(json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": media_type.clone().unwrap_or_else(|| "image/png".into()),
                                "data": d
                            }
                        })),
                        _ => None,
                    })
                    .collect();
                ("assistant".into(), blocks)
            }
            Role::Tool => {
                let blocks = m
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        Block::ToolResult {
                            tool_call_id,
                            content,
                            is_error,
                            ..
                        } => Some(json!({
                            "type": "tool_result", "tool_use_id": tool_call_id,
                            "content": content, "is_error": is_error
                        })),
                        _ => None,
                    })
                    .collect();
                ("user".into(), blocks)
            }
            Role::User | Role::System => {
                let mut blocks: Vec<Value> = Vec::new();
                let mut text = String::new();
                for b in &m.blocks {
                    match b {
                        Block::Text { text: t } => text.push_str(t),
                        Block::Image { url: Some(u), .. } => {
                            blocks.push(json!({"type": "image", "source": {"type": "url", "url": u}}));
                        }
                        Block::Image { media_type, data_b64: Some(d), .. } => blocks.push(json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": media_type.clone().unwrap_or_else(|| "image/png".into()),
                                "data": d
                            }
                        })),
                        Block::Audio { .. } => blocks.push(json!({
                            "type": "text",
                            "text": "[áudio omitido: o adaptador Anthropic não aceita áudio]"
                        })),
                        _ => {}
                    }
                }
                if !text.is_empty() || blocks.is_empty() {
                    blocks.push(json!({"type": "text", "text": text}));
                }
                ("user".into(), blocks)
            }
        };
        if blocks.is_empty() {
            continue;
        }
        if let Some((last_role, last_blocks)) = out.last_mut() {
            if *last_role == role {
                last_blocks.extend(blocks);
                continue;
            }
        }
        out.push((role, blocks));
    }
    out.into_iter()
        .map(|(role, blocks)| json!({"role": role, "content": blocks}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::serve_once;

    fn req() -> ChatRequest {
        ChatRequest {
            model: "claude-test".into(),
            system: "sys".into(),
            messages: vec![crate::Message::user("hi")],
            tools: vec![],
            max_tokens: 128,
            temperature: 0.0,
            ..ChatRequest::default()
        }
    }

    #[test]
    fn soma_leitura_e_criacao_de_cache_no_stream_e_no_json() {
        let usage = json!({
            "input_tokens": 3,
            "cache_read_input_tokens": 100,
            "cache_creation_input_tokens": 20,
            "cache_creation": {"ephemeral_5m_input_tokens": 20},
        });
        let full = json!({"usage": usage, "content": [{"type": "text", "text": "abcde"}]});
        let parsed = parse_full(&full.to_string(), &req()).unwrap();
        assert_eq!(parsed.usage.input, 123);
        assert_eq!(parsed.usage.output, 2);

        let body = format!(
            "data: {}\n\ndata: {}\n\ndata: {}\n\n",
            json!({"type":"message_start","message":{"usage":usage}}),
            json!({"type":"message_delta","usage":{"output_tokens":7}}),
            json!({"type":"message_stop"}),
        );
        let (url, handle) = serve_once(200, "text/event-stream", &body);
        let provider = Anthropic::new("a", "key", "fallback").with_base_url(url);
        let streamed = provider.chat(&req(), &mut |_| {}).unwrap();
        handle.join().unwrap();
        assert_eq!(streamed.usage.input, 123);
        assert_eq!(streamed.usage.output, 7);
    }

    #[test]
    fn streams_text_blocks() {
        let body = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":11}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Olá\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"!\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        let (url, handle) = serve_once(200, "text/event-stream", body);
        let p = Anthropic::new("a", "key", "fallback").with_base_url(url);
        let out = p.chat(&req(), &mut |_| {}).unwrap();
        assert_eq!(out.text(), "Olá!");
        assert_eq!(out.usage.input, 11);
        assert_eq!(out.usage.output, 2);
        let request = handle.join().unwrap();
        assert!(request.contains("x-api-key: key"));
        assert!(request.contains("anthropic-version"));
    }

    #[test]
    fn tool_use_is_parsed() {
        let body = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tu_1\",\"name\":\"shell.exec\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"command\\\":\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"pwd\\\"}\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n"
        );
        let (url, _h) = serve_once(200, "text/event-stream", body);
        let p = Anthropic::new("a", "key", "m").with_base_url(url);
        let out = p.chat(&req(), &mut |_| {}).unwrap();
        let calls = out.tool_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].2["command"], "pwd");
        assert_eq!(out.stop, StopReason::ToolCalls);
    }

    #[test]
    fn bearer_auth_and_static_models() {
        let body = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"kimi aqui\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n"
        );
        let (url, handle) = serve_once(200, "text/event-stream", body);
        let mut p = Anthropic::new("kimi", "moon-key", "m").with_base_url(url);
        p.auth = crate::AuthStyle::Bearer;
        p.static_models = vec![crate::ModelInfo {
            id: "kimi-k2.7-code".into(),
            input_modalities: vec!["text".into()],
            output_modalities: vec!["text".into()],
            context_length: 262144,
            ..Default::default()
        }];
        let out = p.chat(&req(), &mut |_| {}).unwrap();
        assert_eq!(out.text(), "kimi aqui");
        let sent = handle.join().unwrap().to_lowercase();
        assert!(sent.contains("authorization: bearer moon-key"), "{sent}");
        assert!(!sent.contains("x-api-key:"), "{sent}");
        let models = p.list_models(Some("text"), None).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].context_length, 262144);
        assert!(p.capabilities("kimi-k2.7-code").is_some());
    }

    #[test]
    fn linha_sse_gigante_falha_como_transporte() {
        // Linha única de 2 MiB (acima do teto de 1 MiB): falha como
        // transporte, sem acumular a linha inteira (issue #15).
        let mut body = String::from("data: {\"type\":\"content_block_delta\",\"delta\":");
        body.push_str(&"a".repeat(2 * 1024 * 1024));
        body.push_str("\n\n");
        let (url, _h) = serve_once(200, "text/event-stream", &body);
        let p = Anthropic::new("a", "key", "m").with_base_url(url);
        let err = p.chat(&req(), &mut |_| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Transport);
        assert!(
            err.message.contains(&crate::MAX_SSE_LINE_BYTES.to_string()),
            "{}",
            err.message
        );
    }

    #[test]
    fn tool_results_become_user_blocks() {
        let mut r = req();
        r.messages
            .push(crate::Message::assistant(vec![Block::tool_call(
                "shell.exec",
                "t1",
                json!({"command":"pwd"}),
            )]));
        r.messages
            .push(crate::Message::tool(vec![Block::tool_result(
                "shell.exec",
                "t1",
                "/tmp",
                false,
            )]));
        let msgs = to_anthropic_messages(&r);
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[1]["content"][0]["type"], "tool_use");
        assert_eq!(msgs[2]["role"], "user");
        assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
        assert_eq!(msgs[2]["content"][0]["tool_use_id"], "t1");
    }
}

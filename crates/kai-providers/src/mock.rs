//! Offline provider used for demos and end-to-end tests: no network, no keys.
//!
//! It understands three command prefixes so the whole governed action pipeline
//! can be exercised deterministically:
//!   `SHELL: <command>`  -> proposes `shell.exec`
//!   `WRITE: <path>::<content>` -> proposes `fs.write`
//!   anything else -> streams an echo

use crate::{
    estimate_request, estimate_tokens, Block, ChatRequest, Completion, GeneratedImage,
    ImageRequest, ModelCaps, ModelInfo, Provider, ProviderError, RerankHit, StopReason,
    StreamEvent, Transcription, TtsRequest, Usage,
};
use serde_json::json;

pub struct MockProvider {
    pub name: String,
}

impl MockProvider {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Provider for MockProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> &'static str {
        "mock"
    }

    fn is_local(&self) -> bool {
        true
    }

    fn chat(
        &self,
        req: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<Completion, crate::ProviderError> {
        let prompt = req
            .messages
            .iter()
            .rev()
            .find(|m| m.role == crate::Role::User)
            .map(|m| m.text())
            .unwrap_or_default();
        let trimmed = prompt.trim();

        // Assistente de configuração (`setup.chat`): o system prompt carrega o
        // marcador e a resposta é um JSON determinístico sobre a última fala.
        if req.system.contains("KAI-SETUP-ASSISTANT") {
            let text = setup_assistant_reply(trimmed);
            stream_text(&text, on_event);
            return Ok(Completion {
                blocks: vec![Block::text(text.clone())],
                usage: Usage {
                    input: estimate_request(req),
                    output: estimate_tokens(&text),
                },
                stop: StopReason::Stop,
            });
        }

        // A tool result already came back: answer instead of proposing again.
        if let Some(tool_msg) = req
            .messages
            .iter()
            .rev()
            .find(|m| m.role == crate::Role::Tool)
        {
            let failed = tool_msg
                .blocks
                .iter()
                .any(|b| matches!(b, crate::Block::ToolResult { is_error: true, .. }));
            let text = if failed {
                "(mock) a ação não foi executada (negada ou falhou)."
            } else {
                "(mock) ação executada; veja o resultado acima."
            };
            stream_text(text, on_event);
            return Ok(Completion {
                blocks: vec![Block::text(text)],
                usage: Usage {
                    input: estimate_request(req),
                    output: estimate_tokens(text),
                },
                stop: StopReason::Stop,
            });
        }
        // Multimodal echo: describe what arrived instead of proposing actions.
        let has_image = req
            .messages
            .iter()
            .any(|m| m.blocks.iter().any(|b| b.is_image()));
        let has_audio = req
            .messages
            .iter()
            .any(|m| m.blocks.iter().any(|b| b.is_audio()));
        if has_image || has_audio {
            let kind = if has_image && has_audio {
                "uma imagem e um áudio"
            } else if has_image {
                "uma imagem"
            } else {
                "um áudio"
            };
            let text = format!("(mock) Recebi {kind} junto do texto: {trimmed}");
            stream_text(&text, on_event);
            return Ok(Completion {
                blocks: vec![Block::text(text.clone())],
                usage: Usage {
                    input: estimate_request(req),
                    output: estimate_tokens(&text),
                },
                stop: StopReason::Stop,
            });
        }
        if let Some(cmd) = trimmed.strip_prefix("SHELL:") {
            let args = json!({"command": cmd.trim()});
            return Ok(Completion {
                blocks: vec![Block::tool_call("shell.exec", "mock_call_1", args)],
                usage: Usage {
                    input: estimate_request(req),
                    output: 12,
                },
                stop: StopReason::ToolCalls,
            });
        }
        if let Some(cmd) = trimmed.strip_prefix("TTS:") {
            let args = json!({"text": cmd.trim()});
            return Ok(Completion {
                blocks: vec![Block::tool_call("media.tts", "mock_call_tts", args)],
                usage: Usage {
                    input: estimate_request(req),
                    output: 8,
                },
                stop: StopReason::ToolCalls,
            });
        }
        if let Some(rest) = trimmed.strip_prefix("TRANSCRIBE:") {
            let args = json!({"path": rest.trim()});
            return Ok(Completion {
                blocks: vec![Block::tool_call("media.transcribe", "mock_call_stt", args)],
                usage: Usage {
                    input: estimate_request(req),
                    output: 8,
                },
                stop: StopReason::ToolCalls,
            });
        }
        if let Some(rest) = trimmed.strip_prefix("IMAGE:") {
            let args = json!({"prompt": rest.trim()});
            return Ok(Completion {
                blocks: vec![Block::tool_call(
                    "media.image_generate",
                    "mock_call_img",
                    args,
                )],
                usage: Usage {
                    input: estimate_request(req),
                    output: 8,
                },
                stop: StopReason::ToolCalls,
            });
        }
        if let Some(rest) = trimmed.strip_prefix("MCP:") {
            let args = json!({"text": rest.trim()});
            return Ok(Completion {
                blocks: vec![Block::tool_call("mcp:fake:echo", "mock_call_3", args)],
                usage: Usage {
                    input: estimate_request(req),
                    output: 12,
                },
                stop: StopReason::ToolCalls,
            });
        }
        if let Some(task) = trimmed.strip_prefix("SPAWN:") {
            let args = json!({"task": task.trim(), "max_steps": 3});
            return Ok(Completion {
                blocks: vec![Block::tool_call("agent.spawn", "mock_call_spawn", args)],
                usage: Usage {
                    input: estimate_request(req),
                    output: 8,
                },
                stop: StopReason::ToolCalls,
            });
        }
        if let Some(rest) = trimmed.strip_prefix("PARALLEL:") {
            // Tarefas separadas por `;;` (mesmo padrão de gatilho do SPAWN:).
            let tasks: Vec<serde_json::Value> = rest
                .split(";;")
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
                .map(|t| json!(t))
                .collect();
            let args = json!({"tasks": tasks, "max_steps": 3, "concurrency": 2});
            return Ok(Completion {
                blocks: vec![Block::tool_call(
                    "agent.parallel",
                    "mock_call_parallel",
                    args,
                )],
                usage: Usage {
                    input: estimate_request(req),
                    output: 8,
                },
                stop: StopReason::ToolCalls,
            });
        }
        if let Some(name) = trimmed.strip_prefix("SKILLLOAD:") {
            let args = json!({"name": name.trim()});
            return Ok(Completion {
                blocks: vec![Block::tool_call("skills.load", "mock_call_skill", args)],
                usage: Usage {
                    input: estimate_request(req),
                    output: 8,
                },
                stop: StopReason::ToolCalls,
            });
        }
        if let Some(rest) = trimmed.strip_prefix("WRITE:") {
            let (path, content) = rest.split_once("::").unwrap_or((rest, ""));
            let args = json!({"path": path.trim(), "content": content});
            return Ok(Completion {
                blocks: vec![Block::tool_call("fs.write", "mock_call_2", args)],
                usage: Usage {
                    input: estimate_request(req),
                    output: 12,
                },
                stop: StopReason::ToolCalls,
            });
        }

        let text = if trimmed.is_empty() {
            "(mock) Nenhum provedor real configurado. Adicione `providers` em ~/.config/kai/config.yaml.".to_string()
        } else {
            format!(
                "(mock) Recebi: {trimmed}\n\nNenhum provedor real está configurado; \
                 este é o provedor offline. Use `SHELL: <comando>` ou `WRITE: <arquivo>::<conteúdo>` \
                 para exercitar o fluxo de aprovação."
            )
        };
        stream_text(&text, on_event);
        Ok(Completion {
            blocks: vec![Block::text(text.clone())],
            usage: Usage {
                input: estimate_request(req),
                output: estimate_tokens(&text),
            },
            stop: StopReason::Stop,
        })
    }

    fn operations(&self) -> &'static [&'static str] {
        &[
            "embeddings",
            "tts",
            "transcribe",
            "image",
            "rerank",
            "decisions",
        ]
    }

    fn capabilities(&self, model: &str) -> Option<ModelCaps> {
        let info = catalogue().into_iter().find(|m| m.id == model)?;
        Some(info.caps())
    }

    fn list_models(
        &self,
        modality: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<ModelInfo>, ProviderError> {
        let mut out: Vec<ModelInfo> = catalogue()
            .into_iter()
            .filter(|m| {
                let mod_ok = modality
                    .map(|modality| {
                        modality == "all"
                            || m.input_modalities.iter().any(|x| x == modality)
                            || m.output_modalities.iter().any(|x| x == modality)
                    })
                    .unwrap_or(true);
                let q_ok = query
                    .map(|q| q.is_empty() || m.id.contains(q) || m.name.contains(q))
                    .unwrap_or(true);
                mod_ok && q_ok
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    fn embeddings(&self, _model: &str, inputs: &[String]) -> Result<Vec<Vec<f32>>, ProviderError> {
        Ok(inputs.iter().map(|t| mock_embedding(t)).collect())
    }

    fn generate_image(&self, req: &ImageRequest) -> Result<Vec<GeneratedImage>, ProviderError> {
        const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII=";
        let n = req.n.clamp(1, 4);
        Ok((0..n)
            .map(|_| GeneratedImage {
                media_type: "image/png".into(),
                url: None,
                b64_json: Some(PNG_1X1.into()),
            })
            .collect())
    }

    fn text_to_speech(&self, req: &TtsRequest) -> Result<Vec<u8>, ProviderError> {
        Ok(format!("MOCK-TTS[{}]:{}", req.voice, req.input).into_bytes())
    }

    fn transcribe(
        &self,
        _model: &str,
        audio_b64: &str,
        format: &str,
        language: Option<&str>,
        _verbose: bool,
    ) -> Result<Transcription, ProviderError> {
        Ok(Transcription {
            text: format!(
                "[mock] transcrição de áudio {} ({} caracteres base64{})",
                format,
                audio_b64.len(),
                language
                    .map(|l| format!(", idioma {l}"))
                    .unwrap_or_default()
            ),
            language: language.map(|l| l.to_string()),
            duration: None,
            segments: vec![],
        })
    }

    fn rerank(
        &self,
        _model: &str,
        query: &str,
        documents: &[String],
        top_n: usize,
    ) -> Result<Vec<RerankHit>, ProviderError> {
        let q: std::collections::HashSet<String> = query
            .to_lowercase()
            .split_whitespace()
            .map(|w| w.to_string())
            .collect();
        let mut hits: Vec<RerankHit> = documents
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let lower = d.to_lowercase();
                let score = q.iter().filter(|w| lower.contains(w.as_str())).count() as f64;
                RerankHit { index: i, score }
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        hits.truncate(top_n.max(1));
        Ok(hits)
    }

    fn decisions(
        &self,
        _model: &str,
        state: serde_json::Value,
        questions: serde_json::Value,
    ) -> Result<serde_json::Value, ProviderError> {
        let mut answers = serde_json::Map::new();
        if let Some(qs) = questions.as_object() {
            for (key, q) in qs {
                let ty = q.get("type").and_then(|t| t.as_str()).unwrap_or("choice");
                let answer = match ty {
                    "noul" => serde_json::json!({"type": "noul", "noul": 0.5, "confidence": 0.5}),
                    "score" => {
                        let n = q
                            .get("criteria")
                            .and_then(|c| c.as_array())
                            .map(|a| a.len())
                            .unwrap_or(3)
                            .max(2);
                        let mid = ((n - 1) as f64) / 2.0;
                        serde_json::json!({"type": "score", "score": mid, "confidence": 0.5})
                    }
                    _ => {
                        // Mock "decision": pick the criterion whose description
                        // shares the most words with the state. Deterministic.
                        let state_text = state.to_string().to_lowercase();
                        let state_tokens: Vec<&str> = state_text
                            .split(|c: char| !c.is_alphanumeric())
                            .filter(|w| w.len() > 3)
                            .collect();
                        let mut best = "sim".to_string();
                        let mut best_score = i64::MIN;
                        if let Some(obj) = q.get("criteria").and_then(|c| c.as_object()) {
                            for (name, desc) in obj {
                                let desc_text = desc.to_string().to_lowercase();
                                let desc_tokens: Vec<&str> = desc_text
                                    .split(|c: char| !c.is_alphanumeric())
                                    .filter(|w| w.len() > 3)
                                    .collect();
                                // Deterministic lexical score: full containment, or a
                                // shared 3-letter stem (mock only; real models are semantic).
                                let mut score = 0i64;
                                for w in &desc_tokens {
                                    for t in &state_tokens {
                                        if w.contains(t) || t.contains(w) {
                                            score += 2;
                                        } else if w.chars().take(3).eq(t.chars().take(3)) {
                                            score += 1;
                                        }
                                    }
                                }
                                // Tie-break: shorter description wins (specific beats broad).
                                score -= desc_tokens.len() as i64 / 10;
                                if score > best_score {
                                    best_score = score;
                                    best = name.clone();
                                }
                            }
                        }
                        serde_json::json!({"type": "choice", "choice": best, "confidence": 0.5, "probabilities": {best: 0.5}})
                    }
                };
                answers.insert(key.clone(), answer);
            }
        }
        Ok(serde_json::json!({
            "model": "mock-decision",
            "provider": "mock",
            "state_echo": state,
            "answers": answers,
            "usage": {"input_tokens": 1, "output_tokens": 1},
        }))
    }
}

/// Resposta determinística do assistente de configuração (offline/testes).
/// Os tópicos específicos são testados antes do genérico "configurar" para
/// que "quero configurar limites" proponha limites, e não as boas-vindas.
fn setup_assistant_reply(last_user: &str) -> String {
    let lower = last_user.trim().to_lowercase();
    let payload = if lower.contains("provedor") {
        json!({
            "reply": "Preparei uma proposta de provedor mock offline para você testar. Se for um provedor real, a chave vai no campo seguro como secret://<nome>.",
            "questions": [],
            "proposals": [{
                "id": "p1",
                "kind": "provider",
                "provider": {"name": "mock", "kind": "mock", "model": "mock"},
                "summary": "Cria o provedor mock offline (mock/mock) para testes sem rede."
            }],
            "done": false,
        })
    } else if lower.contains("limites") {
        json!({
            "reply": "Preparei os limites fortes padrão: 64 passos, 8192 tokens por chamada, orçamento de 4M e compactação em 64k.",
            "questions": [],
            "proposals": [{
                "id": "p1",
                "kind": "section",
                "section": "limits",
                "value": {
                    "max_steps": 64,
                    "max_tokens_per_call": 8192,
                    "budget_tokens": 4000000,
                    "compact_at_tokens": 64_000,
                    "max_subagents": 6,
                    "subagent_max_steps": 32
                },
                "summary": "Aplica os limites fortes padrão (64 passos, 8192 tokens/chamada, orçamento 4M, compactação 64k, 6 subagentes de até 32 passos)."
            }],
            "done": false,
        })
    } else if lower.contains("projeto") {
        json!({
            "reply": "Preparei a proposta de projeto em /tmp/kai-projeto. Se a pasta não existir, o daemon descarta a proposta.",
            "questions": [],
            "proposals": [{
                "id": "p1",
                "kind": "project",
                "project": {"name": "meu-projeto", "path": "/tmp/kai-projeto", "activate": true},
                "summary": "Cadastra /tmp/kai-projeto como projeto meu-projeto e o ativa."
            }],
            "done": false,
        })
    } else if lower.contains("workspace") {
        json!({
            "reply": "Qual é o caminho absoluto do workspace que você quer usar?",
            "questions": [{
                "id": "workspace",
                "prompt": "Qual é o caminho absoluto do workspace?",
                "kind": "text",
                "options": [],
                "placeholder": "/caminho/do/workspace"
            }],
            "proposals": [],
            "done": false,
        })
    } else if lower.is_empty() || lower.contains("configurar") || lower == "configure" {
        json!({
            "reply": "Bem-vindo ao assistente de configuração do kAI Assistant. O que você quer configurar primeiro?",
            "questions": [{
                "id": "topico",
                "prompt": "O que você quer configurar primeiro?",
                "kind": "choice",
                "options": ["provedor", "limites", "projeto", "workspace"],
                "placeholder": ""
            }],
            "proposals": [],
            "done": false,
        })
    } else {
        json!({
            "reply": "O que você quer configurar primeiro?",
            "questions": [{
                "id": "topico",
                "prompt": "O que você quer configurar primeiro?",
                "kind": "choice",
                "options": ["provedor", "limites", "projeto", "workspace"],
                "placeholder": ""
            }],
            "proposals": [],
            "done": false,
        })
    };
    payload.to_string()
}

/// Split a reply into small stream events without ever cutting a character.
fn stream_text(text: &str, on_event: &mut dyn FnMut(StreamEvent)) {
    let mut remaining = text;
    while !remaining.is_empty() {
        let (piece, rest) = remaining.split_at(remaining.floor_char_boundary(48));
        on_event(StreamEvent::TextDelta(piece.to_owned()));
        remaining = rest;
    }
}

fn catalogue() -> Vec<ModelInfo> {
    let mk = |id: &str, input: &[&str], output: &[&str], ctx: u64| ModelInfo {
        id: id.into(),
        name: id.into(),
        context_length: ctx,
        input_modalities: input.iter().map(|s| s.to_string()).collect(),
        output_modalities: output.iter().map(|s| s.to_string()).collect(),
        supported_parameters: vec!["tools".into(), "temperature".into()],
        price_prompt: 0.0,
        price_completion: 0.0,
    };
    vec![
        mk(
            "mock",
            &["text", "image", "audio"],
            &["text", "image"],
            16384,
        ),
        mk("mock-vision", &["text", "image", "audio"], &["text"], 32768),
        mk("mock-image", &["text"], &["image"], 8192),
        mk("mock-embed", &["text"], &["embeddings"], 8192),
        mk("mock-tts", &["text"], &["speech"], 4096),
        mk("mock-stt", &["audio"], &["transcription"], 4096),
        mk(
            "mock-decision",
            &["text", "image", "audio"],
            &["decisions"],
            8192,
        ),
        mk("mock-rerank", &["text"], &["rerank"], 4096),
    ]
}

/// Deterministic 16-dimensional "embedding": hashed token buckets. Same text
/// (or texts sharing words) land close together — enough for offline tests.
pub fn mock_embedding(text: &str) -> Vec<f32> {
    let mut v = vec![0f32; 16];
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for tok in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if tok.is_empty() {
            continue;
        }
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in tok.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= h;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        let idx = (h % 16) as usize;
        let sign = if h >> 60 & 1 == 0 { 1.0 } else { -1.0 };
        v[idx] += sign * (1.0 + (h % 7) as f32 / 10.0);
    }
    let _ = hash;
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in &mut v {
            *x /= norm;
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;

    fn req(prompt: &str) -> ChatRequest {
        ChatRequest {
            model: "mock".into(),
            system: String::new(),
            messages: vec![Message::user(prompt)],
            tools: vec![],
            max_tokens: 0,
            temperature: 0.0,
            ..ChatRequest::default()
        }
    }

    #[test]
    fn echoes_without_network() {
        let p = MockProvider::new("mock");
        let mut streamed = String::new();
        let out = p
            .chat(&req("olá"), &mut |e| {
                if let StreamEvent::TextDelta(t) = e {
                    streamed.push_str(&t);
                }
            })
            .unwrap();
        assert!(streamed.contains("Recebi: olá"));
        assert_eq!(out.text(), streamed);
    }

    #[test]
    fn shell_prefix_proposes_command() {
        let p = MockProvider::new("mock");
        let out = p.chat(&req("SHELL: ls -la"), &mut |_| {}).unwrap();
        let calls = out.tool_calls();
        assert_eq!(calls[0].1, "shell.exec");
        assert_eq!(calls[0].2["command"], "ls -la");
        assert_eq!(out.stop, StopReason::ToolCalls);
    }

    #[test]
    fn setup_assistant_marker_replies_with_json_proposals() {
        let p = MockProvider::new("mock");
        let setup_req = |prompt: &str| ChatRequest {
            system: "KAI-SETUP-ASSISTANT\nschema...".into(),
            messages: vec![Message::user(prompt)],
            ..req("")
        };
        let limits: serde_json::Value = serde_json::from_str(
            &p.chat(&setup_req("quero configurar limites"), &mut |_| {})
                .unwrap()
                .text(),
        )
        .unwrap();
        assert_eq!(limits["proposals"][0]["section"], "limits");
        assert_eq!(limits["proposals"][0]["value"]["max_steps"], 64);
        assert_eq!(limits["proposals"][0]["value"]["budget_tokens"], 4000000);
        let prov: serde_json::Value = serde_json::from_str(
            &p.chat(&setup_req("configure um provedor"), &mut |_| {})
                .unwrap()
                .text(),
        )
        .unwrap();
        assert_eq!(prov["proposals"][0]["kind"], "provider");
        assert_eq!(prov["proposals"][0]["provider"]["kind"], "mock");
        let welcome: serde_json::Value =
            serde_json::from_str(&p.chat(&setup_req(""), &mut |_| {}).unwrap().text()).unwrap();
        assert_eq!(welcome["done"], false);
        assert!(!welcome["questions"].as_array().unwrap().is_empty());
    }

    #[test]
    fn streams_multibyte_text_at_char_boundaries() {
        // UX13: no U+FFFD from slicing the 48-byte stream blocks.
        let p = MockProvider::new("mock");
        let prompt = "ação — aprovação, coração, 漢字, 👩‍💻 e mais texto para passar do bloco";
        let mut streamed = String::new();
        let out = p
            .chat(&req(prompt), &mut |e| {
                if let StreamEvent::TextDelta(t) = e {
                    streamed.push_str(&t);
                }
            })
            .unwrap();
        assert!(!streamed.contains('\u{FFFD}'));
        assert!(!out.text().contains('\u{FFFD}'));
        assert_eq!(out.text(), streamed);
        assert!(streamed.contains("aprovação"));
    }
}

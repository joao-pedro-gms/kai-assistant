//! OpenRouter adapter.
//!
//! Chat completions delegate to the OpenAI-compatible adapter (same wire
//! format, plus OpenRouter's `provider` routing object and attribution
//! headers). Everything else uses OpenRouter's dedicated endpoints:
//!
//! | Operation      | Endpoint                                            |
//! |----------------|-----------------------------------------------------|
//! | models/text    | `GET  /models?output_modalities=…`                  |
//! | models/image   | `GET  /images/models`                               |
//! | models/embed   | `GET  /embeddings/models`                           |
//! | models/speech  | `GET  /audio/speech/models`                         |
//! | models/stt     | `GET  /audio/transcriptions/models`                 |
//! | models/rerank  | `GET  /rerank/models`                               |
//! | image gen      | `POST /images`                                      |
//! | embeddings     | `POST /embeddings`                                  |
//! | TTS            | `POST /audio/speech`                                |
//! | transcription  | `POST /audio/transcriptions` (JSON base64)          |
//! | rerank         | `POST /rerank`                                      |
//! | decisions      | `POST /api/alpha/decisions` (alpha, shape may move) |

use crate::openai::{parse_generated_images, parse_transcription, OpenAiCompat};
use crate::{
    map_ureq_error, Block, ChatRequest, Completion, ErrorKind, GeneratedImage, ImageRequest,
    ModelCaps, ModelInfo, Provider, ProviderError, RerankHit, StopReason, StreamEvent,
    Transcription, TtsRequest,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct OpenRouter {
    pub inner: OpenAiCompat,
    cache: Mutex<HashMap<String, (Instant, Vec<ModelInfo>)>>,
}

impl OpenRouter {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        default_model: impl Into<String>,
        referer: Option<String>,
        title: Option<String>,
        routing: Option<Value>,
    ) -> Self {
        let mut inner = OpenAiCompat::new(name, base_url, api_key, default_model);
        if let Some(r) = &referer {
            if !r.is_empty() {
                inner.extra_headers.push(("HTTP-Referer".into(), r.clone()));
            }
        }
        let title = title.unwrap_or_else(|| "kAI Assistant".into());
        inner.extra_headers.push(("X-Title".into(), title));
        inner.provider_routing = routing;
        Self {
            inner,
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn origin(&self) -> String {
        let base = self.inner.base_url.trim_end_matches('/');
        base.strip_suffix("/api/v1").unwrap_or(base).to_string()
    }

    fn get_json(&self, url: &str) -> Result<Value, ProviderError> {
        let resp = self
            .inner
            .authorize(self.inner.agent().get(url))
            .call()
            .map_err(map_ureq_error)?;
        resp.into_json()
            .map_err(|e| ProviderError::new(ErrorKind::Server, e.to_string()))
    }

    fn post_json(&self, url: &str, body: Value) -> Result<Value, ProviderError> {
        let resp = self
            .inner
            .authorize(self.inner.agent().post(url))
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(map_ureq_error)?;
        let ctype = resp.header("content-type").unwrap_or("").to_string();
        let mut text = String::new();
        resp.into_reader()
            .take(64 * 1024 * 1024)
            .read_to_string(&mut text)
            .map_err(|e| ProviderError::new(ErrorKind::Transport, e.to_string()))?;
        let v: Value = serde_json::from_str(&text).map_err(|e| {
            ProviderError::new(
                ErrorKind::Server,
                format!("resposta não-JSON ({ctype}): {e}"),
            )
        })?;
        if let Some(err) = v.get("error") {
            if !err.is_null() {
                return Err(ProviderError::new(ErrorKind::Server, err.to_string()));
            }
        }
        Ok(v)
    }

    fn models_url(&self, modality: Option<&str>, query: Option<&str>) -> String {
        let base = self.inner.base_url.trim_end_matches('/');
        let m = modality.map(|m| m.to_lowercase());
        let mut url = match m.as_deref() {
            Some("image") => format!("{base}/images/models"),
            Some("embeddings") | Some("embedding") => format!("{base}/embeddings/models"),
            Some("speech") | Some("tts") => format!("{base}/audio/speech/models"),
            Some("transcription") | Some("stt") => format!("{base}/audio/transcriptions/models"),
            Some("rerank") => format!("{base}/rerank/models"),
            Some("decisions") | Some("decision") => {
                format!("{base}/models?output_modalities=decisions&limit=200")
            }
            Some("all") => format!("{base}/models?output_modalities=all&limit=1000"),
            _ => format!("{base}/models?output_modalities=text&limit=1000"),
        };
        if let Some(q) = query {
            if !q.is_empty() {
                url.push_str(&format!(
                    "{}q={}",
                    if url.contains('?') { "&" } else { "?" },
                    crate::openai::urlencoding_pub(q)
                ));
            }
        }
        url
    }
}

impl Provider for OpenRouter {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn kind(&self) -> &'static str {
        "openrouter"
    }

    fn chat(
        &self,
        req: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<Completion, ProviderError> {
        self.inner.chat(req, on_event)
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
        let all = self.list_models(Some("all"), None).ok()?;
        all.into_iter().find(|m| m.id == model).map(|m| m.caps())
    }

    fn list_models(
        &self,
        modality: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<ModelInfo>, ProviderError> {
        let key = format!("{}|{}", modality.unwrap_or("text"), query.unwrap_or(""));
        {
            let cache = self.cache.lock().unwrap();
            if let Some((at, models)) = cache.get(&key) {
                if at.elapsed() < Duration::from_secs(600) {
                    return Ok(models.clone());
                }
            }
        }
        let url = self.models_url(modality, query);
        let v = self.get_json(&url)?;
        let models = parse_models(&v);
        self.cache
            .lock()
            .unwrap()
            .insert(key, (Instant::now(), models.clone()));
        Ok(models)
    }

    fn embeddings(&self, model: &str, inputs: &[String]) -> Result<Vec<Vec<f32>>, ProviderError> {
        self.inner.embeddings(model, inputs)
    }

    fn generate_image(&self, req: &ImageRequest) -> Result<Vec<GeneratedImage>, ProviderError> {
        let model = if req.model.is_empty() {
            self.inner.default_model.clone()
        } else {
            req.model.clone()
        };
        let mut body = json!({
            "model": model,
            "prompt": req.prompt,
            "n": req.n.max(1),
            "response_format": "url",
        });
        if let Some(v) = &req.aspect_ratio {
            body["aspect_ratio"] = json!(v);
        }
        if let Some(v) = &req.resolution {
            body["resolution"] = json!(v);
        }
        if let Some(v) = &req.size {
            body["size"] = json!(v);
        }
        if let Some(v) = &req.quality {
            body["quality"] = json!(v);
        }
        if let Some(v) = &req.output_format {
            body["output_format"] = json!(v);
        }
        if let Some(v) = req.seed {
            body["seed"] = json!(v);
        }
        if !req.input_references.is_empty() {
            body["input_references"] = Value::Array(
                req.input_references
                    .iter()
                    .map(|u| json!({"type": "image_url", "image_url": {"url": u}}))
                    .collect(),
            );
        }
        if let Some(r) = &self.inner.provider_routing {
            if !r.is_null() {
                body["provider"] = r.clone();
            }
        }
        let v = self.post_json(&self.inner.url("/images"), body)?;
        Ok(parse_generated_images(&v, req))
    }

    fn text_to_speech(&self, req: &TtsRequest) -> Result<Vec<u8>, ProviderError> {
        self.inner.text_to_speech(req)
    }

    fn transcribe(
        &self,
        model: &str,
        audio_b64: &str,
        format: &str,
        language: Option<&str>,
        verbose: bool,
    ) -> Result<Transcription, ProviderError> {
        let model = if model.is_empty() {
            self.inner.default_model.clone()
        } else {
            model.to_string()
        };
        let mut body = json!({
            "model": model,
            "input_audio": {"data": audio_b64, "format": format},
            "response_format": if verbose { "verbose_json" } else { "json" },
        });
        if let Some(lang) = language {
            if !lang.is_empty() {
                body["language"] = json!(lang);
            }
        }
        if verbose {
            body["timestamp_granularities"] = json!(["segment"]);
        }
        if let Some(r) = &self.inner.provider_routing {
            if !r.is_null() {
                body["provider"] = r.clone();
            }
        }
        let v = self.post_json(&self.inner.url("/audio/transcriptions"), body)?;
        Ok(parse_transcription(&v))
    }

    fn rerank(
        &self,
        model: &str,
        query: &str,
        documents: &[String],
        top_n: usize,
    ) -> Result<Vec<RerankHit>, ProviderError> {
        let mut body = json!({
            "model": model,
            "query": query,
            "documents": documents,
            "top_n": top_n.max(1),
        });
        if let Some(r) = &self.inner.provider_routing {
            if !r.is_null() {
                body["provider"] = r.clone();
            }
        }
        let v = self.post_json(&self.inner.url("/rerank"), body)?;
        let arr = v
            .get("results")
            .or_else(|| v.get("data"))
            .and_then(|d| d.as_array())
            .ok_or_else(|| {
                ProviderError::new(ErrorKind::Server, format!("rerank sem results: {v}"))
            })?;
        let mut hits: Vec<RerankHit> = arr
            .iter()
            .map(|h| {
                let index = h.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                let score = h
                    .get("relevance_score")
                    .or_else(|| h.get("score"))
                    .and_then(|s| s.as_f64())
                    .unwrap_or(0.0);
                RerankHit { index, score }
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(hits)
    }

    fn decisions(
        &self,
        model: &str,
        state: Value,
        questions: Value,
    ) -> Result<Value, ProviderError> {
        let mut body = json!({
            "model": model,
            "state": state,
            "questions": questions,
        });
        if let Some(r) = &self.inner.provider_routing {
            if !r.is_null() {
                body["provider"] = r.clone();
            }
        }
        let url = format!("{}/api/alpha/decisions", self.origin());
        self.post_json(&url, body)
    }
}

pub fn parse_models(v: &Value) -> Vec<ModelInfo> {
    let Some(arr) = v.get("data").and_then(|d| d.as_array()) else {
        return vec![];
    };
    arr.iter().filter_map(parse_model_info).collect()
}

fn modalities_of(v: &Value, key: &str) -> Vec<String> {
    // Handles `["text","image"]`, `[{"type":"text"}, …]` and nested typed shapes.
    let Some(arr) = v.get(key).and_then(|x| x.as_array()) else {
        return vec![];
    };
    arr.iter()
        .filter_map(|item| {
            item.as_str().map(|s| s.to_string()).or_else(|| {
                item.get("type")
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string())
            })
        })
        .collect()
}

fn price_of(pricing: &Value, key: &str) -> f64 {
    price_opt(pricing, key).unwrap_or(0.0)
}

/// Preço por token reportado (string ou número); `None` se a chave não veio
/// ou não parseia. Um "0" reportado é preço conhecido (ex.: embeddings).
fn price_opt(pricing: &Value, key: &str) -> Option<f64> {
    match pricing.get(key) {
        Some(Value::String(s)) => s.trim().parse().ok(),
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    }
}

pub fn parse_model_info(v: &Value) -> Option<ModelInfo> {
    let id = v.get("id").and_then(|i| i.as_str())?;
    if id.is_empty() {
        return None;
    }
    let arch = v.get("architecture");
    let mut input = arch
        .map(|a| modalities_of(a, "input_modalities"))
        .unwrap_or_default();
    if input.is_empty() {
        input = modalities_of(v, "input_modalities");
    }
    let mut output = arch
        .map(|a| modalities_of(a, "output_modalities"))
        .unwrap_or_default();
    if output.is_empty() {
        output = modalities_of(v, "output_modalities");
    }
    if input.is_empty() && output.is_empty() {
        // Speech/image catalogue endpoints sometimes only type their outputs.
        output = modalities_of(v, "output_modalities");
    }
    let params: Vec<String> = match v.get("supported_parameters") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|p| p.as_str().map(|s| s.to_string()))
            .collect(),
        Some(Value::Object(obj)) => obj.keys().cloned().collect(),
        _ => vec![],
    };
    let pricing = v.get("pricing");
    Some(ModelInfo {
        id: id.to_string(),
        name: v
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or(id)
            .to_string(),
        context_length: v
            .get("context_length")
            .and_then(|c| c.as_u64())
            .or_else(|| v.get("context_window").and_then(|c| c.as_u64()))
            .unwrap_or(0),
        input_modalities: input,
        output_modalities: output,
        supported_parameters: params,
        price_prompt: pricing.map(|p| price_of(p, "prompt")).unwrap_or(0.0),
        price_completion: pricing.map(|p| price_of(p, "completion")).unwrap_or(0.0),
        price_in_per_1m: pricing
            .and_then(|p| price_opt(p, "prompt"))
            .map(|p| p * 1_000_000.0),
        price_out_per_1m: pricing
            .and_then(|p| price_opt(p, "completion"))
            .map(|p| p * 1_000_000.0),
        intelligence_index: crate::intelligence_index_for(&format!(
            "{} {}",
            id,
            v.get("name").and_then(|n| n.as_str()).unwrap_or(id)
        )),
    })
}

#[allow(dead_code)]
fn _unused(_: Block, _: StopReason) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::serve_once;

    fn provider(base: String) -> OpenRouter {
        OpenRouter::new(
            "or",
            base,
            "sk-test",
            "openai/gpt-4o-mini",
            None,
            None,
            None,
        )
    }

    #[test]
    fn parses_models_catalogue() {
        let body = r#"{"data":[
          {"id":"google/gemini-2.5-flash","name":"Gemini 2.5 Flash","context_length":1048576,
           "architecture":{"input_modalities":["text","image","audio"],"output_modalities":["text"]},
           "pricing":{"prompt":"0.0000003","completion":"0.0000025"},
           "supported_parameters":["tools","reasoning"]},
          {"id":"openai/text-embedding-3-small","context_length":8192,
           "architecture":{"input_modalities":["text"],"output_modalities":["embeddings"]},
           "pricing":{"prompt":"0.00000002","completion":"0"}}
        ]}"#;
        let (url, handle) = serve_once(200, "application/json", body);
        let p = provider(url);
        let models = p.list_models(None, None).unwrap();
        assert_eq!(models.len(), 2);
        let gemini = &models[0];
        assert_eq!(gemini.context_length, 1048576);
        assert!(gemini.input_modalities.contains(&"audio".to_string()));
        assert!(gemini.price_prompt > 0.0 && gemini.price_completion > gemini.price_prompt);
        // pricing por token do endpoint -> USD por 1M tokens
        let near = |got: Option<f64>, want: f64| {
            got.map(|g| (g - want).abs() < 1e-9).unwrap_or(false)
        };
        assert!(near(gemini.price_in_per_1m, 0.3), "{gemini:?}");
        assert!(near(gemini.price_out_per_1m, 2.5), "{gemini:?}");
        assert!(near(models[1].price_in_per_1m, 0.02), "{:?}", models[1]);
        assert_eq!(models[1].price_out_per_1m, Some(0.0), "{:?}", models[1]);
        assert!(gemini.supported_parameters.contains(&"tools".to_string()));
        assert_eq!(models[1].output_modalities, vec!["embeddings"]);
        let req = handle.join().unwrap();
        assert!(req.contains("output_modalities=text"), "{req}");
        assert!(req.contains("authorization: Bearer sk-test"));
    }

    #[test]
    fn parse_model_info_without_pricing_leaves_price_unknown() {
        let v = serde_json::json!({
            "id": "anthropic/claude-opus-5.5",
            "name": "Claude Opus 5.5",
            "context_length": 200000
        });
        let info = parse_model_info(&v).unwrap();
        assert_eq!(info.price_in_per_1m, None);
        assert_eq!(info.price_out_per_1m, None);
        assert_eq!(info.intelligence_index, Some(59.1));
    }

    #[test]
    fn image_models_use_images_endpoint() {
        let (url, handle) = serve_once(200, "application/json", r#"{"data":[]}"#);
        let p = provider(url);
        let _ = p.list_models(Some("image"), None).unwrap();
        let req = handle.join().unwrap();
        assert!(req.contains("/images/models"), "{req}");
    }

    #[test]
    fn embeddings_batch_parses_and_sends_provider_routing() {
        let body = r#"{"data":[{"index":1,"embedding":[0.1,0.2]},{"index":0,"embedding":[1.0,0.0]}],"usage":{"prompt_tokens":3}}"#;
        let (url, handle) = serve_once(200, "application/json", body);
        let mut p = provider(url);
        p.inner.provider_routing = Some(json!({"order":["openai"],"allow_fallbacks":true}));
        let vecs = p
            .embeddings("openai/text-embedding-3-small", &["a".into(), "b".into()])
            .unwrap();
        assert_eq!(vecs.len(), 2);
        assert_eq!(vecs[0], vec![1.0f32, 0.0]);
        let req = handle.join().unwrap();
        assert!(req.contains("/embeddings"), "{req}");
        assert!(req.contains("\"order\""), "{req}");
    }

    #[test]
    fn image_generation_parses_url_result() {
        let body = r#"{"data":[{"url":"https://example.com/x.png","media_type":"image/png"}],"expires_at":1,"usage":{"cost":0.04}}"#;
        let (url, handle) = serve_once(200, "application/json", body);
        let p = provider(url);
        let req = ImageRequest {
            prompt: "um gato".into(),
            model: "bytedance-seed/seedream-4.5".into(),
            aspect_ratio: Some("16:9".into()),
            resolution: Some("2K".into()),
            ..ImageRequest::default()
        };
        let imgs = p.generate_image(&req).unwrap();
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].media_type, "image/png");
        assert!(imgs[0].url.as_ref().unwrap().contains("x.png"));
        let sent = handle.join().unwrap();
        assert!(sent.contains("/images"), "{sent}");
        assert!(sent.contains("16:9"), "{sent}");
        assert!(sent.contains("2K"), "{sent}");
    }

    #[test]
    fn transcribe_sends_base64_json() {
        let body =
            r#"{"text":"olá mundo","language":"portuguese","duration":1.2,"usage":{"cost":0.001}}"#;
        let (url, handle) = serve_once(200, "application/json", body);
        let p = provider(url);
        let out = p
            .transcribe("openai/whisper-large-v3", "QUJD", "wav", Some("pt"), false)
            .unwrap();
        assert_eq!(out.text, "olá mundo");
        assert_eq!(out.language.as_deref(), Some("portuguese"));
        let sent = handle.join().unwrap();
        assert!(sent.contains("/audio/transcriptions"), "{sent}");
        assert!(sent.contains("input_audio"), "{sent}");
        assert!(sent.contains("QUJD"), "{sent}");
    }

    #[test]
    fn rerank_parses_results_sorted() {
        let body =
            r#"{"results":[{"index":2,"relevance_score":0.9},{"index":0,"relevance_score":0.1}]}"#;
        let (url, _h) = serve_once(200, "application/json", body);
        let p = provider(url);
        let hits = p
            .rerank(
                "cohere/rerank-v3.5",
                "q",
                &["a".into(), "b".into(), "c".into()],
                2,
            )
            .unwrap();
        assert_eq!(hits[0].index, 2);
        assert!((hits[0].score - 0.9).abs() < 1e-9);
    }

    #[test]
    fn decisions_posts_alpha_envelope() {
        let body = r#"{"answers":{"is_bug":{"type":"noul","noul":0.96}},"usage":{"cost":0.00001,"input_tokens":10,"output_tokens":2}}"#;
        let (url, handle) = serve_once(200, "application/json", body);
        let p = provider(url);
        let answers = p
            .decisions(
                "typesafe/jev-1.13",
                json!({"ticket": "checkout quebra ao pagar"}),
                json!({"is_bug": {"type": "noul", "instructions": "É um bug?", "criteria": {"true": "quebrou", "false": "pergunta"}}}),
            )
            .unwrap();
        assert_eq!(answers["answers"]["is_bug"]["noul"].as_f64().unwrap(), 0.96);
        let sent = handle.join().unwrap();
        assert!(sent.contains("/api/alpha/decisions"), "{sent}");
        assert!(sent.contains("typesafe/jev-1.13"), "{sent}");
    }

    #[test]
    fn payment_required_maps_to_quota() {
        let (url, _h) = serve_once(
            402,
            "application/json",
            r#"{"error":{"message":"Insufficient credits"}}"#,
        );
        let p = provider(url);
        let err = p
            .embeddings("openai/text-embedding-3-small", &["x".into()])
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Quota);
        assert!(!err.retryable());
    }
}

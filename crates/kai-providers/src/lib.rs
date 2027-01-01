//! Canonical provider IR, adapters and rule-based routing.
//!
//! The agent core never sees a provider's JSON: adapters translate in both
//! directions and report failures as classes the core can act on.

pub mod anthropic;
pub mod b64;
pub mod mock;
pub mod openai;
pub mod openrouter;
pub mod presets;

use kai_protocol::ToolSpec;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, Read};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
    },
    Thinking {
        text: String,
    },
    ToolCall {
        id: String,
        name: String,
        args: Value,
    },
    ToolResult {
        tool_call_id: String,
        name: String,
        content: String,
        is_error: bool,
    },
    /// An image, referenced by URL or carried inline as base64.
    /// `media_type` is the MIME type (e.g. `image/png`); `detail` is an
    /// optional provider hint such as `low`/`high`/`auto`.
    Image {
        url: Option<String>,
        media_type: Option<String>,
        data_b64: Option<String>,
        detail: Option<String>,
    },
    /// Audio input. `format` is the container hint providers expect
    /// (`mp3`, `wav`, `ogg`, `flac`, `webm`, `mp4`).
    Audio {
        data_b64: String,
        format: String,
    },
}

impl Block {
    pub fn text(text: impl Into<String>) -> Self {
        Block::Text { text: text.into() }
    }
    pub fn thinking(text: impl Into<String>) -> Self {
        Block::Thinking { text: text.into() }
    }
    pub fn tool_call(name: impl Into<String>, id: impl Into<String>, args: Value) -> Self {
        Block::ToolCall {
            id: id.into(),
            name: name.into(),
            args,
        }
    }
    pub fn tool_result(
        name: impl Into<String>,
        id: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Block::ToolResult {
            tool_call_id: id.into(),
            name: name.into(),
            content: content.into(),
            is_error,
        }
    }
    pub fn image_url(url: impl Into<String>) -> Self {
        Block::Image {
            url: Some(url.into()),
            media_type: None,
            data_b64: None,
            detail: None,
        }
    }
    pub fn image_b64(media_type: impl Into<String>, data_b64: impl Into<String>) -> Self {
        Block::Image {
            url: None,
            media_type: Some(media_type.into()),
            data_b64: Some(data_b64.into()),
            detail: None,
        }
    }
    pub fn audio(data_b64: impl Into<String>, format: impl Into<String>) -> Self {
        Block::Audio {
            data_b64: data_b64.into(),
            format: format.into(),
        }
    }
    pub fn is_image(&self) -> bool {
        matches!(self, Block::Image { .. })
    }
    pub fn is_audio(&self) -> bool {
        matches!(self, Block::Audio { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub blocks: Vec<Block>,
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            blocks: vec![Block::text(text)],
        }
    }
    pub fn assistant(blocks: Vec<Block>) -> Self {
        Self {
            role: Role::Assistant,
            blocks,
        }
    }
    pub fn tool(blocks: Vec<Block>) -> Self {
        Self {
            role: Role::Tool,
            blocks,
        }
    }
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text { text } => Some(text.clone()),
                Block::Thinking { text } => Some(format!("[thinking] {text}")),
                Block::Image { .. } => Some("[imagem]".to_string()),
                Block::Audio { .. } => Some("[áudio]".to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChatRequest {
    pub model: String,
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: u32,
    pub temperature: f32,
    /// Requested output modalities (OpenRouter: e.g. `["image", "text"]`).
    pub modalities: Vec<String>,
    /// OpenRouter image configuration passthrough (`aspect_ratio`, `size`, ...).
    pub image_config: Option<Value>,
    /// Reasoning effort hint (`low`/`medium`/`high`) where the endpoint accepts it.
    pub reasoning_effort: Option<String>,
    /// OpenRouter provider routing preferences (`provider` object) passthrough.
    pub provider_routing: Option<Value>,
    /// Structured-output `response_format` passthrough (e.g. JSON schema).
    pub response_format: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    TextDelta(String),
    ThinkingDelta(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    Stop,
    ToolCalls,
    Length,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub blocks: Vec<Block>,
    pub usage: Usage,
    pub stop: StopReason,
}

impl Completion {
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text { text } => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("")
    }

    pub fn tool_calls(&self) -> Vec<(String, String, Value)> {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::ToolCall { id, name, args } => {
                    Some((id.clone(), name.clone(), args.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Persistable transcript text for the turn store.
    pub fn transcript_text(&self) -> String {
        let text = self.text();
        let calls = self.tool_calls();
        if calls.is_empty() {
            return text;
        }
        let mut out = text;
        for (_, name, args) in calls {
            out.push_str(&format!("\n[tool_call] {name} {args}"));
        }
        for b in &self.blocks {
            match b {
                Block::Image { url: Some(u), .. } => {
                    out.push_str(&format!("\n[imagem gerada] {u}"))
                }
                Block::Image { .. } => out.push_str("\n[imagem gerada]"),
                _ => {}
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Transport,
    Timeout,
    RateLimit,
    Auth,
    BadRequest,
    Server,
    /// 402 — insufficient credits / quota exhausted (not retryable).
    Quota,
    /// 404 — model or endpoint not found (not retryable).
    NotFound,
    /// Capability not offered by this provider/model.
    Unsupported,
}

#[derive(Debug, thiserror::Error)]
#[error("{kind:?}: {message}")]
pub struct ProviderError {
    pub kind: ErrorKind,
    pub message: String,
}

impl ProviderError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// Whether moving to the next route target can plausibly help.
    pub fn retryable(&self) -> bool {
        matches!(
            self.kind,
            ErrorKind::Transport | ErrorKind::Timeout | ErrorKind::RateLimit | ErrorKind::Server
        )
    }
}

/// Everything a model (or endpoint) declares it can do. Used by the router
/// to keep multimodal turns away from text-only models.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelCaps {
    #[serde(default)]
    pub input: Vec<String>,
    #[serde(default)]
    pub output: Vec<String>,
    #[serde(default)]
    pub params: Vec<String>,
}

impl ModelCaps {
    pub fn supports_input(&self, modality: &str) -> bool {
        self.input.iter().any(|m| m == modality)
    }
    pub fn supports_output(&self, modality: &str) -> bool {
        self.output.iter().any(|m| m == modality)
    }
    pub fn supports_param(&self, param: &str) -> bool {
        self.params.iter().any(|p| p == param)
    }
}

/// One catalogue entry, normalized from whatever shape a provider returns.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub context_length: u64,
    #[serde(default)]
    pub input_modalities: Vec<String>,
    #[serde(default)]
    pub output_modalities: Vec<String>,
    #[serde(default)]
    pub supported_parameters: Vec<String>,
    /// Per-token prices in USD (0 = unknown).
    #[serde(default)]
    pub price_prompt: f64,
    #[serde(default)]
    pub price_completion: f64,
}

impl ModelInfo {
    pub fn is_free(&self) -> bool {
        self.id.ends_with(":free")
    }
    pub fn caps(&self) -> ModelCaps {
        ModelCaps {
            input: self.input_modalities.clone(),
            output: self.output_modalities.clone(),
            params: self.supported_parameters.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageRequest {
    pub prompt: String,
    pub model: String,
    pub n: u32,
    pub aspect_ratio: Option<String>,
    pub resolution: Option<String>,
    pub size: Option<String>,
    pub quality: Option<String>,
    pub output_format: Option<String>,
    pub seed: Option<i64>,
    /// Image-to-image references: URLs or `data:` URIs.
    pub input_references: Vec<String>,
}

impl Default for ImageRequest {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            model: String::new(),
            n: 1,
            aspect_ratio: None,
            resolution: None,
            size: None,
            quality: None,
            output_format: None,
            seed: None,
            input_references: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedImage {
    pub media_type: String,
    pub url: Option<String>,
    pub b64_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TtsRequest {
    pub input: String,
    pub model: String,
    pub voice: String,
    /// `mp3` (default), `wav` or `pcm` on OpenRouter; others may vary.
    pub format: String,
    pub speed: Option<f32>,
    pub instructions: Option<String>,
}

impl Default for TtsRequest {
    fn default() -> Self {
        Self {
            input: String::new(),
            model: String::new(),
            voice: String::new(),
            format: "mp3".into(),
            speed: None,
            instructions: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transcription {
    pub text: String,
    pub language: Option<String>,
    pub duration: Option<f64>,
    pub segments: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RerankHit {
    pub index: usize,
    pub score: f64,
}

/// How a provider authenticates HTTP requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStyle {
    /// `Authorization: Bearer <key>`
    Bearer,
    /// `<header>: <key>` (e.g. Anthropic `x-api-key`)
    Header(String),
    /// No credential (local servers).
    None,
}

impl AuthStyle {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().as_str() {
            "bearer" | "token" => Some(AuthStyle::Bearer),
            "api_key" | "api-key" | "x-api-key" | "header" => {
                Some(AuthStyle::Header("x-api-key".into()))
            }
            "none" | "anonymous" => Some(AuthStyle::None),
            other if other.starts_with("header:") => {
                Some(AuthStyle::Header(other[7..].trim().to_string()))
            }
            _ => None,
        }
    }
}

/// Build an `AuthStyle` for a provider, allowing the config to override the
/// preset default.
pub fn auth_style(explicit: Option<&str>, hint: presets::AuthHint) -> AuthStyle {
    if let Some(raw) = explicit {
        if let Some(style) = AuthStyle::parse(raw) {
            return style;
        }
    }
    match hint {
        presets::AuthHint::Bearer => AuthStyle::Bearer,
        presets::AuthHint::ApiKey => AuthStyle::Header("x-api-key".into()),
        presets::AuthHint::None => AuthStyle::None,
    }
}

pub fn unsupported(what: &str, provider: &str) -> ProviderError {
    ProviderError::new(
        ErrorKind::Unsupported,
        format!("{what} não suportado pelo provedor '{provider}'"),
    )
}

pub trait Provider: Send + Sync {
    fn name(&self) -> &str;
    fn kind(&self) -> &'static str;
    /// Whether the chat endpoint can be used without external network traffic.
    fn is_local(&self) -> bool {
        false
    }
    fn chat(
        &self,
        req: &ChatRequest,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<Completion, ProviderError>;

    /// Declared capabilities for a model, when the provider can know them.
    /// `None` means "unknown" (the router then trusts the configuration).
    fn capabilities(&self, _model: &str) -> Option<ModelCaps> {
        None
    }

    fn list_models(
        &self,
        _modality: Option<&str>,
        _query: Option<&str>,
    ) -> Result<Vec<ModelInfo>, ProviderError> {
        Err(unsupported("listagem de modelos", self.name()))
    }

    fn embeddings(&self, _model: &str, _inputs: &[String]) -> Result<Vec<Vec<f32>>, ProviderError> {
        Err(unsupported("embeddings", self.name()))
    }

    fn generate_image(&self, _req: &ImageRequest) -> Result<Vec<GeneratedImage>, ProviderError> {
        Err(unsupported("geração de imagem", self.name()))
    }

    fn text_to_speech(&self, _req: &TtsRequest) -> Result<Vec<u8>, ProviderError> {
        Err(unsupported("TTS", self.name()))
    }

    fn transcribe(
        &self,
        _model: &str,
        _audio_b64: &str,
        _format: &str,
        _language: Option<&str>,
        _verbose: bool,
    ) -> Result<Transcription, ProviderError> {
        Err(unsupported("transcrição", self.name()))
    }

    fn rerank(
        &self,
        _model: &str,
        _query: &str,
        _documents: &[String],
        _top_n: usize,
    ) -> Result<Vec<RerankHit>, ProviderError> {
        Err(unsupported("rerank", self.name()))
    }

    /// OpenRouter Alpha Decisions: typed questions over `state`, raw answers back.
    fn decisions(
        &self,
        _model: &str,
        _state: Value,
        _questions: Value,
    ) -> Result<Value, ProviderError> {
        Err(unsupported("decisions", self.name()))
    }

    /// Non-chat operations this adapter implements: any of
    /// `embeddings`, `tts`, `transcribe`, `image`, `rerank`, `decisions`.
    /// Used to resolve a sensible default provider for media calls without
    /// making probe requests.
    fn operations(&self) -> &'static [&'static str] {
        &[]
    }
}

/// Níveis de esforço de raciocínio aceitos pelo OpenRouter. O modelo de
/// decisão escolhe um deles; o valor vira `reasoning.effort` no chat.
pub const REASONING_EFFORTS: &[&str] =
    &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Normaliza um nível de esforço; devolve `None` para valor desconhecido.
pub fn normalize_reasoning_effort(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    REASONING_EFFORTS.contains(&value.as_str()).then_some(value)
}

/// One named routing destination the decision model can choose.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DecisionRoute {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub chain: Vec<RouteTarget>,
    /// Optional static guards: the route only participates when the turn
    /// matches all of them.
    #[serde(default)]
    pub task_type: Option<String>,
    #[serde(default)]
    pub only_local: Option<bool>,
    #[serde(default)]
    pub needs_tools: Option<bool>,
    #[serde(default)]
    pub needs_vision: Option<bool>,
    #[serde(default)]
    pub needs_audio_input: Option<bool>,
    #[serde(default)]
    pub needs_image_output: Option<bool>,
    /// Reasoning effort applied when this route is chosen, unless the
    /// decision model picked a specific effort.
    #[serde(default)]
    pub effort: Option<String>,
}

/// A decision-model router: ask a Decisions-capable model to pick one of the
/// configured routes, then use that route's chain. Always falls back to the
/// deterministic rules when disabled, unavailable, low-confidence or broken.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DecisionRouter {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub instructions: String,
    /// Níveis de esforço oferecidos ao modelo de decisão. Vazio desliga a
    /// pergunta de esforço (compatível com configs antigas).
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
    #[serde(default)]
    pub effort_instructions: String,
    /// Minimum confidence (0..1) to accept the model's choice.
    #[serde(default = "default_min_confidence")]
    pub min_confidence: f64,
    /// Cache identical (prompt, modality flags) decisions for this many seconds.
    #[serde(default = "default_cache_secs")]
    pub cache_secs: u64,
    #[serde(default)]
    pub routes: Vec<DecisionRoute>,
    /// Route used when the model's answer is unusable but this route is eligible.
    #[serde(default)]
    pub fallback_route: Option<String>,
}

fn default_min_confidence() -> f64 {
    0.0
}

fn default_cache_secs() -> u64 {
    300
}

impl Default for DecisionRouter {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: String::new(),
            model: String::new(),
            instructions: String::new(),
            efforts: Vec::new(),
            default_effort: None,
            effort_instructions: String::new(),
            min_confidence: 0.0,
            cache_secs: 300,
            routes: Vec::new(),
            fallback_route: None,
        }
    }
}

/// Result of routing a turn, with the evidence that produced it. The evidence
/// is shown to the user and stored with the run (never the full prompt).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RouteOutcome {
    pub chain: Vec<RouteTarget>,
    /// Chosen route name, or `rules` when the deterministic router decided.
    pub route: String,
    /// `decision` | `guards` | `rules` | `fallback` | `cache`
    pub source: String,
    pub confidence: f64,
    /// Effort chosen by the decision model (or route/default when it did not
    /// answer the effort question). Sent as `reasoning.effort` to the chat.
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub detail: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RouteTarget {
    pub provider: String,
    pub model: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RouteRule {
    #[serde(default)]
    pub task_type: Option<String>,
    #[serde(default)]
    pub needs_tools: Option<bool>,
    #[serde(default)]
    pub chain: Vec<RouteTarget>,
}

#[derive(Debug, Clone, Default)]
pub struct Router {
    pub default_chain: Vec<RouteTarget>,
    pub local_chain: Vec<RouteTarget>,
    pub rules: Vec<RouteRule>,
}

#[derive(Debug, Clone, Default)]
pub struct RunMeta {
    pub task_type: Option<String>,
    pub local_only: bool,
    pub needs_tools: bool,
    /// The turn carries image input (attachment or tool argument).
    pub needs_vision: bool,
    /// The turn carries audio input.
    pub needs_audio_input: bool,
    /// The turn wants image output (e.g. image-generation model).
    pub needs_image_output: bool,
}

impl Router {
    pub fn route(&self, meta: &RunMeta) -> Vec<RouteTarget> {
        if meta.local_only {
            if !self.local_chain.is_empty() {
                return self.local_chain.clone();
            }
            // Fail closed: never send a local-only run to a cloud provider.
            return vec![];
        }
        for rule in &self.rules {
            let task_ok = rule
                .task_type
                .as_ref()
                .map(|t| Some(t) == meta.task_type.as_ref())
                .unwrap_or(true);
            let tools_ok = rule
                .needs_tools
                .map(|n| n == meta.needs_tools)
                .unwrap_or(true);
            if task_ok && tools_ok && !rule.chain.is_empty() {
                return rule.chain.clone();
            }
        }
        self.default_chain.clone()
    }
}

pub struct Registry {
    providers: HashMap<String, Arc<dyn Provider>>,
    pub router: Router,
    pub decision: DecisionRouter,
    decision_cache: std::sync::Mutex<HashMap<String, (std::time::Instant, RouteOutcome)>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Registry {
    pub fn new() -> Self {
        Self {
            providers: HashMap::new(),
            router: Router::default(),
            decision: DecisionRouter::default(),
            decision_cache: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub fn add(&mut self, provider: Arc<dyn Provider>) {
        self.providers.insert(provider.name().to_string(), provider);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Provider>> {
        self.providers.get(name).cloned()
    }

    /// Route, then drop targets whose *declared* capabilities cannot serve the
    /// modalities this run needs. Unknown capabilities (None) are trusted;
    /// known-and-incapable targets are removed. If filtering empties the
    /// chain, the caller fails closed instead of silently downgrading.
    pub fn route_filtered(&self, meta: &RunMeta) -> Vec<RouteTarget> {
        self.filter_caps(self.router.route(meta), meta)
    }

    fn route_eligible(&self, route: &DecisionRoute, meta: &RunMeta) -> bool {
        let check = |want: Option<bool>, have: bool| want.map(|w| w == have).unwrap_or(true);
        if route.task_type.is_some() && route.task_type != meta.task_type {
            return false;
        }
        if !check(route.only_local, meta.local_only) {
            return false;
        }
        if !check(route.needs_vision, meta.needs_vision)
            || !check(route.needs_audio_input, meta.needs_audio_input)
            || !check(route.needs_image_output, meta.needs_image_output)
        {
            return false;
        }
        // needs_tools is the one guard where "no preference" means "any".
        route
            .needs_tools
            .map(|w| w == meta.needs_tools)
            .unwrap_or(true)
    }

    fn filter_caps(&self, chain: Vec<RouteTarget>, meta: &RunMeta) -> Vec<RouteTarget> {
        chain
            .into_iter()
            .filter(|t| {
                let Some(provider) = self.providers.get(&t.provider) else {
                    return false;
                };
                if meta.local_only && !provider.is_local() {
                    return false;
                }
                let Some(caps) = provider.capabilities(&t.model) else {
                    return true;
                };
                (!meta.needs_vision || caps.supports_input("image"))
                    && (!meta.needs_audio_input || caps.supports_input("audio"))
                    && (!meta.needs_image_output || caps.supports_output("image"))
            })
            .collect()
    }

    /// Route a turn. Uses the decision model when configured and usable;
    /// otherwise the deterministic rule router. Never fails the run: routing
    /// always yields either a chain or an explicit empty chain (fail closed).
    pub fn route_turn(&self, meta: &RunMeta, prompt: &str) -> RouteOutcome {
        self.plan_turn(meta, Some(prompt)).0
    }

    /// Resolve deterministic guards without calling a classifier or reading its cache.
    pub fn preflight(&self, meta: &RunMeta) -> (RouteOutcome, Option<RouteTarget>) {
        self.plan_turn(meta, None)
    }

    fn plan_turn(
        &self,
        meta: &RunMeta,
        prompt: Option<&str>,
    ) -> (RouteOutcome, Option<RouteTarget>) {
        let no_classifier = |route| (route, None);
        let rules_chain = self.route_filtered(meta);
        let d = &self.decision;
        if meta.local_only {
            let reason = if rules_chain.is_empty() {
                "modo somente local indisponível: nenhum provedor local compatível configurado"
            } else {
                "modo somente local: cadeia local aplicada sem classificador"
            };
            return no_classifier(self.rules_fallback(meta, reason));
        }
        if !d.enabled || d.routes.is_empty() {
            return no_classifier(self.rules_fallback(meta, "roteamento por regras"));
        }
        let eligible: Vec<&DecisionRoute> = d
            .routes
            .iter()
            .filter(|r| self.route_eligible(r, meta))
            .collect();
        if eligible.len() == 1 {
            let r = eligible[0];
            let chain = if r.chain.is_empty() {
                rules_chain.clone()
            } else {
                self.filter_caps(r.chain.clone(), meta)
            };
            let reason = if chain.is_empty() {
                format!("rota '{}' sem destino compatível com o turno", r.name)
            } else {
                "apenas uma rota elegível".to_string()
            };
            return no_classifier(RouteOutcome {
                chain,
                route: r.name.clone(),
                source: "guards".into(),
                confidence: 1.0,
                effort: self.effort_for(Some(r)),
                detail: serde_json::json!({"reason": reason, "eligible": [r.name]}),
            });
        }
        if eligible.is_empty() {
            return no_classifier(RouteOutcome {
                chain: rules_chain,
                route: "rules".into(),
                source: "rules".into(),
                confidence: 0.0,
                effort: self.decision_effort(),
                detail: serde_json::json!({"reason": "nenhuma rota elegível para o turno"}),
            });
        }

        let provider_name = if d.provider.is_empty() {
            match self.first_supporting("decisions") {
                Some(p) => p,
                None => {
                    return no_classifier(self.rules_fallback(meta, "sem provedor de decisions"))
                }
            }
        } else {
            d.provider.clone()
        };
        let Some(provider) = self.providers.get(&provider_name) else {
            return no_classifier(
                self.rules_fallback(meta, &format!("provedor '{provider_name}' não configurado")),
            );
        };
        if !provider.operations().contains(&"decisions") {
            return no_classifier(self.rules_fallback(
                meta,
                &format!("provedor '{provider_name}' não implementa decisions"),
            ));
        }
        let Some(prompt) = prompt else {
            let reason = if self.route_filtered(meta).is_empty() {
                "simulação remota: classificador configurado e nenhuma rota determinística compatível"
            } else {
                "a simulação pode consultar um classificador"
            };
            return (
                self.rules_fallback(meta, reason),
                Some(RouteTarget {
                    provider: provider_name,
                    model: d.model.clone(),
                }),
            );
        };
        no_classifier(self.classify(meta, prompt, rules_chain, eligible, provider_name, provider))
    }

    fn classify(
        &self,
        meta: &RunMeta,
        prompt: &str,
        rules_chain: Vec<RouteTarget>,
        eligible: Vec<&DecisionRoute>,
        provider_name: String,
        provider: &Arc<dyn Provider>,
    ) -> RouteOutcome {
        let d = &self.decision;

        // Cache: the same prompt/guards are extremely likely to route the same.
        let cache_key = decision_cache_key(meta, prompt, &provider_name, &d.routes);
        if d.cache_secs > 0 {
            let cache = self.decision_cache.lock().unwrap();
            if let Some((at, outcome)) = cache.get(&cache_key) {
                if at.elapsed() < std::time::Duration::from_secs(d.cache_secs) {
                    let mut cached = outcome.clone();
                    cached.source = "cache".into();
                    return cached;
                }
            }
        }

        let mut criteria = serde_json::Map::new();
        for r in &eligible {
            criteria.insert(
                r.name.clone(),
                serde_json::json!(if r.description.is_empty() {
                    &r.name
                } else {
                    &r.description
                }),
            );
        }
        let instructions = if d.instructions.is_empty() {
            "Escolha a rota que melhor descreve a tarefa do usuário. Use apenas as rotas oferecidas."
        } else {
            &d.instructions
        };
        let questions = {
            let mut q = serde_json::json!({
                "route": {
                    "type": "choice",
                    "instructions": instructions,
                    "criteria": Value::Object(criteria),
                }
            });
            if !d.efforts.is_empty() {
                let criteria: serde_json::Map<String, Value> = d
                    .efforts
                    .iter()
                    .map(|effort| (effort.clone(), Value::String(effort_hint(effort).into())))
                    .collect();
                let effort_instructions = if d.effort_instructions.is_empty() {
                    "Escolha o esforço de raciocínio adequado para a tarefa. Use apenas os níveis oferecidos."
                } else {
                    &d.effort_instructions
                };
                q["effort"] = serde_json::json!({
                    "type": "choice",
                    "instructions": effort_instructions,
                    "criteria": Value::Object(criteria),
                });
            }
            q
        };
        let state = serde_json::json!({
            "task": truncate_chars(prompt, 4000),
            "needs_tools": meta.needs_tools,
            "needs_vision": meta.needs_vision,
            "needs_audio_input": meta.needs_audio_input,
            "needs_image_output": meta.needs_image_output,
            "local_only": meta.local_only,
            "task_type": meta.task_type,
        });
        let started = std::time::Instant::now();
        let answer = match provider.decisions(&d.model, state, questions) {
            Ok(v) => v,
            Err(e) => {
                return self.rules_fallback(
                    meta,
                    &format!("decisão falhou [{:?}]: {}", e.kind, e.message),
                );
            }
        };
        let _ = started;

        let choice = answer
            .pointer("/answers/route/choice")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();
        let confidence = answer
            .pointer("/answers/route/confidence")
            .or_else(|| {
                answer
                    .pointer("/answers/route/probabilities")
                    .and_then(|p| p.get(&choice))
            })
            .and_then(|c| c.as_f64())
            .unwrap_or(0.0);
        let probabilities = answer
            .pointer("/answers/route/probabilities")
            .cloned()
            .unwrap_or(Value::Null);
        let effort = answer
            .pointer("/answers/effort/choice")
            .and_then(|c| c.as_str())
            .and_then(normalize_reasoning_effort)
            .filter(|picked| {
                d.efforts.iter().any(|allowed| {
                    normalize_reasoning_effort(allowed).as_deref() == Some(picked.as_str())
                })
            });
        let detail = serde_json::json!({
            "provider": provider_name,
            "model": d.model,
            "eligible": eligible.iter().map(|r| r.name.clone()).collect::<Vec<_>>(),
            "probabilities": probabilities,
            "effort": effort,
        });

        let chosen = eligible.iter().find(|r| r.name == choice).copied();
        let Some(chosen) = chosen else {
            if let Some(fb) = d
                .fallback_route
                .as_ref()
                .and_then(|n| eligible.iter().find(|r| &r.name == n))
            {
                let chain = if fb.chain.is_empty() {
                    rules_chain
                } else {
                    self.filter_caps(fb.chain.clone(), meta)
                };
                return RouteOutcome {
                    chain,
                    route: fb.name.clone(),
                    source: "fallback".into(),
                    confidence,
                    effort: effort.clone().or_else(|| self.effort_for(Some(fb))),
                    detail,
                };
            }
            return self.rules_fallback(meta, &format!("resposta de decisão inválida: '{choice}'"));
        };
        if confidence < d.min_confidence {
            return RouteOutcome {
                chain: rules_chain,
                route: "rules".into(),
                source: "rules".into(),
                confidence,
                effort: effort.clone().or_else(|| self.effort_for(Some(chosen))),
                detail: serde_json::json!({
                    "reason": format!("confiança {confidence:.2} abaixo do mínimo {:.2}", d.min_confidence),
                    "decision": detail,
                }),
            };
        }
        let chain = if chosen.chain.is_empty() {
            rules_chain
        } else {
            self.filter_caps(chosen.chain.clone(), meta)
        };
        if chain.is_empty() {
            return RouteOutcome {
                chain,
                route: chosen.name.clone(),
                source: "decision".into(),
                confidence,
                effort: effort.clone().or_else(|| self.effort_for(Some(chosen))),
                detail: serde_json::json!({
                    "reason": format!("rota '{}' sem destino compatível com o turno", chosen.name),
                    "decision": detail,
                }),
            };
        }
        let outcome = RouteOutcome {
            chain,
            route: chosen.name.clone(),
            source: "decision".into(),
            confidence,
            effort: effort.or_else(|| self.effort_for(Some(chosen))),
            detail,
        };
        if d.cache_secs > 0 {
            self.decision_cache
                .lock()
                .unwrap()
                .insert(cache_key, (std::time::Instant::now(), outcome.clone()));
        }
        outcome
    }

    fn decision_effort(&self) -> Option<String> {
        if !self.decision.enabled || self.decision.efforts.is_empty() {
            return None;
        }
        self.decision
            .default_effort
            .as_deref()
            .and_then(normalize_reasoning_effort)
    }

    fn effort_for(&self, route: Option<&DecisionRoute>) -> Option<String> {
        route
            .and_then(|r| r.effort.as_deref())
            .and_then(normalize_reasoning_effort)
            .or_else(|| self.decision_effort())
    }

    fn rules_fallback(&self, meta: &RunMeta, reason: &str) -> RouteOutcome {
        RouteOutcome {
            chain: self.route_filtered(meta),
            route: "rules".into(),
            source: "rules".into(),
            confidence: 0.0,
            effort: self.decision_effort(),
            detail: serde_json::json!({"reason": reason}),
        }
    }

    /// First provider (by name order) that declares support for a capability
    /// operation — used to resolve media defaults. Falls back to any provider
    /// when nothing declares capabilities.
    pub fn first_supporting(&self, operation: &str) -> Option<String> {
        let mut names: Vec<String> = self.providers.keys().cloned().collect();
        names.sort();
        for n in &names {
            if let Some(p) = self.providers.get(n) {
                if p.operations().contains(&operation) {
                    return Some(n.clone());
                }
            }
        }
        names.into_iter().next()
    }

    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.providers.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn info(&self) -> Vec<Value> {
        let mut out: Vec<Value> = self
            .providers
            .values()
            .map(|p| serde_json::json!({"name": p.name(), "kind": p.kind()}))
            .collect();
        out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        out
    }
}

/// Mesma estimativa de kai-tokens: quatro bytes por token, arredondando para cima.
pub fn estimate_tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(4)
}

fn usage_or_estimate(
    req: &ChatRequest,
    blocks: &[Block],
    input: Option<u64>,
    output: Option<u64>,
) -> Usage {
    Usage {
        input: input.unwrap_or_else(|| estimate_request(req)),
        output: output.unwrap_or_else(|| {
            blocks
                .iter()
                .map(|block| match block {
                    Block::Text { text } | Block::Thinking { text } => estimate_tokens(text),
                    Block::ToolCall { args, .. } => estimate_tokens(&args.to_string()),
                    _ => 0,
                })
                .sum()
        }),
    }
}

pub fn estimate_request(req: &ChatRequest) -> u64 {
    let mut n = estimate_tokens(&req.system);
    for m in &req.messages {
        n += estimate_tokens(&m.text());
        for b in &m.blocks {
            // Message::text() omite estes dois blocos de propósito.
            match b {
                Block::ToolCall { args, .. } => n += estimate_tokens(&args.to_string()),
                Block::ToolResult { content, .. } => n += estimate_tokens(content),
                _ => {}
            }
        }
    }
    for t in &req.tools {
        n += estimate_tokens(&t.name)
            + estimate_tokens(&t.description)
            + estimate_tokens(&t.schema.to_string());
    }
    n
}

pub fn map_ureq_error(e: ureq::Error) -> ProviderError {
    match e {
        ureq::Error::Status(code, resp) => {
            let mut body = String::new();
            use std::io::Read;
            let _ = resp.into_reader().take(2048).read_to_string(&mut body);
            let kind = match code {
                401 | 403 => ErrorKind::Auth,
                402 => ErrorKind::Quota,
                404 => ErrorKind::NotFound,
                429 => ErrorKind::RateLimit,
                529 => ErrorKind::RateLimit,
                400..=499 => ErrorKind::BadRequest,
                _ => ErrorKind::Server,
            };
            ProviderError::new(kind, format!("HTTP {code}: {body}"))
        }
        ureq::Error::Transport(t) => ProviderError::new(ErrorKind::Transport, t.to_string()),
    }
}

/// Teto de uma resposta JSON de provedor (issue #15): o mesmo dos caminhos
/// não-streaming que já usavam `take(16 MiB)`.
pub(crate) const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
/// Teto do total de um stream SSE: um upstream que goteja para sempre não
/// pode segurar o daemon indefinidamente.
pub(crate) const MAX_SSE_STREAM_BYTES: u64 = 64 * 1024 * 1024;
/// Teto de uma linha SSE, incluindo o terminador `\n`.
pub(crate) const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;

/// Lê no máximo `max` bytes (+1 para detectar o estouro sem ler o resto).
/// Acima do teto, devolve `Transport` citando o limite — nunca o conteúdo.
pub(crate) fn read_limited<R: Read>(reader: R, max: u64) -> Result<Vec<u8>, ProviderError> {
    let mut buf = Vec::new();
    reader
        .take(max.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| ProviderError::new(ErrorKind::Transport, e.to_string()))?;
    if buf.len() as u64 > max {
        return Err(ProviderError::new(
            ErrorKind::Transport,
            format!("resposta do provedor excede o limite de {max} bytes"),
        ));
    }
    Ok(buf)
}

/// `read_limited` + parse JSON. Estouro do teto é `Transport` (de
/// `read_limited`); JSON inválido continua `Server`, como antes.
pub(crate) fn read_limited_json<R: Read>(reader: R, max: u64) -> Result<Value, ProviderError> {
    let bytes = read_limited(reader, max)?;
    serde_json::from_slice(&bytes).map_err(|e| ProviderError::new(ErrorKind::Server, e.to_string()))
}

/// Linhas de um stream SSE com tetos de linha e de total.
///
/// Equivale a `BufRead::lines` (terminador `\n` e `\r\n` removidos), mas
/// copia no máximo `max_line + 1` bytes de cada linha e `max_total + 1` do
/// stream: uma linha gigante falha sem nunca ser acumulada inteira, e um
/// corpo que goteja falha ao passar do total em vez de crescer sem fim.
pub(crate) struct SseLines<R: BufRead> {
    reader: R,
    total_read: u64,
    max_total: u64,
    max_line: usize,
    done: bool,
}

impl<R: BufRead> SseLines<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self::with_limits(reader, MAX_SSE_STREAM_BYTES, MAX_SSE_LINE_BYTES)
    }

    pub(crate) fn with_limits(reader: R, max_total: u64, max_line: usize) -> Self {
        Self {
            reader,
            total_read: 0,
            max_total,
            max_line,
            done: false,
        }
    }

    fn next_line_bytes(&mut self) -> Result<Option<Vec<u8>>, ProviderError> {
        if self.done {
            return Ok(None);
        }
        let mut line: Vec<u8> = Vec::new();
        loop {
            let mut eof = false;
            let (take_len, has_newline, chunk_len) = {
                let buf = match self.reader.fill_buf() {
                    Ok(buf) => buf,
                    Err(e) => {
                        self.done = true;
                        return Err(ProviderError::new(ErrorKind::Transport, e.to_string()));
                    }
                };
                if buf.is_empty() {
                    eof = true;
                    (0, false, 0)
                } else {
                    let newline = buf.iter().position(|&b| b == b'\n');
                    let chunk_len = newline.map_or(buf.len(), |p| p + 1);
                    // +1 de folga: para detectar o estouro basta ler um byte
                    // além do teto, nunca a linha inteira.
                    let line_budget = (self.max_line as u64)
                        .saturating_add(1)
                        .saturating_sub(line.len() as u64);
                    let total_budget = self
                        .max_total
                        .saturating_add(1)
                        .saturating_sub(self.total_read);
                    let allowed = line_budget.min(total_budget);
                    let take_len = (chunk_len as u64).min(allowed) as usize;
                    line.extend_from_slice(&buf[..take_len]);
                    (take_len, newline.is_some(), chunk_len)
                }
            };
            if eof {
                self.done = true;
                return Ok(if line.is_empty() { None } else { Some(line) });
            }
            self.reader.consume(take_len);
            self.total_read = self.total_read.saturating_add(take_len as u64);
            if line.len() > self.max_line {
                self.done = true;
                return Err(ProviderError::new(
                    ErrorKind::Transport,
                    format!("linha SSE excede o limite de {} bytes", self.max_line),
                ));
            }
            if self.total_read > self.max_total {
                self.done = true;
                return Err(ProviderError::new(
                    ErrorKind::Transport,
                    format!("stream SSE excede o limite de {} bytes", self.max_total),
                ));
            }
            if has_newline && take_len == chunk_len {
                return Ok(Some(line));
            }
            if take_len < chunk_len {
                // Orçamento esgotado no meio da linha; os checks acima já
                // disparam neste caso — isto só evita laço infinito.
                self.done = true;
                return Err(ProviderError::new(
                    ErrorKind::Transport,
                    format!("linha SSE excede o limite de {} bytes", self.max_line),
                ));
            }
            // Sem newline neste chunk: completar a linha no próximo fill_buf.
        }
    }
}

impl<R: BufRead> Iterator for SseLines<R> {
    type Item = Result<String, ProviderError>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.next_line_bytes() {
            Ok(Some(mut bytes)) => {
                if bytes.last() == Some(&b'\n') {
                    bytes.pop();
                    if bytes.last() == Some(&b'\r') {
                        bytes.pop();
                    }
                }
                let item = String::from_utf8(bytes)
                    .map_err(|e| ProviderError::new(ErrorKind::Transport, e.to_string()));
                if item.is_err() {
                    self.done = true;
                }
                Some(item)
            }
            Ok(None) => None,
            Err(e) => Some(Err(e)),
        }
    }
}

fn effort_hint(effort: &str) -> &'static str {
    match effort.trim().to_ascii_lowercase().as_str() {
        "none" => "sem raciocínio estendido; resposta direta",
        "minimal" => "raciocínio mínimo para tarefas triviais",
        "low" => "raciocínio curto para tarefas simples",
        "medium" => "equilíbrio entre profundidade e custo",
        "high" => "raciocínio profundo para tarefas complexas",
        "xhigh" => "raciocínio muito profundo, para problemas difíceis",
        "max" => "máximo esforço disponível, para o caso mais difícil",
        _ => "esforço de raciocínio",
    }
}

fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn decision_cache_key(
    meta: &RunMeta,
    prompt: &str,
    provider: &str,
    routes: &[DecisionRoute],
) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    prompt.hash(&mut h);
    meta.task_type.hash(&mut h);
    meta.local_only.hash(&mut h);
    meta.needs_tools.hash(&mut h);
    meta.needs_vision.hash(&mut h);
    meta.needs_audio_input.hash(&mut h);
    meta.needs_image_output.hash(&mut h);
    provider.hash(&mut h);
    for r in routes {
        r.name.hash(&mut h);
    }
    format!("{:x}", h.finish())
}

#[cfg(test)]
mod decision_routing_tests {
    use super::*;
    use crate::mock::MockProvider;
    use std::sync::Arc;

    fn registry(decision: DecisionRouter) -> Registry {
        let mut r = Registry::new();
        r.add(Arc::new(MockProvider::new("mock")) as Arc<dyn Provider>);
        r.router.default_chain = vec![RouteTarget {
            provider: "mock".into(),
            model: "mock".into(),
        }];
        r.decision = decision;
        r
    }

    fn route(name: &str, desc: &str, model: &str) -> DecisionRoute {
        DecisionRoute {
            name: name.into(),
            description: desc.into(),
            chain: vec![RouteTarget {
                provider: "mock".into(),
                model: model.into(),
            }],
            ..Default::default()
        }
    }

    fn router(routes: Vec<DecisionRoute>, min_confidence: f64) -> DecisionRouter {
        DecisionRouter {
            enabled: true,
            provider: "mock".into(),
            model: "mock-decision".into(),
            min_confidence,
            cache_secs: 300,
            routes,
            ..Default::default()
        }
    }

    #[test]
    fn disabled_decision_router_uses_rules() {
        let r = registry(DecisionRouter::default());
        let out = r.route_turn(&RunMeta::default(), "compilar código");
        assert_eq!(out.source, "rules");
        assert_eq!(out.chain[0].model, "mock");
    }

    struct Spy {
        hits: Arc<std::sync::atomic::AtomicUsize>,
        name: &'static str,
        local: bool,
    }

    impl Provider for Spy {
        fn name(&self) -> &str {
            self.name
        }
        fn kind(&self) -> &'static str {
            "spy"
        }
        fn is_local(&self) -> bool {
            self.local
        }
        fn chat(
            &self,
            _req: &ChatRequest,
            _on_event: &mut dyn FnMut(StreamEvent),
        ) -> Result<Completion, ProviderError> {
            self.hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(ProviderError::new(crate::ErrorKind::Transport, "spy"))
        }
        fn decisions(
            &self,
            _model: &str,
            _state: Value,
            _questions: Value,
        ) -> Result<Value, ProviderError> {
            self.hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(serde_json::json!({
                "answers": {
                    "route": {"choice": "coding", "confidence": 1.0},
                    "effort": {"choice": "high", "confidence": 0.9}
                }
            }))
        }
        fn operations(&self) -> &'static [&'static str] {
            &["decisions"]
        }
    }

    fn spy_registry(routes: Vec<DecisionRoute>) -> (Registry, Arc<std::sync::atomic::AtomicUsize>) {
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut r = Registry::new();
        r.add(Arc::new(MockProvider::new("mock")) as Arc<dyn Provider>);
        r.add(Arc::new(Spy {
            hits: hits.clone(),
            name: "spy",
            local: false,
        }) as Arc<dyn Provider>);
        r.router.default_chain = vec![RouteTarget {
            provider: "mock".into(),
            model: "mock".into(),
        }];
        r.router.local_chain = vec![RouteTarget {
            provider: "mock".into(),
            model: "mock".into(),
        }];
        let mut d = router(routes, 0.0);
        d.provider = "spy".into();
        r.decision = d;
        (r, hits)
    }

    #[test]
    fn local_only_never_consults_a_classifier() {
        for routes in [
            vec![route("coding", "código", "mock")],
            vec![
                route("coding", "código", "mock"),
                route("chat", "conversa", "mock"),
            ],
            vec![],
        ] {
            let (r, hits) = spy_registry(routes);
            let meta = RunMeta {
                local_only: true,
                needs_tools: true,
                ..Default::default()
            };
            let out = r.route_turn(&meta, "analise este trecho privado");
            assert_eq!(
                hits.load(std::sync::atomic::Ordering::SeqCst),
                0,
                "local-only never asks a classifier"
            );
            assert!(!out.chain.is_empty());
            assert!(out.chain.iter().all(|t| t.provider == "mock"));
            assert!(out.source != "decision" && out.source != "cache");
        }
    }

    #[test]
    fn local_only_without_a_local_chain_fails_closed() {
        let (mut r, hits) = spy_registry(vec![route("coding", "código", "mock")]);
        r.router.local_chain = vec![];
        let out = r.route_turn(
            &RunMeta {
                local_only: true,
                ..Default::default()
            },
            "oi",
        );
        assert!(out.chain.is_empty());
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(out.detail["reason"]
            .as_str()
            .unwrap()
            .contains("somente local"));

        // A local chain that points at an unknown provider also fails closed.
        r.router.local_chain = vec![RouteTarget {
            provider: "ghost".into(),
            model: "m".into(),
        }];
        let out = r.route_turn(
            &RunMeta {
                local_only: true,
                ..Default::default()
            },
            "oi",
        );
        assert!(out.chain.is_empty());
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn preflight_names_the_classifier_without_calling_it() {
        let (r, hits) = spy_registry(vec![
            route("coding", "código", "mock"),
            route("chat", "conversa", "mock"),
        ]);
        let (out, classifier) = r.preflight(&RunMeta::default());
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(
            classifier,
            Some(RouteTarget {
                provider: "spy".into(),
                model: "mock-decision".into()
            })
        );
        assert_eq!(out.chain[0].provider, "mock");

        // A single eligible route is decided by guards; no classifier is consulted.
        let (r, hits) = spy_registry(vec![route("coding", "código", "mock")]);
        let (out, classifier) = r.preflight(&RunMeta {
            needs_tools: true,
            ..Default::default()
        });
        assert_eq!(classifier, None);
        assert_eq!(out.source, "guards");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn local_only_keeps_subagent_routing_local() {
        // Agent.spawn reuses the parent's RunMeta; the registry must refuse to
        // fall back to a remote provider for the child.
        let (r, _) = spy_registry(vec![route("coding", "código", "mock")]);
        let child = RunMeta {
            local_only: true,
            needs_tools: true,
            ..Default::default()
        };
        assert_eq!(r.route_filtered(&child)[0].provider, "mock");
    }

    #[test]
    fn decision_model_picks_the_route_by_description() {
        let r = registry(router(
            vec![
                route("coding", "editar código, compilar e rodar testes", "mock"),
                route("image", "gerar ou analisar imagens e fotos", "mock-image"),
                route("chat", "conversa simples e perguntas gerais", "mock-vision"),
            ],
            0.0,
        ));
        let out = r.route_turn(
            &RunMeta::default(),
            "preciso compilar o código e rodar testes",
        );
        assert_eq!(out.route, "coding");
        assert_eq!(out.source, "decision", "{:?}", out.detail);
        let out = r.route_turn(&RunMeta::default(), "gere uma imagem de um gato");
        assert_eq!(out.route, "image");
        assert_eq!(out.chain[0].model, "mock-image");
    }

    #[test]
    fn confidence_below_threshold_falls_back_to_rules() {
        let r = registry(router(
            vec![
                route("coding", "código", "mock"),
                route("image", "imagens", "mock-image"),
            ],
            0.99,
        ));
        let out = r.route_turn(&RunMeta::default(), "compilar código");
        assert_eq!(out.source, "rules", "{:?}", out.detail);
        assert_eq!(
            out.chain[0].model, "mock",
            "regras valem quando o modelo hesita"
        );
    }

    #[test]
    fn guards_skip_the_model_call_entirely() {
        let mut image = route("image", "imagens", "mock-image");
        image.needs_image_output = Some(true);
        let coding = route("coding", "código", "mock");
        let r = registry(router(vec![image, coding.clone()], 0.0));
        // Text-only turn: only "coding" is eligible, so the single-route guard wins.
        let out = r.route_turn(
            &RunMeta {
                needs_tools: true,
                ..Default::default()
            },
            "oi",
        );
        assert_eq!(out.source, "guards");
        assert_eq!(out.route, "coding");
        assert_eq!(out.chain[0].model, "mock");
        assert!(out.detail["eligible"].as_array().unwrap().len() == 1);
        let _ = coding;
    }

    #[test]
    fn decision_is_cached_for_identical_prompts() {
        let r = registry(router(
            vec![
                route("coding", "código e testes", "mock"),
                route("chat", "conversa", "mock-vision"),
            ],
            0.0,
        ));
        let a = r.route_turn(&RunMeta::default(), "rodar testes do código");
        let b = r.route_turn(&RunMeta::default(), "rodar testes do código");
        assert_eq!(a.route, b.route);
        assert_eq!(b.source, "cache");
        let c = r.route_turn(&RunMeta::default(), "conversa fiada");
        assert_ne!(c.source, "cache");
    }

    #[test]
    fn static_capabilities_gate_vision_routes() {
        use crate::openai::OpenAiCompat;
        let mut text_only = OpenAiCompat::new("text", "http://127.0.0.1:9/v1", "", "m");
        text_only.static_models = vec![ModelInfo {
            id: "m".into(),
            input_modalities: vec!["text".into()],
            output_modalities: vec!["text".into()],
            ..Default::default()
        }];
        let mut vision = OpenAiCompat::new("vision", "http://127.0.0.1:9/v1", "", "v");
        vision.static_models = vec![ModelInfo {
            id: "v".into(),
            input_modalities: vec!["text".into(), "image".into()],
            output_modalities: vec!["text".into()],
            ..Default::default()
        }];
        let mut r = Registry::new();
        r.add(Arc::new(text_only));
        r.add(Arc::new(vision));
        r.router.default_chain = vec![
            RouteTarget {
                provider: "text".into(),
                model: "m".into(),
            },
            RouteTarget {
                provider: "vision".into(),
                model: "v".into(),
            },
        ];
        let text = r.route_filtered(&RunMeta {
            needs_tools: true,
            ..Default::default()
        });
        assert_eq!(text.len(), 2, "turno só-texto aceita os dois");
        let with_image = r.route_filtered(&RunMeta {
            needs_tools: true,
            needs_vision: true,
            ..Default::default()
        });
        assert_eq!(with_image.len(), 1, "{with_image:?}");
        assert_eq!(with_image[0].provider, "vision");
    }

    #[test]
    fn decision_model_picks_effort_and_route_effort_is_fallback() {
        let (mut r, _hits) = spy_registry(vec![
            route("coding", "código", "mock"),
            route("chat", "conversa", "mock"),
        ]);
        r.decision.efforts = vec!["low".into(), "high".into()];
        r.decision.default_effort = Some("low".into());
        let out = r.route_turn(
            &RunMeta {
                needs_tools: true,
                ..Default::default()
            },
            "compilar e testar",
        );
        assert_eq!(out.source, "decision");
        assert_eq!(out.effort.as_deref(), Some("high"), "{out:?}");
        assert_eq!(out.detail["effort"], "high");

        // Resposta de esforço fora da lista: herda o effort estático da rota.
        let mut routes = vec![
            route("coding", "código", "mock"),
            route("chat", "conversa", "mock"),
        ];
        routes[0].effort = Some("medium".into());
        let (mut r, _) = spy_registry(routes);
        r.decision.efforts = vec!["low".into()];
        r.decision.default_effort = Some("low".into());
        // O Spy devolve high; não está em efforts, então cai no effort da rota.
        let out = r.route_turn(&RunMeta::default(), "oi");
        assert_eq!(out.effort.as_deref(), Some("medium"), "{out:?}");
    }

    #[test]
    fn guards_and_rules_carry_effort_defaults() {
        let mut only = route("coding", "código", "mock");
        only.effort = Some("high".into());
        let mut d = router(vec![only], 0.0);
        d.efforts = vec!["low".into(), "high".into()];
        d.default_effort = Some("low".into());
        let r = registry(d);
        let out = r.route_turn(
            &RunMeta {
                needs_tools: true,
                ..Default::default()
            },
            "oi",
        );
        assert_eq!(out.source, "guards");
        assert_eq!(out.effort.as_deref(), Some("high"));

        let mut d = router(
            vec![
                route("coding", "código", "mock"),
                route("chat", "conversa", "mock"),
            ],
            0.0,
        );
        d.provider = "nao-existe".into();
        d.default_effort = Some("medium".into());
        d.efforts = vec!["medium".into()];
        let out = registry(d).route_turn(&RunMeta::default(), "oi");
        assert_eq!(out.source, "rules");
        assert_eq!(out.effort.as_deref(), Some("medium"));
    }

    #[test]
    fn empty_efforts_disables_default_effort_even_when_enabled() {
        let mut d = router(vec![route("coding", "código", "mock")], 0.0);
        d.default_effort = Some("high".into());
        d.efforts.clear();
        let out = registry(d).route_turn(&RunMeta::default(), "oi");
        assert_eq!(out.effort, None, "{out:?}");
    }

    #[test]
    fn disabled_decision_never_applies_default_effort() {
        let d = DecisionRouter {
            default_effort: Some("high".into()),
            ..Default::default()
        };
        let r = registry(d);
        let out = r.route_turn(&RunMeta::default(), "oi");
        assert_eq!(out.source, "rules");
        assert_eq!(out.effort, None);
    }

    #[test]
    fn missing_decision_provider_falls_back_instead_of_failing() {
        let mut d = router(
            vec![
                route("coding", "código", "mock"),
                route("chat", "conversa", "mock"),
            ],
            0.0,
        );
        d.provider = "nao-existe".into();
        let r = registry(d);
        let out = r.route_turn(&RunMeta::default(), "oi");
        assert_eq!(out.source, "rules");
        assert!(out.detail["reason"]
            .as_str()
            .unwrap()
            .contains("não configurado"));
    }
}

#[cfg(test)]
mod estimativa_tests {
    use super::*;

    #[test]
    fn segue_a_mesma_regra_de_bytes_do_kai_tokens() {
        for (text, expected) in [("", 0), ("a", 1), ("abcd", 1), ("ação", 2), ("🤖!", 2)] {
            assert_eq!(estimate_tokens(text), expected);
        }
    }

    #[test]
    fn inclui_argumentos_e_resultados_sem_alterar_o_texto_visivel() {
        let result = Message::tool(vec![Block::tool_result(
            "busca",
            "id",
            "ação".repeat(100),
            false,
        )]);
        assert_eq!(result.text(), "");
        let req = ChatRequest {
            messages: vec![
                Message::tool(vec![Block::tool_call(
                    "busca",
                    "id",
                    serde_json::json!({"x": 1}),
                )]),
                result,
            ],
            ..ChatRequest::default()
        };
        // 600 bytes de resultado e 7 de argumentos, arredondados por bloco.
        assert_eq!(estimate_request(&req), 150 + 2);
    }
}

#[cfg(test)]
mod leitura_limitada_tests {
    use super::*;
    use std::io::{BufReader, Cursor};
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn read_limited_no_limite_passa_e_acima_falha() {
        let no_limite = read_limited(Cursor::new(vec![b'x'; 64]), 64).unwrap();
        assert_eq!(no_limite.len(), 64);

        let err = read_limited(Cursor::new(vec![b'x'; 65]), 64).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Transport);
        assert!(err.message.contains("64"), "{}", err.message);
        assert!(!err.message.contains("xxxx"), "não ecoa o conteúdo");
    }

    #[test]
    fn read_limited_json_estouro_eh_transporte_e_json_ruim_eh_server() {
        let v = read_limited_json(Cursor::new(br#"{"ok":true}"#.to_vec()), 64).unwrap();
        assert_eq!(v["ok"], true);

        let err = read_limited_json(Cursor::new(vec![b'x'; 65]), 64).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Transport);

        let err = read_limited_json(Cursor::new(b"nao-json".to_vec()), 64).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Server);
    }

    /// `Read` fake que gera `a`s sem newline sob demanda, contando quantos
    /// bytes foram efetivamente puxados da fonte.
    struct GeradorSemNewline {
        restantes: u64,
        produzidos: Arc<AtomicU64>,
    }

    impl Read for GeradorSemNewline {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = (self.restantes.min(buf.len() as u64)) as usize;
            buf[..n].fill(b'a');
            self.restantes -= n as u64;
            self.produzidos.fetch_add(n as u64, Ordering::SeqCst);
            Ok(n)
        }
    }

    #[test]
    fn linha_sse_gigante_falha_sem_consumir_o_corpo_inteiro() {
        let produzidos = Arc::new(AtomicU64::new(0));
        let corpo = 8 * 1024 * 1024u64;
        let fake = GeradorSemNewline {
            restantes: corpo,
            produzidos: produzidos.clone(),
        };
        let mut lines = SseLines::new(BufReader::new(fake));
        let err = lines.next().unwrap().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Transport);
        assert!(
            err.message.contains(&MAX_SSE_LINE_BYTES.to_string()),
            "{}",
            err.message
        );
        // Só o teto (+ o buffer do BufReader) foi puxado da fonte — longe
        // dos 8 MiB do corpo fake: a linha nunca foi acumulada inteira.
        let puxados = produzidos.load(Ordering::SeqCst);
        assert!(
            puxados <= MAX_SSE_LINE_BYTES as u64 + 8192,
            "puxou {puxados} de {corpo}"
        );
        assert!(puxados < corpo);
        assert!(lines.next().is_none(), "após o erro o stream termina");
    }

    #[test]
    fn sse_linhas_normais_e_final_sem_newline_pagam_como_lines() {
        let body = Cursor::new(b"data: oi\r\n\r\ndata: tchau".to_vec());
        let lines: Vec<String> = SseLines::new(BufReader::new(body))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(lines, vec!["data: oi", "", "data: tchau"]);
    }

    #[test]
    fn sse_total_acima_do_teto_falha() {
        let body = Cursor::new(b"data: a\n".repeat(4));
        let mut lines = SseLines::with_limits(BufReader::new(body), 16, 1024);
        assert_eq!(lines.next().unwrap().unwrap(), "data: a");
        assert_eq!(lines.next().unwrap().unwrap(), "data: a");
        let err = lines.next().unwrap().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Transport);
        assert!(err.message.contains("16"), "{}", err.message);
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// One-shot HTTP server returning a fixed response, for adapter tests.
    pub fn serve_once(
        status: u16,
        content_type: &str,
        body: &str,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = body.to_string();
        let ct = content_type.to_string();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 1024];
            loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_headers_end(&buf) {
                    let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                    let len = head
                        .lines()
                        .find(|l| l.starts_with("content-length:"))
                        .and_then(|l| l.split(':').nth(1))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break;
                    }
                }
            }
            let request = String::from_utf8_lossy(&buf).to_string();
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            request
        });
        (format!("http://{addr}"), handle)
    }

    fn find_headers_end(buf: &[u8]) -> Option<usize> {
        buf.windows(4).position(|w| w == b"\r\n\r\n")
    }
}

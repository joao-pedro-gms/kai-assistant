use anyhow::{Context, Result};
use kai_policy::Rule;
use kai_providers::{RouteRule, RouteTarget};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub workspace: Option<String>,
    /// Pastas nomeadas (`kai project add`); ver ADR-0017.
    #[serde(default)]
    pub projects: Vec<ProjectCfg>,
    /// Nome do projeto ativo: quando casa com `projects`, ele define o
    /// workspace efetivo no lugar de `workspace`.
    #[serde(default)]
    pub active_project: Option<String>,
    pub daemon: DaemonCfg,
    pub providers: Vec<ProviderCfg>,
    pub routing: RoutingCfg,
    pub policy: PolicyCfg,
    pub limits: LimitsCfg,
    pub memory: MemoryCfg,
    pub media: MediaCfg,
    pub token_opt: TokenOptCfg,
    #[serde(default)]
    pub shell: ShellCfg,
    pub mcp: McpCfg,
    pub mcp_servers: Vec<McpServerCfg>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            workspace: None,
            projects: vec![],
            active_project: None,
            daemon: DaemonCfg::default(),
            providers: vec![ProviderCfg {
                name: "mock".into(),
                kind: "mock".into(),
                base_url: None,
                api_key: None,
                model: Some("mock".into()),
                include_usage: None,
                referer: None,
                title: None,
                routing: None,
                auth: None,
                headers: Default::default(),
                models: vec![],
            }],
            routing: RoutingCfg::default(),
            policy: PolicyCfg::default(),
            limits: LimitsCfg::default(),
            memory: MemoryCfg::default(),
            media: MediaCfg::default(),
            token_opt: TokenOptCfg::default(),
            shell: ShellCfg::default(),
            mcp: McpCfg::default(),
            mcp_servers: vec![],
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct DaemonCfg {
    pub approval_timeout_secs: u64,
    pub notify: bool,
    pub socket: Option<String>,
}

impl Default for DaemonCfg {
    fn default() -> Self {
        Self {
            approval_timeout_secs: 180,
            notify: true,
            socket: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProviderCfg {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub include_usage: Option<bool>,
    /// OpenRouter attribution header (HTTP-Referer), optional.
    #[serde(default)]
    pub referer: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// OpenRouter `provider` routing preferences.
    #[serde(default)]
    pub routing: Option<ProviderRoutingCfg>,
    /// `bearer` | `api_key` | `none` | `header:<name>`; overrides the preset.
    #[serde(default)]
    pub auth: Option<String>,
    /// Extra HTTP headers on every request (some plans require attribution).
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// Models declared manually (capabilities + catalogue when the gateway
    /// exposes none). Empty input/output default to text.
    #[serde(default)]
    pub models: Vec<ModelCfg>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ModelCfg {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub context: u64,
    #[serde(default)]
    pub input: Vec<String>,
    #[serde(default)]
    pub output: Vec<String>,
    #[serde(default)]
    pub params: Vec<String>,
    #[serde(default)]
    pub price_prompt: f64,
    #[serde(default)]
    pub price_completion: f64,
}

impl ProviderCfg {
    /// Where an Anthropic-protocol provider can list models, when the plan
    /// exposes it. Explicit `models` always win over this.
    pub fn models_url(&self) -> Option<String> {
        if !self.models.is_empty() {
            return None;
        }
        let base = self.base_url.clone().unwrap_or_default();
        if base.is_empty() {
            return None;
        }
        let base = base.trim_end_matches('/');
        Some(format!("{base}/v1/models"))
    }
}

impl ModelCfg {
    pub fn to_info(&self) -> kai_providers::ModelInfo {
        kai_providers::ModelInfo {
            id: self.id.clone(),
            name: if self.name.is_empty() {
                self.id.clone()
            } else {
                self.name.clone()
            },
            context_length: self.context,
            input_modalities: if self.input.is_empty() {
                vec!["text".into()]
            } else {
                self.input.clone()
            },
            output_modalities: if self.output.is_empty() {
                vec!["text".into()]
            } else {
                self.output.clone()
            },
            supported_parameters: self.params.clone(),
            price_prompt: self.price_prompt,
            price_completion: self.price_completion,
            price_in_per_1m: (self.price_prompt > 0.0)
                .then_some(self.price_prompt * 1_000_000.0),
            price_out_per_1m: (self.price_completion > 0.0)
                .then_some(self.price_completion * 1_000_000.0),
            intelligence_index: kai_providers::intelligence_index_for(&self.id),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProviderRoutingCfg {
    pub allow_fallbacks: Option<bool>,
    pub require_parameters: Option<bool>,
    pub data_collection: Option<String>,
    pub zdr: Option<bool>,
    pub sort: Option<String>,
    pub order: Vec<String>,
    pub only: Vec<String>,
    pub ignore: Vec<String>,
    pub quantizations: Vec<String>,
}

impl ProviderRoutingCfg {
    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        if let Some(v) = self.allow_fallbacks {
            obj.insert("allow_fallbacks".into(), serde_json::json!(v));
        }
        if let Some(v) = self.require_parameters {
            obj.insert("require_parameters".into(), serde_json::json!(v));
        }
        if let Some(v) = &self.data_collection {
            obj.insert("data_collection".into(), serde_json::json!(v));
        }
        if let Some(v) = self.zdr {
            obj.insert("zdr".into(), serde_json::json!(v));
        }
        if let Some(v) = &self.sort {
            obj.insert("sort".into(), serde_json::json!(v));
        }
        if !self.order.is_empty() {
            obj.insert("order".into(), serde_json::json!(self.order));
        }
        if !self.only.is_empty() {
            obj.insert("only".into(), serde_json::json!(self.only));
        }
        if !self.ignore.is_empty() {
            obj.insert("ignore".into(), serde_json::json!(self.ignore));
        }
        if !self.quantizations.is_empty() {
            obj.insert(
                "quantizations".into(),
                serde_json::json!(self.quantizations),
            );
        }
        serde_json::Value::Object(obj)
    }
}

/// Defaults for media operations. Everything is optional: omitted values fall
/// back to the provider's own default model.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MediaCfg {
    pub provider: Option<String>,
    pub vision_model: Option<String>,
    pub audio_model: Option<String>,
    pub image_model: Option<String>,
    pub tts_model: Option<String>,
    pub tts_voice: Option<String>,
    pub transcription_model: Option<String>,
    pub embedding_model: Option<String>,
    pub decision_model: Option<String>,
    pub rerank_model: Option<String>,
    /// Rotas por caso de uso (`--profile`/`profile`): perfil nomeado ->
    /// provedor/modelo e defaults da operação. Aditivo: sem isto, vale só
    /// o padrão acima.
    pub routes: MediaRoutesCfg,
}

/// Operações roteáveis e seus nomes canônicos de preset.
pub const MEDIA_ROUTE_OPS: &[&str] = &[
    "image",
    "tts",
    "transcribe",
    "describe",
    "listen",
    "embed",
    "decide",
    "rerank",
];

/// Um perfil de rota: provedor/modelo próprios e defaults da operação.
/// Tudo opcional: campo omitido herda o padrão atual (`media.*` acima).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MediaRouteCfg {
    pub provider: Option<String>,
    pub model: Option<String>,
    // imagem
    pub size: Option<String>,
    pub aspect_ratio: Option<String>,
    pub resolution: Option<String>,
    pub quality: Option<String>,
    // tts
    pub voice: Option<String>,
    pub format: Option<String>,
    pub speed: Option<f64>,
    // transcrição
    pub language: Option<String>,
}

impl MediaRouteCfg {
    fn overlay(&mut self, other: &MediaRouteCfg) {
        if other.provider.is_some() {
            self.provider = other.provider.clone();
        }
        if other.model.is_some() {
            self.model = other.model.clone();
        }
        if other.size.is_some() {
            self.size = other.size.clone();
        }
        if other.aspect_ratio.is_some() {
            self.aspect_ratio = other.aspect_ratio.clone();
        }
        if other.resolution.is_some() {
            self.resolution = other.resolution.clone();
        }
        if other.quality.is_some() {
            self.quality = other.quality.clone();
        }
        if other.voice.is_some() {
            self.voice = other.voice.clone();
        }
        if other.format.is_some() {
            self.format = other.format.clone();
        }
        if other.speed.is_some() {
            self.speed = other.speed;
        }
        if other.language.is_some() {
            self.language = other.language.clone();
        }
    }
}

/// Perfis por operação (`media.routes.<op>.<perfil>`). Nome de perfil é
/// livre (`[a-z0-9._-]{1,64}`), além dos presets embutidos.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MediaRoutesCfg {
    pub image: HashMap<String, MediaRouteCfg>,
    pub tts: HashMap<String, MediaRouteCfg>,
    pub transcribe: HashMap<String, MediaRouteCfg>,
    pub describe: HashMap<String, MediaRouteCfg>,
    pub listen: HashMap<String, MediaRouteCfg>,
    pub embed: HashMap<String, MediaRouteCfg>,
    pub decide: HashMap<String, MediaRouteCfg>,
    pub rerank: HashMap<String, MediaRouteCfg>,
}

impl MediaRoutesCfg {
    pub fn map(&self, op: &str) -> Option<&HashMap<String, MediaRouteCfg>> {
        match op {
            "image" => Some(&self.image),
            "tts" => Some(&self.tts),
            "transcribe" => Some(&self.transcribe),
            "describe" => Some(&self.describe),
            "listen" => Some(&self.listen),
            "embed" => Some(&self.embed),
            "decide" => Some(&self.decide),
            "rerank" => Some(&self.rerank),
            _ => None,
        }
    }

    pub fn map_mut(&mut self, op: &str) -> Option<&mut HashMap<String, MediaRouteCfg>> {
        match op {
            "image" => Some(&mut self.image),
            "tts" => Some(&mut self.tts),
            "transcribe" => Some(&mut self.transcribe),
            "describe" => Some(&mut self.describe),
            "listen" => Some(&mut self.listen),
            "embed" => Some(&mut self.embed),
            "decide" => Some(&mut self.decide),
            "rerank" => Some(&mut self.rerank),
            _ => None,
        }
    }

    pub fn get(&self, op: &str, profile: &str) -> Option<&MediaRouteCfg> {
        self.map(op)?.get(profile)
    }

    /// `(op, perfil, rota)` de toda rota configurada, em ordem estável.
    pub fn iter_routes(&self) -> Vec<(&'static str, &String, &MediaRouteCfg)> {
        let mut out = Vec::new();
        for op in MEDIA_ROUTE_OPS {
            if let Some(m) = self.map(op) {
                let mut entries: Vec<(&String, &MediaRouteCfg)> = m.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                for (name, route) in entries {
                    out.push((*op, name, route));
                }
            }
        }
        out
    }
}

/// Preset embutido (só defaults; provedor/modelo vêm do padrão atual).
/// Aceita também os apelidos da esquerda para cada nome canônico.
pub fn media_preset_route(op: &str, profile: &str) -> Option<MediaRouteCfg> {
    let field = |v: &str| Some(v.to_string());
    let route = |r: MediaRouteCfg| Some(r);
    match (op, profile) {
        ("image", "icon") => route(MediaRouteCfg {
            size: field("512x512"),
            aspect_ratio: field("1:1"),
            ..Default::default()
        }),
        ("image", "thumb" | "pequena" | "thumbnail") => route(MediaRouteCfg {
            size: field("256x256"),
            aspect_ratio: field("1:1"),
            ..Default::default()
        }),
        ("image", "foto" | "large" | "photo") => route(MediaRouteCfg {
            size: field("1536x1024"),
            aspect_ratio: field("3:2"),
            ..Default::default()
        }),
        ("tts", "narracao" | "narration") => route(MediaRouteCfg {
            speed: Some(0.95),
            ..Default::default()
        }),
        ("tts", "aviso" | "curto" | "alert") => route(MediaRouteCfg {
            speed: Some(1.1),
            ..Default::default()
        }),
        ("transcribe", "reuniao" | "meeting") => route(MediaRouteCfg {
            language: field("pt"),
            ..Default::default()
        }),
        ("transcribe", "nota" | "nota-curta") => route(MediaRouteCfg {
            language: field("pt"),
            ..Default::default()
        }),
        ("describe", "padrao" | "foto")
        | ("listen", "padrao" | "resumo")
        | ("embed", "padrao")
        | ("rerank", "padrao")
        | ("decide", "padrao") => route(MediaRouteCfg::default()),
        _ => None,
    }
}

/// Nomes canônicos de preset por operação (para enum/dropdowns).
pub fn media_preset_names(op: &str) -> Vec<&'static str> {
    match op {
        "image" => vec!["icon", "thumb", "foto"],
        "tts" => vec!["narracao", "aviso"],
        "transcribe" => vec!["reuniao", "nota"],
        "describe" => vec!["padrao"],
        "listen" => vec!["padrao"],
        "embed" => vec!["padrao"],
        "rerank" => vec!["padrao"],
        "decide" => vec!["padrao"],
        _ => vec![],
    }
}

impl MediaCfg {
    /// Rota resolvida para `profile` em `op`: preset embutido mesclado com a
    /// rota configurada (a configurada vence campo a campo). `None` quando
    /// nem preset nem configuração conhecem o perfil.
    pub fn resolve_route(&self, op: &str, profile: &str) -> Option<MediaRouteCfg> {
        let preset = media_preset_route(op, profile);
        let configured = self.routes.get(op, profile).cloned();
        match (preset, configured) {
            (None, None) => None,
            (Some(r), None) => Some(r),
            (None, Some(c)) => Some(c),
            (Some(mut r), Some(c)) => {
                r.overlay(&c);
                Some(r)
            }
        }
    }

    /// Perfis conhecidos de `op`: presets canônicos + configurados, ordenados.
    pub fn profile_names(&self, op: &str) -> Vec<String> {
        let mut names: Vec<String> = media_preset_names(op)
            .into_iter()
            .map(String::from)
            .collect();
        if let Some(m) = self.routes.map(op) {
            for k in m.keys() {
                if !names.iter().any(|n| n == k) {
                    names.push(k.clone());
                }
            }
        }
        names.sort();
        names
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct RoutingCfg {
    pub default: Vec<RouteTarget>,
    pub local_only: Vec<RouteTarget>,
    pub rules: Vec<RouteRule>,
    /// Decision-model router (routes chosen by a `decisions` model).
    pub decision: Option<kai_providers::DecisionRouter>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct PolicyCfg {
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LimitsCfg {
    pub max_steps: usize,
    pub compact_at_tokens: u64,
    pub max_tokens_per_call: u32,
    pub budget_tokens: u64,
    pub max_repeats: usize,
    pub keep_after_compaction: usize,
    /// Limites dinâmicos: os valores acima viram soft limits e o juiz de
    /// progresso do `kai-core` pode estendê-los até os tetos abaixo.
    /// Desligado (default), comportamento histórico intacto.
    pub dynamic_limits: bool,
    pub hard_max_steps: usize,
    pub hard_budget_tokens: u64,
}

impl Default for LimitsCfg {
    fn default() -> Self {
        Self {
            max_steps: 16,
            compact_at_tokens: 24_000,
            max_tokens_per_call: 4_096,
            budget_tokens: 200_000,
            max_repeats: 3,
            keep_after_compaction: 4,
            dynamic_limits: false,
            hard_max_steps: 64,
            hard_budget_tokens: 1_000_000,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct MemoryCfg {
    pub dirs: Vec<String>,
    pub skills_dir: Option<String>,
    pub watch_secs: u64,
    /// When set, chunks get embeddings from this model and search becomes hybrid.
    pub embedding_provider: Option<String>,
    pub embedding_model: Option<String>,
    /// When set, FTS/embedding candidates are reranked with this model.
    pub rerank_provider: Option<String>,
    pub rerank_model: Option<String>,
}

impl Default for MemoryCfg {
    fn default() -> Self {
        Self {
            dirs: vec![],
            skills_dir: None,
            watch_secs: 10,
            embedding_provider: None,
            embedding_model: None,
            rerank_provider: None,
            rerank_model: None,
        }
    }
}

/// Uma pasta nomeada que pode virar o workspace ativo (`kai project use`).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProjectCfg {
    pub name: String,
    pub path: String,
}

/// Shell sob bubblewrap (Fase 8, opt-in).comportamento atual honesto
/// (`não é sandbox`) continua o default; só com `sandbox_bwrap: true` o
/// produto pode dizer sandbox — home RO exceto workspace, sem rede salvo
/// `sandbox_network: true`, fail-closed se o `bwrap` não existir.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ShellCfg {
    pub sandbox_bwrap: bool,
    pub sandbox_network: bool,
    pub bwrap_binary: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct McpCfg {
    pub expose_ask: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct McpServerCfg {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

impl Config {
    /// Load `path`, writing a starter config the first time so the daemon is
    /// usable immediately after install (mock provider, current dir workspace).
    pub fn load_or_init(path: &Path) -> Result<Self> {
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).ok();
            }
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let starter = format!(
                "workspace: {}\n\
                 providers:\n  - name: mock\n    kind: mock\n    model: mock\n\
                 routing:\n  default:\n    - provider: mock\n      model: mock\n\
                 memory:\n  dirs:\n    - {}\n  skills_dir: {}\n",
                cwd.display(),
                kai_client::paths::memory_dir().display(),
                kai_client::paths::skills_dir().display()
            );
            std::fs::write(path, starter)
                .with_context(|| format!("write starter config {}", path.display()))?;
        }
        let text = std::fs::read_to_string(path)?;
        let cfg: Config =
            serde_yaml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        Ok(cfg)
    }

    pub fn workspace_path(&self) -> PathBuf {
        if let Some(p) = self.active_project_path() {
            return p;
        }
        match &self.workspace {
            Some(w) => expand_home(w),
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        }
    }

    /// Caminho do projeto ativo, se houver um nome que casa em `projects`.
    pub fn active_project_path(&self) -> Option<PathBuf> {
        let name = self.active_project.as_deref()?;
        self.project_path(name)
    }

    pub fn project_path(&self, name: &str) -> Option<PathBuf> {
        self.projects
            .iter()
            .find(|p| p.name == name)
            .map(|p| expand_home(&p.path))
    }

    pub fn socket_path(&self) -> PathBuf {
        self.daemon
            .socket
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(kai_client::paths::socket_path)
    }

    pub fn memory_dirs(&self) -> Vec<PathBuf> {
        if self.memory.dirs.is_empty() {
            vec![kai_client::paths::memory_dir()]
        } else {
            self.memory
                .dirs
                .iter()
                .map(|d| expand_home(d.as_str()))
                .collect()
        }
    }

    /// Single skills directory where installers write (`kai tokens
    /// ponytail-install`). Discovery uses [`Config::skills_dirs`].
    pub fn skills_dir(&self) -> PathBuf {
        self.memory
            .skills_dir
            .as_ref()
            .map(|d| expand_home(d.as_str()))
            .unwrap_or_else(kai_client::paths::skills_dir)
    }

    /// Every root scanned for declarative skills, highest precedence first:
    ///
    /// 1. `<workspace>/.claude/skills` (project, Claude layout)
    /// 2. `<workspace>/.agents/skills` (project, Agent Skills layout)
    /// 3. `memory.skills_dir` (or `~/.config/kai/skills` when unset)
    /// 4. `~/.agents/skills`
    /// 5. `~/.config/opencode/skills`
    /// 6. `~/.claude/skills`
    ///
    /// On a name collision the first root wins. Roots are deduplicated by
    /// canonical path, so a project root that is also `~/.claude/skills`
    /// (workspace == `~`) is scanned once. Missing roots are kept: the loader
    /// ignores them, and the watcher notices when they appear later.
    pub fn skills_dirs(&self) -> Vec<PathBuf> {
        let defaults = [
            kai_client::paths::agents_skills_dir(),
            kai_client::paths::opencode_skills_dir(),
            kai_client::paths::claude_skills_dir(),
        ];
        compose_skill_roots(&self.workspace_path(), &self.skills_dir(), &defaults)
    }

    /// Fall back to "first provider" when routing is not configured, so a
    /// half-written config still runs instead of silently doing nothing.
    pub fn effective_route(&self) -> (Vec<RouteTarget>, Vec<RouteTarget>, Vec<RouteRule>) {
        let mut def = self.routing.default.clone();
        if def.is_empty() {
            for p in &self.providers {
                def.push(RouteTarget {
                    provider: p.name.clone(),
                    model: p.model.clone().unwrap_or_default(),
                });
            }
        }
        (
            def,
            self.routing.local_only.clone(),
            self.routing.rules.clone(),
        )
    }
}

/// Token optimization switches. Defaults are ON: ponytail full, rtk auto,
/// headroom native — each layer falls back gracefully when unavailable.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct TokenOptCfg {
    /// off | lite | full | ultra
    pub ponytail: Option<String>,
    /// auto | off | require
    pub rtk: Option<String>,
    pub rtk_binary: Option<String>,
    /// off | native | external
    pub headroom: Option<String>,
    pub headroom_python: Option<String>,
    pub headroom_model: Option<String>,
    pub headroom_min_tokens: Option<u64>,
}

impl Default for TokenOptCfg {
    fn default() -> Self {
        Self {
            ponytail: Some("full".into()),
            rtk: Some("auto".into()),
            rtk_binary: None,
            headroom: Some("native".into()),
            headroom_python: None,
            headroom_model: None,
            headroom_min_tokens: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadroomMode {
    Off,
    Native,
    External,
}

impl HeadroomMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "off" | "none" | "false" | "0" => HeadroomMode::Off,
            "external" | "python" | "proxy" => HeadroomMode::External,
            _ => HeadroomMode::Native,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            HeadroomMode::Off => "off",
            HeadroomMode::Native => "native",
            HeadroomMode::External => "external",
        }
    }
}

/// Build the ordered, deduplicated skill roots. Kept free of environment and
/// filesystem reads beyond `canonicalize`, so it is unit-testable.
fn compose_skill_roots(workspace: &Path, configured: &Path, defaults: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(3 + defaults.len());
    roots.push(workspace.join(".claude").join("skills"));
    roots.push(workspace.join(".agents").join("skills"));
    roots.push(configured.to_path_buf());
    roots.extend(defaults.iter().cloned());

    let mut seen = std::collections::HashSet::new();
    roots.retain(|p| {
        // Canonicalize when possible; for a missing root fall back to the
        // lexical path so it still appears (and is loaded as empty).
        let key = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        seen.insert(key)
    });
    roots
}

pub fn expand_home(raw: &str) -> PathBuf {
    if raw == "~" {
        return kai_client::paths::home();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return kai_client::paths::home().join(rest);
    }
    PathBuf::from(raw)
}

pub fn mcp_configs(cfg: &Config) -> Vec<kai_mcp::McpServerConfig> {
    cfg.mcp_servers
        .iter()
        .map(|m| kai_mcp::McpServerConfig {
            name: m.name.clone(),
            command: m.command.clone(),
            args: m.args.clone(),
            env: m.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        })
        .collect()
}

#[cfg(test)]
mod skill_roots_tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kai-skills-roots-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn skill_roots_follow_precedence_and_dedup_canonically() {
        let base = temp_dir("order");
        let ws = base.join("projeto");
        let cfg = base.join("configurado");
        let d1 = base.join("agents");
        let d2 = base.join("opencode");
        let d3 = base.join("claude");
        for p in [&ws, &cfg, &d1, &d2, &d3] {
            std::fs::create_dir_all(p).unwrap();
        }

        let roots = compose_skill_roots(
            &ws,
            &cfg,
            &[d1.clone(), d1.join("."), d2.clone(), d3.clone()],
        );

        // ws/.claude, ws/.agents, config, then defaults; d1/./ collapses to d1.
        assert_eq!(
            roots,
            vec![
                ws.join(".claude/skills"),
                ws.join(".agents/skills"),
                cfg.clone(),
                d1.clone(),
                d2.clone(),
                d3.clone(),
            ]
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn configured_root_duplicating_project_root_is_kept_once() {
        let base = temp_dir("dup");
        let ws = base.join("projeto");
        std::fs::create_dir_all(&ws).unwrap();
        let project = ws.join(".claude/skills");
        std::fs::create_dir_all(&project).unwrap();

        let roots = compose_skill_roots(&ws, &project, &[]);
        assert_eq!(roots.iter().filter(|p| **p == project).count(), 1);
        assert_eq!(roots[0], project);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_roots_are_kept_for_late_creation() {
        let ws = PathBuf::from("/nao/existe/kai-teste");
        let roots = compose_skill_roots(&ws, Path::new("/tambem/nao/existe"), &[]);
        assert_eq!(roots.len(), 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_routes_yaml_roundtrips_and_merges_presets() {
        let yaml = "\
media:
  provider: openrouter
  image_model: padrao-img
  routes:
    image:
      icon:
        model: flux-schnell
      capa-post:
        provider: openrouter
        model: seedream
        size: 1536x1024
    tts:
      aviso:
        voice: echo
";
        let cfg: Config = serde_yaml::from_str(yaml).unwrap();
        let icon = cfg.media.resolve_route("image", "icon").unwrap();
        assert_eq!(icon.model.as_deref(), Some("flux-schnell"));
        assert_eq!(icon.size.as_deref(), Some("512x512"), "preset mesclado");
        let capa = cfg.media.resolve_route("image", "capa-post").unwrap();
        assert_eq!(capa.size.as_deref(), Some("1536x1024"));
        let aviso = cfg.media.resolve_route("tts", "aviso").unwrap();
        assert_eq!(aviso.voice.as_deref(), Some("echo"));
        assert_eq!(aviso.speed, Some(1.1), "preset mesclado");
        assert!(cfg.media.resolve_route("image", "inexistente").is_none());
        let names = cfg.media.profile_names("image");
        assert!(names.iter().any(|n| n == "capa-post"), "{names:?}");
        assert!(names.iter().any(|n| n == "thumb"), "{names:?}");
    }
}

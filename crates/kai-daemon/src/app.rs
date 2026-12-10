use crate::config::{mcp_configs, Config, HeadroomMode};
use anyhow::{Context, Result};
use kai_core::{AgentConfig, Profile, ToolSpec};
use kai_memory::{chunk_markdown, load_skills_from, markdown_files, Skill};
use kai_policy::PolicyContext;
use kai_protocol::{EventEnvelope, Frame};
use kai_providers::{
    anthropic::Anthropic, mock::MockProvider, openai::OpenAiCompat, openrouter::OpenRouter,
    Provider, Registry,
};
use kai_store::Store;
use kai_tokens::{ponytail, PonytailLevel, RtKMode, Rtk};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Instant;

#[derive(Clone)]
pub struct WaiterDecision {
    pub allowed: bool,
    pub by: String,
    pub scope: String,
    pub reason: String,
}

pub struct Waiter {
    pub state: Mutex<Option<WaiterDecision>>,
    pub cv: Condvar,
}

pub type RememberedRule = (String, String, String);

/// Configuração recarregável. Quem precisa de uma visão consistente (uma Run
/// inteira, por exemplo) guarda o `Arc<Live>`; um reload troca o ponteiro e
/// quem segurava o antigo continua com ele até terminar.
pub struct Live {
    pub cfg: Arc<Config>,
    pub registry: Arc<Registry>,
    pub agent_cfg: AgentConfig,
    pub workspace: PathBuf,
}

impl Live {
    /// Monta cfg + registry + agent_cfg. Avisos do registry vão em `warnings`.
    pub fn build(cfg: Config, warnings: &mut Vec<String>) -> Self {
        let registry = build_registry(&cfg, warnings);
        let agent_cfg = agent_config(&cfg);
        let workspace = cfg.workspace_path();
        Self {
            cfg: Arc::new(cfg),
            registry: Arc::new(registry),
            agent_cfg,
            workspace,
        }
    }
}

fn agent_config(cfg: &Config) -> AgentConfig {
    AgentConfig {
        max_steps: cfg.limits.max_steps,
        compact_at_tokens: cfg.limits.compact_at_tokens,
        max_tokens_per_call: cfg.limits.max_tokens_per_call,
        budget_tokens: cfg.limits.budget_tokens,
        max_repeats: cfg.limits.max_repeats,
        keep_after_compaction: cfg.limits.keep_after_compaction,
        dynamic_limits: cfg.limits.dynamic_limits,
        hard_max_steps: cfg.limits.hard_max_steps,
        hard_budget_tokens: cfg.limits.hard_budget_tokens,
    }
}

pub struct App {
    live: RwLock<Arc<Live>>,
    /// Arquivo de onde a configuração veio. Sem ele, toda gravação falha fechada.
    config_path: Mutex<Option<PathBuf>>,
    /// Serializa gravações de configuração (ler → alterar → gravar → recarregar).
    pub config_write: Mutex<()>,
    pub socket: PathBuf,
    pub store: Mutex<Store>,
    pub mcp: Mutex<kai_mcp::McpManager>,
    pub broadcaster: Mutex<Vec<(u64, Sender<Frame>)>>,
    pub conn_seq: AtomicU64,
    pub approvals: Mutex<HashMap<String, Arc<Waiter>>>,
    pub runs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub session_rules: Mutex<HashMap<String, Vec<RememberedRule>>>,
    pub skills: Mutex<Vec<Skill>>,
    pub memory_sig: Mutex<String>,
    pub started: Instant,
    pub warnings: Mutex<Vec<String>>,
    // ---- token optimization ----
    pub ponytail: PonytailLevel,
    pub rtk_mode: RtKMode,
    pub rtk: Option<Arc<Rtk>>,
    pub headroom_mode: HeadroomMode,
    pub headroom_python: Option<String>,
    pub headroom_model_name: String,
    pub headroom_min_tokens: u64,
    pub headroom_ext_python: Mutex<Option<PathBuf>>,
    pub headroom_warned: AtomicBool,
}

impl App {
    pub fn new(cfg: Config, socket: PathBuf, db: PathBuf) -> Result<Arc<Self>> {
        let mut warnings = Vec::new();
        let store = Store::open(&db).with_context(|| format!("open {}", db.display()))?;
        // Portão de revisão de esquema MCP: só o último esquema aprovado
        // (persistido) volta à rota; novo/alterado fica pendente.
        let approved = store.mcp_approved_schemas().unwrap_or_default();
        let mcp = kai_mcp::McpManager::start_gated(&mcp_configs(&cfg), &approved);
        warnings.extend(mcp.warnings.clone());
        let ponytail = PonytailLevel::parse(cfg.token_opt.ponytail.as_deref().unwrap_or("full"));
        let rtk_mode = RtKMode::parse(cfg.token_opt.rtk.as_deref().unwrap_or("auto"));
        let rtk = if rtk_mode == RtKMode::Off {
            None
        } else {
            match Rtk::detect(cfg.token_opt.rtk_binary.as_deref()) {
                Some(r) => Some(Arc::new(r)),
                None => {
                    if rtk_mode == RtKMode::Require {
                        warnings.push(
                            "token_opt.rtk=require mas o binário rtk não foi encontrado".into(),
                        );
                    }
                    None
                }
            }
        };
        let headroom_mode =
            HeadroomMode::parse(cfg.token_opt.headroom.as_deref().unwrap_or("native"));
        let headroom_min_tokens = cfg.token_opt.headroom_min_tokens.unwrap_or(250).max(50);
        let headroom_python_cfg = cfg.token_opt.headroom_python.clone();
        let headroom_model_name = cfg
            .token_opt
            .headroom_model
            .clone()
            .unwrap_or_else(|| "gpt-4o-mini".into());
        let live = Live::build(cfg, &mut warnings);
        std::fs::create_dir_all(&live.workspace).ok();
        let app = Arc::new(Self {
            live: RwLock::new(Arc::new(live)),
            config_path: Mutex::new(None),
            config_write: Mutex::new(()),
            socket,
            store: Mutex::new(store),
            mcp: Mutex::new(mcp),
            broadcaster: Mutex::new(Vec::new()),
            conn_seq: AtomicU64::new(1),
            approvals: Mutex::new(HashMap::new()),
            runs: Mutex::new(HashMap::new()),
            session_rules: Mutex::new(HashMap::new()),
            skills: Mutex::new(Vec::new()),
            memory_sig: Mutex::new(String::new()),
            started: Instant::now(),
            warnings: Mutex::new(warnings),
            ponytail,
            rtk_mode,
            rtk,
            headroom_mode,
            headroom_python: headroom_python_cfg,
            headroom_model_name,
            headroom_min_tokens,
            headroom_ext_python: Mutex::new(None),
            headroom_warned: AtomicBool::new(false),
        });
        app.ensure_dirs();
        if let Err(e) = app.reindex_memory() {
            app.warn(format!("indexação de memória falhou: {e}"));
        }
        Ok(app)
    }

    fn ensure_dirs(&self) {
        let cfg = self.cfg();
        std::fs::create_dir_all(cfg.workspace_path()).ok();
        for dir in cfg.memory_dirs() {
            std::fs::create_dir_all(&dir).ok();
        }
        std::fs::create_dir_all(cfg.skills_dir()).ok();
    }

    /// Visão atual e consistente da configuração viva.
    pub fn live(&self) -> Arc<Live> {
        self.live.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn cfg(&self) -> Arc<Config> {
        self.live().cfg.clone()
    }

    pub fn registry(&self) -> Arc<Registry> {
        self.live().registry.clone()
    }

    pub fn workspace(&self) -> PathBuf {
        self.live().workspace.clone()
    }

    pub fn set_config_path(&self, path: PathBuf) {
        *self.config_path.lock().unwrap() = Some(path);
    }

    pub fn config_path(&self) -> Option<PathBuf> {
        self.config_path.lock().unwrap().clone()
    }

    /// Troca a configuração viva. Devolve o que mudou mas só vale após
    /// reiniciar (`token_opt`, `mcp_servers`, `mcp`, `daemon.socket`).
    /// Runs em andamento seguem com o `Arc<Live>` que já tinham.
    pub fn apply_live(&self, live: Live, warnings: Vec<String>) -> Vec<String> {
        let old = self.cfg();
        let new = live.cfg.clone();
        let same = |a: serde_json::Result<Value>, b: serde_json::Result<Value>| match (a, b) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        let mut restart = Vec::new();
        if !same(
            serde_json::to_value(&old.token_opt),
            serde_json::to_value(&new.token_opt),
        ) {
            restart.push("token_opt".to_string());
        }
        if !same(
            serde_json::to_value(&old.mcp_servers),
            serde_json::to_value(&new.mcp_servers),
        ) {
            restart.push("mcp_servers".to_string());
        }
        if !same(
            serde_json::to_value(&old.mcp),
            serde_json::to_value(&new.mcp),
        ) {
            restart.push("mcp".to_string());
        }
        if old.daemon.socket != new.daemon.socket {
            restart.push("daemon.socket".to_string());
        }
        let memory_changed = !same(
            serde_json::to_value(&old.memory),
            serde_json::to_value(&new.memory),
        );
        *self.live.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(live);
        {
            let mut w = self.warnings.lock().unwrap();
            *w = self.mcp.lock().unwrap().warnings.clone();
            w.extend(warnings);
        }
        self.ensure_dirs();
        if memory_changed {
            if let Err(e) = self.reindex_memory() {
                self.warn(format!("reindex após recarregar falhou: {e}"));
            }
        }
        restart
    }

    /// Reconstrói o registry com a configuração atual (ex.: um segredo novo
    /// passou a existir). Devolve os avisos da construção.
    pub fn rebuild_registry(&self) -> Vec<String> {
        let cfg = (*self.cfg()).clone();
        let mut warnings = Vec::new();
        let live = Live::build(cfg, &mut warnings);
        self.apply_live(live, warnings.clone());
        warnings
    }

    pub fn warn(&self, msg: String) {
        eprintln!("[kai] aviso: {msg}");
        self.warnings.lock().unwrap().push(msg);
    }

    pub fn emit(&self, session: &str, kind: &str, payload: Value) -> i64 {
        let seq = {
            let mut st = self.store.lock().unwrap();
            st.append_event(session, kind, &payload).unwrap_or(0)
        };
        let env = EventEnvelope::new(seq, session, kind, payload, kai_store::now());
        if let Ok(v) = serde_json::to_value(&env) {
            self.broadcast(Frame::notification("event", v));
        }
        seq
    }

    pub fn broadcast(&self, frame: Frame) {
        let mut list = self.broadcaster.lock().unwrap();
        list.retain(|(_, tx)| tx.send(frame.clone()).is_ok());
    }

    pub fn register_connection(&self, id: u64, tx: Sender<Frame>) {
        self.broadcaster.lock().unwrap().push((id, tx));
    }

    pub fn unregister_connection(&self, id: u64) {
        self.broadcaster
            .lock()
            .unwrap()
            .retain(|(cid, _)| *cid != id);
    }

    pub fn notify_desktop(&self, summary: &str, body: &str) {
        if !self.cfg().daemon.notify {
            return;
        }
        let _ = std::process::Command::new("notify-send")
            .arg("--app-name=kAI Assistant")
            .arg(summary)
            .arg(body)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    pub fn tools(&self) -> Vec<ToolSpec> {
        let mut tools = kai_tools::specs();
        // Enum de perfis por ferramenta: presets + media.routes configurado.
        // Perfil desconhecido continua aceito (texto livre) e cai no padrão
        // com aviso no resultado — ver media::resolve_profile.
        let media = self.cfg();
        let op_of = |name: &str| match name {
            "media.image_generate" => Some("image"),
            "media.tts" => Some("tts"),
            "media.transcribe" => Some("transcribe"),
            "media.describe_image" => Some("describe"),
            "media.listen" => Some("listen"),
            "media.embed" => Some("embed"),
            "media.decide" => Some("decide"),
            "media.rerank" => Some("rerank"),
            _ => None,
        };
        for t in tools.iter_mut() {
            let Some(op) = op_of(&t.name) else { continue };
            let names = media.media.profile_names(op);
            if names.is_empty() {
                continue;
            }
            if let Some(props) = t
                .schema
                .get_mut("properties")
                .and_then(|p| p.as_object_mut())
            {
                for key in ["profile", "use_case"] {
                    if let Some(v) = props.get_mut(key).and_then(|v| v.as_object_mut()) {
                        v.insert("enum".into(), serde_json::json!(names));
                    }
                }
            }
        }
        tools.extend(self.mcp.lock().unwrap().tools());
        tools
    }

    /// Configuração opt-in do bubblewrap para `shell.exec` neste run.
    pub fn shell_sandbox(&self) -> kai_tools::ShellSandbox {
        let cfg = self.cfg();
        kai_tools::ShellSandbox {
            enabled: cfg.shell.sandbox_bwrap,
            network: cfg.shell.sandbox_network,
            binary: cfg.shell.bwrap_binary.clone(),
        }
    }

    pub fn policy_context(&self, profile: Profile, session: Option<&str>) -> PolicyContext {
        let mut remembered = {
            let st = self.store.lock().unwrap();
            st.remembered_rules().unwrap_or_default()
        };
        if let Some(sid) = session {
            if let Some(extra) = self.session_rules.lock().unwrap().get(sid) {
                remembered.extend(extra.clone());
            }
        }
        PolicyContext {
            workspace: self.workspace().clone(),
            home: kai_client::paths::home(),
            profile,
            rules: self.cfg().policy.rules.clone(),
            remembered,
        }
    }

    pub fn system_prompt(&self, profile: Profile) -> String {
        let mut out = String::from(
            "Você é kAI Assistant, um agente local que executa tarefas no desktop do usuário. \
             Você só age através das ferramentas fornecidas; nunca finja ter executado algo. \
             Toda ação sensível passa pela política do usuário e pode exigir aprovação humana; \
             se uma ação for negada, explique e proponha alternativa. Nunca peça segredos em \
             texto: credenciais vivem no chaveiro do sistema. Responda no idioma do usuário, \
             de forma direta, e cite arquivos pelos caminhos reais.\n\n",
        );
        out.push_str(&format!("Workspace: {}\n", self.workspace().display()));
        out.push_str(&format!(
            "Perfil de execução: {}\n",
            match profile {
                Profile::Interactive => "interativo (aprovação humana disponível)",
                Profile::Job => "autônomo/agendado (ações que exigiriam aprovação são negadas)",
                Profile::Mcp => "cliente MCP (ações que exigiriam aprovação são negadas)",
            }
        ));
        out.push_str("Sem permissão para expandir privilégios (sudo, root).\n");
        // Widgets só fazem sentido onde há um humano olhando (GUI/TUI/CLI).
        if profile == Profile::Interactive {
            out.push('\n');
            out.push_str(kai_widgets::PROMPT);
            out.push('\n');
        }
        if self.ponytail.is_active() {
            out.push_str(self.ponytail.system_prompt());
            out.push('\n');
        }
        let skills = self.skills.lock().unwrap().clone();
        // Skills marcadas com `disable-model-invocation` (Claude Code) ficam
        // fora do índice automático: o modelo não as descobre sozinho, mas
        // `@skill:<nome>`/`/skill <nome>`/`skills.load` continuam valendo.
        let indexed: Vec<&Skill> = skills.iter().filter(|s| s.auto_indexed()).collect();
        if !indexed.is_empty() {
            // Índice apenas (ADR-0017): o corpo completo entra sob demanda
            // via `skills.load`, `@skill:<nome>` ou `/skill <nome>`.
            out.push_str("\n## Skills disponíveis (índice)\n");
            let mut budget = 4000usize;
            for s in indexed {
                let line = crate::compose::skill_index_line(s);
                if line.len() + 1 > budget {
                    break;
                }
                budget -= line.len() + 1;
                out.push_str(&line);
                out.push('\n');
            }
            out.push_str(
                "Corpos de skills não estão acima: carregue com skills.load {\"name\": \"<nome>\"} \
                 quando uma tarefa casar com o índice. Não invente instruções de skill não carregada.\n",
            );
        }
        if self.ponytail.is_active() || self.headroom_mode != HeadroomMode::Off {
            out.push('\n');
            out.push_str(ponytail::verbosity_note());
        }
        out
    }

    /// Resolve (once) a working external Headroom interpreter, if any.
    pub fn headroom_external(&self) -> Option<kai_tokens::ExternalHeadroom> {
        if let Some(p) = self.headroom_ext_python.lock().unwrap().clone() {
            return Some(kai_tokens::ExternalHeadroom::new(
                p,
                self.headroom_model_name.clone(),
            ));
        }
        let data_dir = kai_client::paths::data_dir();
        for cand in
            kai_tokens::ExternalHeadroom::candidates(self.headroom_python.as_deref(), &data_dir)
        {
            if kai_tokens::ExternalHeadroom::available(&cand) {
                *self.headroom_ext_python.lock().unwrap() = Some(cand.clone());
                return Some(kai_tokens::ExternalHeadroom::new(
                    cand,
                    self.headroom_model_name.clone(),
                ));
            }
        }
        None
    }

    pub fn token_opt_status(&self) -> Value {
        let savings = self
            .store
            .lock()
            .unwrap()
            .savings_stats()
            .unwrap_or_else(|_| json!({}));
        let rtk_gain = self.rtk.as_ref().and_then(|r| r.gain());
        let rtk_version = self.rtk.as_ref().and_then(|r| r.version());
        let ext_available = if self.headroom_mode == HeadroomMode::External {
            self.headroom_external().is_some()
        } else {
            false
        };
        json!({
            "ponytail": self.ponytail.as_str(),
            "rtk": {
                "mode": self.rtk_mode.as_str(),
                "found": self.rtk.is_some(),
                "binary": self.rtk.as_ref().map(|r| r.binary.display().to_string()),
                "version": rtk_version,
                "gain": rtk_gain,
            },
            "headroom": {
                "mode": self.headroom_mode.as_str(),
                "min_tokens": self.headroom_min_tokens,
                "external_available": ext_available,
                "venv_python": kai_tokens::ExternalHeadroom::venv_python(&kai_client::paths::data_dir()).display().to_string(),
            },
            "savings": savings,
        })
    }

    pub fn reindex_memory(&self) -> Result<(usize, usize)> {
        let mut chunks = Vec::new();
        for dir in self.cfg().memory_dirs() {
            for file in markdown_files(&dir) {
                let Ok(text) = std::fs::read_to_string(&file) else {
                    continue;
                };
                let path = file.display().to_string();
                chunks.extend(chunk_markdown(&path, &text, 1200));
            }
        }
        let skills = load_skills_from(&self.cfg().skills_dirs());
        let mut indexed: Vec<(i64, String)> = Vec::new();
        {
            let mut st = self.store.lock().unwrap();
            st.clear_memory()?;
            for c in &chunks {
                let id = st.insert_memory_chunk(&c.path, &c.heading, &c.content, &c.sha)?;
                indexed.push((id, c.content.clone()));
            }
        }
        // Embeddings are computed outside the store lock (network call).
        if let Some(model) = self
            .cfg()
            .memory
            .embedding_model
            .clone()
            .filter(|m| !m.is_empty())
        {
            match self.embed_chunks(&model, &indexed) {
                Ok(n) => eprintln!("[kai] {n} embeddings de memória ({model})"),
                Err(e) => self.warn(format!(
                    "embeddings de memória falharam (FTS5 continua): {e}"
                )),
            }
        }
        *self.skills.lock().unwrap() = skills;
        *self.memory_sig.lock().unwrap() = self.memory_signature();
        Ok((
            chunks.len(),
            chunks
                .iter()
                .map(|c| c.path.clone())
                .collect::<std::collections::HashSet<_>>()
                .len(),
        ))
    }

    fn memory_signature(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut push_files = |dir: &PathBuf| {
            for f in markdown_files(dir) {
                let meta = std::fs::metadata(&f).ok();
                parts.push(format!(
                    "{}:{}:{}",
                    f.display(),
                    meta.as_ref().map(|m| m.len()).unwrap_or(0),
                    meta.as_ref()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                ));
            }
        };
        for dir in self.cfg().memory_dirs() {
            push_files(&dir);
        }
        for dir in self.cfg().skills_dirs() {
            push_files(&dir);
        }
        parts.join("\n")
    }

    pub fn maybe_reindex(&self) {
        let sig = self.memory_signature();
        let changed = {
            let last = self.memory_sig.lock().unwrap();
            *last != sig
        };
        if changed {
            if let Err(e) = self.reindex_memory() {
                self.warn(format!("reindex falhou: {e}"));
            } else {
                eprintln!("[kai] memória reindexada");
            }
        }
    }

    fn embed_chunks(&self, model: &str, indexed: &[(i64, String)]) -> Result<usize> {
        let provider_name = self
            .cfg()
            .memory
            .embedding_provider
            .clone()
            .or_else(|| self.registry().first_supporting("embeddings"))
            .ok_or_else(|| anyhow::anyhow!("nenhum provedor para embeddings"))?;
        let provider = self
            .registry()
            .get(&provider_name)
            .ok_or_else(|| anyhow::anyhow!("provedor '{provider_name}' não configurado"))?;
        let texts: Vec<String> = indexed
            .iter()
            .map(|(_, c)| c.chars().take(8000).collect())
            .collect();
        let vecs = provider
            .embeddings(model, &texts)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut st = self.store.lock().unwrap();
        let mut n = 0;
        for ((id, _), vec) in indexed.iter().zip(vecs.iter()) {
            st.store_embedding(*id, model, vec)?;
            n += 1;
        }
        Ok(n)
    }

    /// Hybrid memory search: FTS5 candidates, optionally rescored by embedding
    /// cosine and/or a rerank model. Shape stays {path, heading, snippet}.
    pub fn search_memory(&self, query: &str, limit: usize) -> Result<Vec<Value>> {
        let limit = limit.clamp(1, 50);
        let want = limit * 4;
        let fts = self.store.lock().unwrap().search_memory(query, want)?;
        let mut hits: Vec<Value>;

        // Embedding rescoring
        let mut emb_scores: std::collections::HashMap<String, (f64, String)> = Default::default();
        if let Some(model) = self
            .cfg()
            .memory
            .embedding_model
            .clone()
            .filter(|m| !m.is_empty())
        {
            if let Ok(scored) = self.embedding_search(query, &model) {
                for (path, heading, content, score) in scored {
                    emb_scores.insert(format!("{path}#{heading}"), (score, content));
                }
            }
        }

        if !emb_scores.is_empty() {
            let fts_keys: std::collections::HashSet<String> = fts
                .iter()
                .map(|h| {
                    format!(
                        "{}#{}",
                        h["path"].as_str().unwrap_or(""),
                        h["heading"].as_str().unwrap_or("")
                    )
                })
                .collect();
            let mut merged: Vec<(f64, Value)> = emb_scores
                .iter()
                .map(|(key, (score, content))| {
                    let bonus = if fts_keys.contains(key) { 0.25 } else { 0.0 };
                    let (path, heading) = key.split_once('#').unwrap_or((key.as_str(), ""));
                    let snippet: String = content.chars().take(300).collect();
                    (
                        score + bonus,
                        json!({"path": path, "heading": heading, "snippet": snippet, "score": score + bonus, "via": "embedding+fts"}),
                    )
                })
                .collect();
            merged.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            hits = merged.into_iter().map(|(_, v)| v).take(limit).collect();
        } else {
            hits = fts
                .iter()
                .take(limit)
                .map(|h| {
                    let mut v = h.clone();
                    v["via"] = json!("fts5");
                    v
                })
                .collect();
        }

        // Optional rerank pass over the current candidates.
        if let Some(model) = self
            .cfg()
            .memory
            .rerank_model
            .clone()
            .filter(|m| !m.is_empty())
        {
            if hits.len() > 1 {
                if let Ok(reranked) = self.rerank_hits(query, &model, &hits, limit) {
                    hits = reranked;
                }
            }
        }
        Ok(hits)
    }

    fn embedding_search(
        &self,
        query: &str,
        model: &str,
    ) -> Result<Vec<(String, String, String, f64)>> {
        let provider_name = self
            .cfg()
            .memory
            .embedding_provider
            .clone()
            .or_else(|| self.registry().first_supporting("embeddings"))
            .ok_or_else(|| anyhow::anyhow!("sem provedor de embeddings"))?;
        let provider = self
            .registry()
            .get(&provider_name)
            .ok_or_else(|| anyhow::anyhow!("provedor '{provider_name}' não configurado"))?;
        let qvecs = provider
            .embeddings(model, &[query.to_string()])
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let qvec = qvecs
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("embedding vazio"))?;
        let rows = self.store.lock().unwrap().embeddings(model, 5000)?;
        let mut scored: Vec<(String, String, String, f64)> = rows
            .into_iter()
            .filter_map(|(_id, path, heading, content, vec)| {
                let score = cosine(&qvec, &vec)?;
                Some((path, heading, content, score))
            })
            .collect();
        scored.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
        Ok(scored)
    }

    fn rerank_hits(
        &self,
        query: &str,
        model: &str,
        hits: &[Value],
        limit: usize,
    ) -> Result<Vec<Value>> {
        let provider_name = self
            .cfg()
            .memory
            .rerank_provider
            .clone()
            .or_else(|| self.registry().first_supporting("rerank"))
            .ok_or_else(|| anyhow::anyhow!("sem provedor de rerank"))?;
        let provider = self
            .registry()
            .get(&provider_name)
            .ok_or_else(|| anyhow::anyhow!("provedor '{provider_name}' não configurado"))?;
        let docs: Vec<String> = hits
            .iter()
            .map(|h| {
                format!(
                    "{} {}",
                    h["heading"].as_str().unwrap_or(""),
                    h["snippet"].as_str().unwrap_or("")
                )
            })
            .collect();
        let ranked = provider
            .rerank(model, query, &docs, limit)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut out = Vec::new();
        for hit in ranked {
            if let Some(h) = hits.get(hit.index) {
                let mut v = h.clone();
                v["score"] = json!(hit.score);
                v["via"] = json!("rerank");
                out.push(v);
            }
        }
        Ok(out)
    }

    pub fn doctor(&self) -> Value {
        let counts = self
            .store
            .lock()
            .unwrap()
            .counts()
            .unwrap_or_else(|_| json!({}));
        let (mem_files, mem_chunks) = self.store.lock().unwrap().memory_stats().unwrap_or((0, 0));
        let providers: Vec<Value> = self
            .registry()
            .info()
            .into_iter()
            .map(|mut p| {
                let name = p["name"].as_str().unwrap_or("").to_string();
                let has_key = self
                    .cfg()
                    .providers
                    .iter()
                    .find(|c| c.name == name)
                    .map(|c| c.kind == "mock" || c.api_key.is_some() || c.kind == "ollama")
                    .unwrap_or(false);
                p["configured_secret"] = json!(has_key);
                p
            })
            .collect();
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "pid": std::process::id(),
            "socket": self.socket.display().to_string(),
            "socket_exists": self.socket.exists(),
            "uptime_secs": self.started.elapsed().as_secs(),
            "workspace": self.workspace().display().to_string(),
            "workspace_exists": self.workspace().exists(),
            "db": kai_client::paths::db_path().display().to_string(),
            "counts": counts,
            "memory": {"files": mem_files, "chunks": mem_chunks,
                        "dirs": self.cfg().memory_dirs().iter().map(|d| d.display().to_string()).collect::<Vec<_>>(),
                        "embedding_model": self.cfg().memory.embedding_model,
                        "embeddings_indexed": self.cfg().memory.embedding_model.as_ref()
                            .map(|m| self.store.lock().unwrap().embedding_count(m).unwrap_or(0)).unwrap_or(0),
                        "rerank_model": self.cfg().memory.rerank_model},
            "skills": self.skills.lock().unwrap().len(),
            "providers": providers,
            "mcp_servers": self.mcp.lock().unwrap().server_names(),
            "mcp_pending": self.mcp.lock().unwrap().pending_json(),
            "shell": {
                "sandbox_bwrap": self.cfg().shell.sandbox_bwrap,
                "sandbox_network": self.cfg().shell.sandbox_network,
                "mode": if self.cfg().shell.sandbox_bwrap { "bubblewrap opt-in (home RO exceto workspace)" } else { "sem sandbox (política/auditoria; não é sandbox)" },
            },
            "warnings": self.warnings.lock().unwrap().clone(),
            "policy_rules": self.cfg().policy.rules.len(),
            "token_opt": self.token_opt_status(),
            "routing": {
                "default_chain": self.registry().router.default_chain,
                "local_chain": self.registry().router.local_chain,
                "rules": self.registry().router.rules.iter().map(|r| serde_json::json!({
                    "task_type": r.task_type, "needs_tools": r.needs_tools, "chain": r.chain
                })).collect::<Vec<_>>(),
                "decision": {
                    "enabled": self.registry().decision.enabled,
                    "provider": self.registry().decision.provider,
                    "model": self.registry().decision.model,
                    "instructions": self.registry().decision.instructions,
                    "min_confidence": self.registry().decision.min_confidence,
                    "cache_secs": self.registry().decision.cache_secs,
                    "fallback_route": self.registry().decision.fallback_route,
                    "routes": self.registry().decision.routes.iter().map(|r| serde_json::json!({
                        "name": r.name, "description": r.description, "chain": r.chain,
                        "guards": {
                            "task_type": r.task_type, "only_local": r.only_local,
                            "needs_tools": r.needs_tools, "needs_vision": r.needs_vision,
                            "needs_audio_input": r.needs_audio_input,
                            "needs_image_output": r.needs_image_output
                        }
                    })).collect::<Vec<_>>(),
                }
            },
        })
    }

    pub fn new_connection_id(&self) -> u64 {
        self.conn_seq.fetch_add(1, Ordering::SeqCst)
    }
}

fn build_registry(cfg: &Config, warnings: &mut Vec<String>) -> Registry {
    let mut reg = Registry::new();
    for p in &cfg.providers {
        let model = p.model.clone().unwrap_or_default();
        let static_models: Vec<kai_providers::ModelInfo> =
            p.models.iter().map(|m| m.to_info()).collect();
        let extra_headers: Vec<(String, String)> = p
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let kind = p.kind.trim().to_lowercase();

        if kind == "mock" {
            reg.add(Arc::new(MockProvider::new(p.name.clone())) as Arc<dyn Provider>);
            continue;
        }
        if kind == "openrouter" {
            let base = p
                .base_url
                .clone()
                .unwrap_or_else(|| "https://openrouter.ai/api/v1".to_string());
            let (key, ok) = resolve_key(p, "openrouter", &["OPENROUTER_API_KEY"], warnings);
            if !ok {
                warnings.push(format!(
                    "provedor '{}': chave OpenRouter não resolvida (secret://openrouter)",
                    p.name
                ));
            }
            let routing = p.routing.as_ref().map(|r| r.to_json());
            let mut prov = OpenRouter::new(
                p.name.clone(),
                base,
                key,
                model.clone(),
                p.referer.clone(),
                p.title.clone(),
                routing,
            );
            if !extra_headers.is_empty() {
                prov.inner.extra_headers.extend(extra_headers.clone());
            }
            if !static_models.is_empty() {
                prov.inner.static_models = static_models.clone();
            }
            reg.add(Arc::new(prov) as Arc<dyn Provider>);
            continue;
        }

        let preset = kai_providers::presets::preset(&kind);
        let Some(preset) = preset else {
            warnings.push(format!(
                "provedor '{}': tipo desconhecido '{kind}' (use openai|openrouter|anthropic|gemini|ollama|ollama-cloud|opencode-go|minimax|kimi|claude-agent|mock)",
                p.name
            ));
            continue;
        };
        let (key, ok) = resolve_key(p, preset.id, preset.key_envs, warnings);
        if !ok && preset.auth != kai_providers::presets::AuthHint::None {
            warnings.push(format!(
                "provedor '{}': chave de {} não encontrada (api_key: secret://{} ou env {:?})",
                p.name, preset.id, preset.id, preset.key_envs
            ));
        }
        let auth = kai_providers::auth_style(p.auth.as_deref(), preset.auth);
        let base = p
            .base_url
            .clone()
            .unwrap_or_else(|| preset.base_url.to_string());

        match preset.protocol {
            kai_providers::presets::Protocol::OpenAi => {
                let mut prov = OpenAiCompat::new(p.name.clone(), base, key, model.clone());
                prov.auth = auth;
                prov.extra_headers.extend(extra_headers.clone());
                if !static_models.is_empty() {
                    prov.static_models = static_models.clone();
                }
                if p.include_usage == Some(false) {
                    prov.include_usage = false;
                }
                reg.add(Arc::new(prov) as Arc<dyn Provider>);
            }
            kai_providers::presets::Protocol::Anthropic => {
                let mut prov = Anthropic::new(p.name.clone(), key, model.clone());
                prov.base_url = base;
                prov.auth = auth;
                prov.extra_headers.extend(extra_headers.clone());
                prov.static_models = static_models.clone();
                prov.models_url = p.models_url();
                reg.add(Arc::new(prov) as Arc<dyn Provider>);
            }
        }
    }
    let (def, local, rules) = cfg.effective_route();
    reg.router = kai_providers::Router {
        default_chain: def,
        local_chain: local,
        rules,
    };
    if let Some(decision) = cfg.routing.decision.clone() {
        if decision.enabled {
            if decision.routes.is_empty() {
                warnings.push("routing.decision habilitado sem rotas; caindo nas regras".into());
            }
            if decision.provider.is_empty() {
                warnings.push(
                    "routing.decision sem `provider`; usando o primeiro provedor de decisions"
                        .into(),
                );
            }
        }
        // Mesmo desligado, o registry guarda as rotas configuradas para que
        // doctor/config.get mostrem o que a tela de roteamento salvou;
        // `route_turn` continua ignorando quando `enabled` é falso.
        reg.decision = decision;
    }
    reg
}

/// Resolve a key: explicit `api_key` (secret:// or env:// or literal), then the
/// preset's environment variables, then the generic `KAI_SECRET_<PRESET>`.
fn resolve_key(
    p: &crate::config::ProviderCfg,
    preset_id: &str,
    envs: &[&str],
    warnings: &mut Vec<String>,
) -> (String, bool) {
    if let Some(spec) = p.api_key.as_deref() {
        if !spec.is_empty() {
            let (k, ok) = resolve_secret(Some(spec));
            if ok {
                return (k, true);
            }
            warnings.push(format!(
                "provedor '{}': api_key '{}' não resolveu",
                p.name, spec
            ));
        }
    }
    for env in envs {
        if let Ok(v) = std::env::var(env) {
            if !v.trim().is_empty() {
                return (v, true);
            }
        }
    }
    let (k, ok) = resolve_secret(Some(&format!("secret://{preset_id}")));
    (k, ok)
}

/// Binário do Secret Service. `KAI_SECRET_TOOL` sobrescreve (testes usam um falso).
pub(crate) fn secret_tool_bin() -> std::ffi::OsString {
    std::env::var_os("KAI_SECRET_TOOL")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "secret-tool".into())
}

/// Chave efetivamente resolvida para um provedor, usada só para mascarar
/// mensagens de erro (nunca é devolvida nem registrada).
pub(crate) fn resolved_key_for(p: &crate::config::ProviderCfg) -> Option<String> {
    let kind = p.kind.trim().to_lowercase();
    let mut ignored = Vec::new();
    let (key, ok) = if kind == "openrouter" {
        resolve_key(p, "openrouter", &["OPENROUTER_API_KEY"], &mut ignored)
    } else {
        let preset = kai_providers::presets::preset(&kind)?;
        resolve_key(p, preset.id, preset.key_envs, &mut ignored)
    };
    (ok && !key.is_empty()).then_some(key)
}

/// `secret://name` -> Secret Service / env, `env://VAR` -> env, anything else
/// is treated as a literal (and only recommended for throwaway local setups).
pub(crate) fn resolve_secret(spec: Option<&str>) -> (String, bool) {
    let Some(spec) = spec else {
        return (String::new(), false);
    };
    if let Some(name) = spec.strip_prefix("secret://") {
        let env_key = format!(
            "KAI_SECRET_{}",
            name.to_uppercase().replace(['-', '.'], "_")
        );
        if let Ok(v) = std::env::var(&env_key) {
            if !v.is_empty() {
                return (v, true);
            }
        }
        let out = std::process::Command::new(secret_tool_bin())
            .args(["lookup", "service", "kai", "name", name])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        if let Ok(o) = out {
            if o.status.success() {
                let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !v.is_empty() {
                    return (v, true);
                }
            }
        }
        return (String::new(), false);
    }
    if let Some(var) = spec.strip_prefix("env://") {
        return match std::env::var(var) {
            Ok(v) if !v.is_empty() => (v, true),
            _ => (String::new(), false),
        };
    }
    (spec.to_string(), true)
}

pub fn cosine(a: &[f32], b: &[f32]) -> Option<f64> {
    if a.is_empty() || a.len() != b.len() {
        return None;
    }
    let dot: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| (*x as f64) * (*y as f64))
        .sum();
    let na: f64 = a.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
    let nb: f64 = b.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
    if na == 0.0 || nb == 0.0 {
        return None;
    }
    Some(dot / (na * nb))
}

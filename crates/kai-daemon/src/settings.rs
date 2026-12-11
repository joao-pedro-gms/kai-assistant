//! Configuração e segredos pelo protocolo (`config.*`, `provider.presets`,
//! `provider.test`, `secret.*`, `daemon.reload`, `audit.list`).
//!
//! Regras (ADR-0004/0008, falha fechada):
//! - Leitura nunca devolve valor de segredo: `api_key` vira `api_key_ref`,
//!   cabeçalhos e `env` de servidores MCP só aparecem pelos nomes.
//! - Toda gravação lê o YAML atual, altera só a chave pedida, valida o
//!   `Config` inteiro (e o registry), grava atômico com backup `.bak` e
//!   permissão 0600, audita sem valores e recarrega ao vivo.
//! - Segredos vão ao Secret Service pelo STDIN do `secret-tool`, nunca por
//!   argv, log, erro, auditoria ou resposta.

use crate::app::{resolve_secret, resolved_key_for, secret_tool_bin, App, Live};
use crate::config::{
    Config, DaemonCfg, LimitsCfg, MediaCfg, MemoryCfg, ProjectCfg, ProviderCfg, RoutingCfg,
    TokenOptCfg,
};
use anyhow::{anyhow, bail, Context, Result};
use kai_policy::{Policy, ProposedAction, Rule};
use kai_providers::presets::{AuthHint, Protocol};
use kai_providers::{normalize_reasoning_effort, DecisionRouter};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

/// Tamanho máximo aceito para um segredo.
pub const MAX_SECRET_BYTES: usize = 8 * 1024;
/// Seções editáveis por `config.section_set`.
pub const SECTIONS: &[&str] = &[
    "limits",
    "media",
    "memory",
    "token_opt",
    "daemon",
    "routing",
    "workspace",
];

const PROVIDER_FIELDS: &[&str] = &[
    "name",
    "kind",
    "base_url",
    "model",
    "api_key",
    "auth",
    "headers",
    "models",
    "include_usage",
    "referer",
    "title",
    "routing",
];

const RULE_FIELDS: &[&str] = &[
    "tool",
    "contains",
    "starts_with",
    "path_prefix",
    "domain",
    "effect",
    "reason",
];

// ---------------------------------------------------------------- validação

/// `[a-z0-9._-]{1,64}`.
pub fn valid_secret_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn require_secret_name(name: &str) -> Result<()> {
    if valid_secret_name(name) {
        Ok(())
    } else {
        bail!("nome de segredo inválido: use [a-z0-9._-], de 1 a 64 caracteres")
    }
}

fn valid_env_var(var: &str) -> bool {
    !var.is_empty()
        && var.len() <= 128
        && !var.as_bytes()[0].is_ascii_digit()
        && var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Referência exibível de uma `api_key`: a própria referência, `literal` ou `""`.
pub fn api_key_ref(spec: Option<&str>) -> String {
    match spec.map(str::trim) {
        None | Some("") => String::new(),
        Some(s) if s.starts_with("secret://") || s.starts_with("env://") => s.to_string(),
        Some(_) => "literal".to_string(),
    }
}

/// Aceita só vazio, `secret://nome` ou `env://VAR`. Nunca ecoa o valor recebido.
pub(crate) fn validate_api_key(spec: &str) -> Result<()> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Ok(());
    }
    if let Some(name) = spec.strip_prefix("secret://") {
        return require_secret_name(name).map_err(|_| {
            anyhow!("api_key: secret://<nome> com nome inválido ([a-z0-9._-]{{1,64}})")
        });
    }
    if let Some(var) = spec.strip_prefix("env://") {
        if valid_env_var(var) {
            return Ok(());
        }
        bail!("api_key: env://<VAR> com nome de variável inválido");
    }
    bail!(
        "api_key literal recusada: guarde a chave com secret.set e use secret://<nome>, \
         ou use env://<VAR>"
    )
}

pub(crate) fn kind_known(kind: &str) -> bool {
    matches!(kind, "openrouter" | "mock") || kai_providers::presets::preset(kind).is_some()
}

pub(crate) fn validate_auth(auth: &str) -> Result<()> {
    if auth.trim().is_empty() {
        return Ok(());
    }
    match kai_providers::AuthStyle::parse(auth) {
        Some(kai_providers::AuthStyle::Header(h))
            if h.is_empty() || !h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            bail!("auth inválido: nome de cabeçalho vazio ou com caracteres inválidos")
        }
        Some(_) => Ok(()),
        None => bail!("auth inválido: use bearer, api_key, none ou header:<Nome>"),
    }
}

pub(crate) fn validate_provider_name(name: &str) -> Result<()> {
    if name.is_empty() {
        bail!("nome do provedor vazio");
    }
    if name.chars().count() > 64 || name.chars().any(|c| c.is_control()) {
        bail!("nome do provedor inválido (até 64 caracteres, sem controle)");
    }
    Ok(())
}

/// Faixas absurdas de `limits` são recusadas com mensagem clara (sem pânico).
/// Os defaults novos estão todos dentro das faixas; configs antigas com os
/// valores anteriores (16 passos, 24_000, 4_096, 200_000) também passam.
pub(crate) fn validate_limits(limits: &LimitsCfg) -> Result<()> {
    if !(1..=8).contains(&limits.max_subagents) {
        bail!(
            "limits.max_subagents deve estar entre 1 e 8 (recebido {})",
            limits.max_subagents
        );
    }
    if !(1..=64).contains(&limits.subagent_max_steps) {
        bail!(
            "limits.subagent_max_steps deve estar entre 1 e 64 (recebido {})",
            limits.subagent_max_steps
        );
    }
    if !(1..=256).contains(&limits.max_steps) {
        bail!(
            "limits.max_steps deve estar entre 1 e 256 (recebido {})",
            limits.max_steps
        );
    }
    if !(256..=65_536).contains(&limits.max_tokens_per_call) {
        bail!(
            "limits.max_tokens_per_call deve estar entre 256 e 65536 (recebido {})",
            limits.max_tokens_per_call
        );
    }
    if limits.budget_tokens < 10_000 {
        bail!(
            "limits.budget_tokens deve ser ao menos 10000 (recebido {})",
            limits.budget_tokens
        );
    }
    if limits.compact_at_tokens < 1_000 {
        bail!(
            "limits.compact_at_tokens deve ser ao menos 1000 (recebido {})",
            limits.compact_at_tokens
        );
    }
    Ok(())
}

/// Validações que o `Config` sozinho não garante.
pub(crate) fn validate_config(cfg: &Config) -> Result<()> {
    validate_limits(&cfg.limits)?;
    if cfg.providers.is_empty() {
        bail!("a configuração precisa de ao menos um provedor");
    }
    let mut seen = std::collections::HashSet::new();
    for p in &cfg.providers {
        validate_provider_name(p.name.trim())?;
        if !seen.insert(p.name.as_str()) {
            bail!("provedor duplicado na configuração: {}", p.name);
        }
        if let Some(api_key) = p.api_key.as_deref() {
            if !api_key.trim().is_empty() {
                validate_api_key(api_key)?;
            }
        }
    }
    for (i, r) in cfg.policy.rules.iter().enumerate() {
        check_rule(i, r)?;
    }
    let mut project_names = std::collections::HashSet::new();
    for p in &cfg.projects {
        if !valid_secret_name(&p.name) {
            bail!(
                "nome de projeto inválido: '{}' (use [a-z0-9._-], de 1 a 64 caracteres)",
                p.name
            );
        }
        if !project_names.insert(p.name.as_str()) {
            bail!("projeto duplicado na configuração: {}", p.name);
        }
        let path = crate::config::expand_home(&p.path);
        if !path.is_dir() {
            bail!(
                "projeto '{}' não é um diretório existente: {}",
                p.name,
                path.display()
            );
        }
    }
    if let Some(active) = &cfg.active_project {
        if !project_names.contains(active.as_str()) {
            bail!("active_project aponta para projeto inexistente: {active}");
        }
    }
    if let Some(decision) = &cfg.routing.decision {
        validate_decision(decision)?;
    }
    Ok(())
}

/// Valida o roteador por modelo de decisão: esforços conhecidos, rotas
/// nomeadas sem duplicata, fallback existente e confiança no intervalo.
/// Provedor/modelo ausentes são permitidos (o runtime cai para as regras),
/// mas um roteador habilitado precisa de um modelo para consultar.
fn validate_decision(d: &DecisionRouter) -> Result<()> {
    if !(0.0..=1.0).contains(&d.min_confidence) || !d.min_confidence.is_finite() {
        bail!("routing.decision.min_confidence deve estar entre 0 e 1");
    }
    if d.cache_secs > 86_400 {
        bail!("routing.decision.cache_secs deve ser no máximo 86400");
    }
    let mut efforts = std::collections::HashSet::new();
    for effort in &d.efforts {
        let normalized = normalize_reasoning_effort(effort)
            .ok_or_else(|| anyhow!("routing.decision.efforts: esforço desconhecido '{effort}'"))?;
        if !efforts.insert(normalized) {
            bail!("routing.decision.efforts tem duplicata: '{effort}'");
        }
    }
    if let Some(default) = &d.default_effort {
        let default = normalize_reasoning_effort(default)
            .ok_or_else(|| anyhow!("routing.decision.default_effort desconhecido: '{default}'"))?;
        if d.efforts.is_empty() {
            bail!("routing.decision.default_effort exige efforts não vazio");
        }
        if !d
            .efforts
            .iter()
            .any(|e| normalize_reasoning_effort(e).as_deref() == Some(default.as_str()))
        {
            bail!("routing.decision.default_effort precisa estar em efforts");
        }
    }
    if d.enabled && d.model.trim().is_empty() {
        bail!("routing.decision.enabled exige model");
    }
    let mut names = std::collections::HashSet::new();
    for route in &d.routes {
        let name = route.name.trim();
        if name.is_empty() {
            bail!("routing.decision.routes: toda rota precisa de name");
        }
        if !names.insert(name.to_string()) {
            bail!("routing.decision.routes tem nome duplicado: '{name}'");
        }
        if let Some(effort) = &route.effort {
            normalize_reasoning_effort(effort)
                .ok_or_else(|| anyhow!("rota '{name}': effort desconhecido '{effort}'"))?;
        }
    }
    if let Some(fallback) = &d.fallback_route {
        if !names.contains(fallback.trim()) {
            bail!("routing.decision.fallback_route não existe nas rotas: '{fallback}'");
        }
    }
    Ok(())
}

fn check_rule(i: usize, r: &Rule) -> Result<()> {
    let effect = r.effect.trim().to_lowercase();
    if !matches!(effect.as_str(), "allow" | "ask" | "deny") {
        bail!("effect inválido na regra {}: use allow, ask ou deny", i + 1);
    }
    let has_matcher = r.tool.is_some()
        || r.contains.is_some()
        || r.starts_with.is_some()
        || r.path_prefix.is_some()
        || r.domain.is_some();
    if effect == "allow" && !has_matcher {
        bail!(
            "regra {} com effect allow sem nenhum critério (tool, contains, starts_with, \
             path_prefix, domain) liberaria tudo; recusada",
            i + 1
        );
    }
    Ok(())
}

/// Regras vindas do cliente: campos conhecidos, `effect` obrigatório e válido.
pub(crate) fn parse_rules(v: &Value) -> Result<Vec<Rule>> {
    let arr = v
        .as_array()
        .ok_or_else(|| anyhow!("rules deve ser uma lista"))?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| anyhow!("regra {} não é um objeto", i + 1))?;
        if let Some(k) = obj.keys().find(|k| !RULE_FIELDS.contains(&k.as_str())) {
            bail!("campo desconhecido na regra {}: {k}", i + 1);
        }
        if !obj.contains_key("effect") {
            bail!("regra {} sem effect (allow, ask ou deny)", i + 1);
        }
        let mut rule: Rule = serde_json::from_value(item.clone())
            .map_err(|e| anyhow!("regra {} inválida: {e}", i + 1))?;
        rule.effect = rule.effect.trim().to_lowercase();
        check_rule(i, &rule)?;
        out.push(rule);
    }
    Ok(out)
}

/// Desserializa `v` como `T` e recusa chaves que `T` não conhece.
pub(crate) fn check_strict<T: DeserializeOwned + Serialize>(
    section: &str,
    v: &Value,
) -> Result<()> {
    if !v.is_object() {
        bail!("valor de {section} deve ser um objeto");
    }
    let parsed: T = serde_json::from_value(v.clone())
        .map_err(|e| anyhow!("valor inválido para {section}: {e}"))?;
    let back = serde_json::to_value(&parsed)?;
    let mut unknown = Vec::new();
    unknown_keys(v, &back, section, &mut unknown);
    if !unknown.is_empty() {
        bail!("campo desconhecido: {}", unknown.join(", "));
    }
    Ok(())
}

fn unknown_keys(input: &Value, known: &Value, path: &str, out: &mut Vec<String>) {
    match (input, known) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in a {
                let p = format!("{path}.{k}");
                match b.get(k) {
                    Some(kv) => unknown_keys(v, kv, &p, out),
                    None => out.push(p),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                unknown_keys(x, y, &format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

fn to_yaml(v: &Value) -> Result<serde_yaml::Value> {
    Ok(serde_yaml::to_value(v)?)
}

fn ykey(k: &str) -> serde_yaml::Value {
    serde_yaml::Value::String(k.to_string())
}

fn root_map(doc: &mut serde_yaml::Value) -> Result<&mut serde_yaml::Mapping> {
    if doc.is_null() {
        *doc = serde_yaml::Value::Mapping(Default::default());
    }
    doc.as_mapping_mut()
        .ok_or_else(|| anyhow!("o arquivo de configuração não é um mapa YAML"))
}

/// Garante `doc[key]` como mapa e o devolve.
fn child_map<'a>(
    map: &'a mut serde_yaml::Mapping,
    key: &str,
) -> Result<&'a mut serde_yaml::Mapping> {
    let entry = map
        .entry(ykey(key))
        .or_insert_with(|| serde_yaml::Value::Mapping(Default::default()));
    if entry.is_null() {
        *entry = serde_yaml::Value::Mapping(Default::default());
    }
    entry
        .as_mapping_mut()
        .ok_or_else(|| anyhow!("{key} não é um mapa no arquivo de configuração"))
}

// ---------------------------------------------------------------- gravação

pub struct WriteOutcome {
    pub warnings: Vec<String>,
    pub restart_required: Vec<String>,
}

impl WriteOutcome {
    fn json(&self) -> Value {
        json!({
            "ok": true,
            "reloaded": true,
            "warnings": self.warnings,
            "restart_required": self.restart_required,
        })
    }
}

fn config_path_or_fail(app: &App) -> Result<std::path::PathBuf> {
    app.config_path().ok_or_else(|| {
        anyhow!("daemon sem arquivo de configuração conhecido; gravação de configuração recusada")
    })
}

/// Lê → altera → valida → grava atômico → audita → recarrega.
fn write_config(
    app: &App,
    actor: &str,
    method: &str,
    item: &str,
    mutate: impl FnOnce(&mut serde_yaml::Value) -> Result<()>,
) -> Result<WriteOutcome> {
    let _guard = app.config_write.lock().unwrap_or_else(|e| e.into_inner());
    let path = config_path_or_fail(app)?;
    let old_text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(anyhow!("não consegui ler {}: {e}", path.display())),
    };
    let mut doc: serde_yaml::Value = if old_text.trim().is_empty() {
        serde_yaml::Value::Mapping(Default::default())
    } else {
        serde_yaml::from_str(&old_text)
            .map_err(|e| anyhow!("configuração atual ilegível ({}): {e}", path.display()))?
    };
    root_map(&mut doc)?;
    mutate(&mut doc)?;
    let new_text = serde_yaml::to_string(&doc)?;
    let cfg: Config = serde_yaml::from_str(&new_text)
        .map_err(|e| anyhow!("configuração resultante inválida: {e}"))?;
    validate_config(&cfg)?;
    let mut warnings = Vec::new();
    let live = Live::build(cfg, &mut warnings);
    atomic_write(&path, &new_text, &old_text)?;
    {
        let mut st = app.store.lock().unwrap();
        let _ = st.audit(
            actor,
            "",
            "config.write",
            &json!({"method": method, "item": item, "path": path.display().to_string()}),
        );
    }
    let restart_required = app.apply_live(live, warnings.clone());
    Ok(WriteOutcome {
        warnings,
        restart_required,
    })
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("gravar {}", path.display()))?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// Backup `<arquivo>.bak`, depois tmp + rename no mesmo diretório (0600).
fn atomic_write(path: &Path, new_text: &str, old_text: &str) -> Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let fname = path
        .file_name()
        .ok_or_else(|| anyhow!("caminho de configuração sem nome de arquivo"))?
        .to_string_lossy()
        .to_string();
    if path.exists() {
        write_private(&dir.join(format!("{fname}.bak")), old_text)?;
    }
    let tmp = dir.join(format!(".{fname}.tmp-{}", std::process::id()));
    write_private(&tmp, new_text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

// ---------------------------------------------------------------- métodos

pub fn config_get(app: &App) -> Value {
    let live = app.live();
    let cfg = &live.cfg;
    let providers: Vec<Value> = cfg.providers.iter().map(provider_view).collect();
    let mcp_servers: Vec<Value> = cfg
        .mcp_servers
        .iter()
        .map(|m| {
            let mut env_keys: Vec<&String> = m.env.keys().collect();
            env_keys.sort();
            json!({"name": m.name, "command": m.command, "args": m.args, "env_keys": env_keys})
        })
        .collect();
    json!({
        "path": app.config_path().map(|p| p.display().to_string()),
        "workspace": cfg.workspace,
        "projects": cfg.projects,
        "active_project": cfg.active_project,
        "workspace_path": live.workspace.display().to_string(),
        "providers": providers,
        "policy": {"rules": cfg.policy.rules},
        "routing": cfg.routing,
        "limits": cfg.limits,
        "media": cfg.media,
        "memory": cfg.memory,
        "token_opt": cfg.token_opt,
        "daemon": cfg.daemon,
        "mcp": cfg.mcp,
        "mcp_servers": mcp_servers,
    })
}

fn provider_view(p: &ProviderCfg) -> Value {
    let mut header_names: Vec<&String> = p.headers.keys().collect();
    header_names.sort();
    json!({
        "name": p.name,
        "kind": p.kind,
        "base_url": p.base_url,
        "model": p.model,
        "api_key_ref": api_key_ref(p.api_key.as_deref()),
        "auth": p.auth,
        "header_names": header_names,
        "models": p.models,
        "include_usage": p.include_usage,
        "referer": p.referer,
        "title": p.title,
        "routing": p.routing,
    })
}

fn auth_str(a: AuthHint) -> &'static str {
    match a {
        AuthHint::Bearer => "bearer",
        AuthHint::ApiKey => "api_key",
        AuthHint::None => "none",
    }
}

fn secret_configured(name: &str) -> bool {
    !name.is_empty() && resolve_secret(Some(&format!("secret://{name}"))).1
}

pub fn presets() -> Value {
    let mut out: Vec<Value> = kai_providers::presets::all()
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "protocol": p.protocol.as_str(),
                "base_url": p.base_url,
                "key_envs": p.key_envs,
                "auth": auth_str(p.auth),
                "secret_name": p.id,
                "secret_configured": secret_configured(p.id),
            })
        })
        .collect();
    out.push(json!({
        "id": "openrouter",
        "protocol": Protocol::OpenAi.as_str(),
        "base_url": "https://openrouter.ai/api/v1",
        "key_envs": ["OPENROUTER_API_KEY"],
        "auth": "bearer",
        "secret_name": "openrouter",
        "secret_configured": secret_configured("openrouter"),
    }));
    out.push(json!({
        "id": "mock",
        "protocol": "mock",
        "base_url": "",
        "key_envs": [],
        "auth": "none",
        "secret_name": "",
        "secret_configured": false,
    }));
    Value::Array(out)
}

pub fn provider_upsert(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let prov = p
        .get("provider")
        .and_then(|v| v.as_object())
        .ok_or_else(|| anyhow!("parâmetro 'provider' (objeto) obrigatório"))?;
    if let Some(k) = prov.keys().find(|k| !PROVIDER_FIELDS.contains(&k.as_str())) {
        bail!("campo desconhecido em provider: {k}");
    }
    let name = prov
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    validate_provider_name(&name)?;
    let kind = prov
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if !kind_known(&kind) {
        bail!("kind desconhecido: '{kind}' (veja provider.presets; também openrouter e mock)");
    }
    match prov.get("api_key") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => validate_api_key(s)?,
        Some(_) => bail!("api_key deve ser texto (secret://<nome> ou env://<VAR>)"),
    }
    if let Some(Value::String(a)) = prov.get("auth") {
        validate_auth(a)?;
    }

    let fields = prov.clone();
    let out = write_config(
        app,
        actor,
        kai_protocol::methods::CONFIG_PROVIDER_UPSERT,
        &name,
        |doc| {
            let root = root_map(doc)?;
            let list = root
                .entry(ykey("providers"))
                .or_insert_with(|| serde_yaml::Value::Sequence(vec![]));
            if list.is_null() {
                *list = serde_yaml::Value::Sequence(vec![]);
            }
            let seq = list
                .as_sequence_mut()
                .ok_or_else(|| anyhow!("providers não é uma lista no arquivo"))?;
            let hits: Vec<usize> = seq
                .iter()
                .enumerate()
                .filter(|(_, e)| e.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
                .map(|(i, _)| i)
                .collect();
            if hits.len() > 1 {
                bail!("provedor '{name}' aparece mais de uma vez no arquivo; corrija manualmente");
            }
            let idx = match hits.first() {
                Some(&i) => i,
                None => {
                    seq.push(serde_yaml::Value::Mapping(Default::default()));
                    seq.len() - 1
                }
            };
            let entry = seq[idx]
                .as_mapping_mut()
                .ok_or_else(|| anyhow!("entrada do provedor '{name}' não é um mapa"))?;
            for (k, v) in &fields {
                let remove =
                    v.is_null() || (k == "api_key" && v.as_str().map(str::trim) == Some(""));
                if remove {
                    entry.remove(ykey(k));
                    continue;
                }
                let value = match k.as_str() {
                    "name" => json!(name),
                    "kind" => json!(kind),
                    "api_key" => json!(v.as_str().unwrap_or("").trim()),
                    _ => v.clone(),
                };
                entry.insert(ykey(k), to_yaml(&value)?);
            }
            entry.insert(ykey("name"), ykey(&name));
            entry.insert(ykey("kind"), ykey(&kind));
            Ok(())
        },
    )?;
    Ok(out.json())
}

pub fn provider_remove(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let name = p
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    validate_provider_name(&name)?;
    let out = write_config(
        app,
        actor,
        kai_protocol::methods::CONFIG_PROVIDER_REMOVE,
        &name,
        |doc| {
            let root = root_map(doc)?;
            let seq = root
                .get_mut(ykey("providers"))
                .and_then(|v| v.as_sequence_mut())
                .ok_or_else(|| anyhow!("provedor não encontrado: {name}"))?;
            let before = seq.len();
            let remaining: Vec<serde_yaml::Value> = seq
                .iter()
                .filter(|e| e.get("name").and_then(|n| n.as_str()) != Some(name.as_str()))
                .cloned()
                .collect();
            if remaining.len() == before {
                bail!("provedor não encontrado: {name}");
            }
            if remaining.is_empty() {
                bail!("não é possível remover o último provedor; adicione outro antes");
            }
            *seq = remaining;
            Ok(())
        },
    )?;
    Ok(out.json())
}

pub fn policy_set(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let rules = parse_rules(p.get("rules").unwrap_or(&Value::Null))?;
    let item = format!("{} regra(s)", rules.len());
    let value = serde_json::to_value(&rules)?;
    let out = write_config(
        app,
        actor,
        kai_protocol::methods::CONFIG_POLICY_SET,
        &item,
        |doc| {
            let root = root_map(doc)?;
            let policy = child_map(root, "policy")?;
            policy.insert(ykey("rules"), to_yaml(&value)?);
            Ok(())
        },
    )?;
    Ok(out.json())
}

pub fn policy_preview(app: &App, p: &Value) -> Result<Value> {
    let tool = p
        .get("tool")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("parâmetro 'tool' obrigatório"))?;
    let args = p.get("args").cloned().unwrap_or_else(|| json!({}));
    let mut ctx = app.policy_context(kai_core::Profile::Interactive, None);
    if let Some(r) = p.get("rules").filter(|v| !v.is_null()) {
        ctx.rules = parse_rules(r)?;
    }
    let action = ProposedAction::from_tool(tool, &args)
        .map_err(|_| anyhow!("ferramenta desconhecida: {tool}"))?;
    let decision = Policy::classify(&action, &ctx);
    Ok(json!({
        "verdict": decision.verdict,
        "reason": decision.reason,
        "class": action.class,
        "target": action.target,
        "summary": action.summary,
    }))
}

pub fn section_set(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let section = p
        .get("section")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let value = p.get("value").cloned().unwrap_or(Value::Null);
    match section.as_str() {
        "workspace" => match &value {
            Value::Null => {}
            Value::String(s) if !s.trim().is_empty() => {}
            _ => bail!("workspace deve ser um caminho (texto) ou null"),
        },
        "limits" => {
            check_strict::<LimitsCfg>("limits", &value)?;
            let parsed: LimitsCfg = serde_json::from_value(value.clone())
                .map_err(|e| anyhow!("valor inválido para limits: {e}"))?;
            validate_limits(&parsed)?;
        }
        "media" => check_strict::<MediaCfg>("media", &value)?,
        "memory" => check_strict::<MemoryCfg>("memory", &value)?,
        "token_opt" => check_strict::<TokenOptCfg>("token_opt", &value)?,
        "routing" => check_strict::<RoutingCfg>("routing", &value)?,
        "daemon" => {
            check_strict::<DaemonCfg>("daemon", &value)?;
            if let Some(sock) = value.get("socket") {
                let current = json!(app.cfg().daemon.socket);
                if *sock != current {
                    bail!(
                        "daemon.socket não pode ser alterado por config.section_set; \
                         edite o arquivo e reinicie o daemon"
                    );
                }
            }
        }
        other => bail!(
            "seção não editável: '{other}' (use {})",
            SECTIONS.join(", ")
        ),
    }
    let out = write_config(
        app,
        actor,
        kai_protocol::methods::CONFIG_SECTION_SET,
        &section,
        |doc| {
            let root = root_map(doc)?;
            let mut new_value = to_yaml(&value)?;
            if section == "daemon" {
                // O socket nunca muda por aqui: preserva o que o arquivo já tinha.
                let old_socket = root
                    .get(ykey("daemon"))
                    .and_then(|d| d.get("socket"))
                    .cloned();
                if let (Some(sock), Some(m)) = (old_socket, new_value.as_mapping_mut()) {
                    m.insert(ykey("socket"), sock);
                }
            }
            if new_value.is_null() {
                root.remove(ykey(&section));
            } else {
                root.insert(ykey(&section), new_value);
            }
            Ok(())
        },
    )?;
    Ok(out.json())
}

// ---------------------------------------------------------------- projetos

fn project_view(cfg: &Config, p: &ProjectCfg) -> Value {
    json!({
        "name": p.name,
        "path": crate::config::expand_home(&p.path).display().to_string(),
        "active": cfg.active_project.as_deref() == Some(p.name.as_str()),
    })
}

fn project_names(cfg: &Config) -> String {
    if cfg.projects.is_empty() {
        "(nenhum projeto cadastrado)".to_string()
    } else {
        cfg.projects
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn required_str(p: &Value, key: &str) -> Result<String> {
    p.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| anyhow!("parâmetro '{key}' obrigatório"))
}

/// Resolve uma pasta de projeto existente para o caminho canônico em texto.
fn canonical_project_dir(raw: &str) -> Result<String> {
    let path = crate::config::expand_home(raw);
    let canon = path.canonicalize().map_err(|e| {
        anyhow!(
            "pasta de projeto acessível não encontrada: {} ({e})",
            path.display()
        )
    })?;
    if !canon.is_dir() {
        bail!("projeto precisa ser uma pasta: {}", canon.display());
    }
    Ok(canon.display().to_string())
}

fn set_projects(doc: &mut serde_yaml::Value, projects: &[ProjectCfg]) -> Result<()> {
    let root = root_map(doc)?;
    root.insert(ykey("projects"), to_yaml(&serde_json::to_value(projects)?)?);
    Ok(())
}

pub fn projects_list(app: &App) -> Value {
    let cfg = app.cfg();
    let projects: Vec<Value> = cfg.projects.iter().map(|p| project_view(&cfg, p)).collect();
    json!({
        "projects": projects,
        "active_project": cfg.active_project,
        "workspace": app.workspace().display().to_string(),
    })
}

pub fn project_add(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let raw_path = required_str(p, "path")?;
    let path = canonical_project_dir(&raw_path)?;
    let name = match p
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(n) => n.to_string(),
        None => Path::new(&path)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .filter(|n| !n.is_empty())
            .ok_or_else(|| anyhow!("não consegui derivar um nome da pasta {path}; use --name"))?,
    };
    if !valid_secret_name(&name) {
        bail!("nome de projeto inválido: '{name}' (use [a-z0-9._-], de 1 a 64 caracteres)");
    }
    let mut projects = app.cfg().projects.clone();
    if let Some(existing) = projects.iter_mut().find(|x| x.name == name) {
        existing.path = path.clone();
    } else {
        projects.push(ProjectCfg {
            name: name.clone(),
            path: path.clone(),
        });
    }
    let out = write_config(
        app,
        actor,
        kai_protocol::methods::PROJECT_ADD,
        &name,
        move |doc| set_projects(doc, &projects),
    )?;
    let cfg = app.cfg();
    let created = cfg
        .projects
        .iter()
        .find(|x| x.name == name)
        .map(|x| project_view(&cfg, x));
    let mut v = out.json();
    v["project"] = created.unwrap_or_else(|| json!({"name": name, "path": path}));
    Ok(v)
}

pub fn project_use(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let cfg = app.cfg();
    let arg = required_str(p, "name").or_else(|_| required_str(p, "path"))?;
    let chosen = cfg
        .projects
        .iter()
        .find(|x| x.name == arg)
        .map(|x| x.name.clone())
        .or_else(|| {
            let canon = canonical_project_dir(&arg).ok()?;
            cfg.projects
                .iter()
                .find(|x| crate::config::expand_home(&x.path).display().to_string() == canon)
                .map(|x| x.name.clone())
        })
        .ok_or_else(|| {
            anyhow!(
                "projeto não encontrado: '{arg}' (disponíveis: {})",
                project_names(&cfg)
            )
        })?;
    let active = chosen.clone();
    let out = write_config(
        app,
        actor,
        kai_protocol::methods::PROJECT_USE,
        &chosen,
        move |doc| {
            let root = root_map(doc)?;
            root.insert(ykey("active_project"), to_yaml(&json!(active))?);
            Ok(())
        },
    )?;
    let cfg = app.cfg();
    let mut v = out.json();
    v["active_project"] = json!(cfg.active_project);
    v["workspace"] = json!(app.workspace().display().to_string());
    Ok(v)
}

pub fn project_show(app: &App, p: &Value) -> Result<Value> {
    let cfg = app.cfg();
    let name = required_str(p, "name")
        .ok()
        .or_else(|| cfg.active_project.clone())
        .ok_or_else(|| {
            anyhow!(
                "nenhum projeto ativo e nenhum nome informado (disponíveis: {})",
                project_names(&cfg)
            )
        })?;
    let project = cfg
        .projects
        .iter()
        .find(|x| x.name == name)
        .ok_or_else(|| {
            anyhow!(
                "projeto não encontrado: '{name}' (disponíveis: {})",
                project_names(&cfg)
            )
        })?;
    Ok(project_view(&cfg, project))
}

pub fn project_remove(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let cfg = app.cfg();
    let name = required_str(p, "name")?;
    if !cfg.projects.iter().any(|x| x.name == name) {
        bail!(
            "projeto não encontrado: '{name}' (disponíveis: {})",
            project_names(&cfg)
        );
    }
    let was_active = cfg.active_project.as_deref() == Some(name.as_str());
    let mut projects = cfg.projects.clone();
    projects.retain(|x| x.name != name);
    let item = name.clone();
    let out = write_config(
        app,
        actor,
        kai_protocol::methods::PROJECT_REMOVE,
        &item,
        move |doc| {
            set_projects(doc, &projects)?;
            if was_active {
                root_map(doc)?.remove(ykey("active_project"));
            }
            Ok(())
        },
    )?;
    let mut v = out.json();
    v["removed"] = json!(name);
    v["active_project"] = json!(app.cfg().active_project);
    Ok(v)
}

const MAX_PROVIDER_MODELS: usize = 500;

/// Parâmetro opcional em texto: ausente/nulo/vazio vira `None`; outro tipo é erro.
fn optional_str_param(p: &Value, key: &str) -> Result<Option<String>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string()).filter(|x| !x.is_empty())),
        Some(_) => bail!("parâmetro '{key}' deve ser texto"),
    }
}

/// Resumo de uma linha do erro do provedor, sem o segredo resolvido e sem
/// despejar o corpo inteiro na resposta.
fn summarize_provider_error(raw: &str, secret: Option<&str>) -> String {
    let mut text = raw.to_string();
    if let Some(key) = secret.filter(|s| s.len() >= 4) {
        text = text.replace(key, "***");
    }
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let summary: String = collapsed.chars().take(240).collect();
    if summary.is_empty() {
        "erro desconhecido".to_string()
    } else {
        summary
    }
}

fn sort_and_cap_models(mut models: Vec<kai_providers::ModelInfo>) -> Vec<kai_providers::ModelInfo> {
    models.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.name.cmp(&b.name)));
    models.truncate(MAX_PROVIDER_MODELS);
    models
}

/// Filtro local aplicado só ao fallback de configuração (a API já filtra por
/// modalidade/query do seu jeito): modalidade em input/output ou `all`, e
/// query como substring case-insensitive de id/nome.
fn filter_models(
    models: Vec<kai_providers::ModelInfo>,
    modality: Option<&str>,
    query: Option<&str>,
) -> Vec<kai_providers::ModelInfo> {
    let modality = modality
        .map(|m| m.trim().to_lowercase())
        .filter(|m| !m.is_empty());
    let query = query
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
    let kept = models
        .into_iter()
        .filter(|m| {
            let mod_ok = modality.as_deref().is_none_or(|want| {
                want == "all"
                    || m.input_modalities
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(want))
                    || m.output_modalities
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(want))
            });
            let q_ok = query.as_deref().is_none_or(|q| {
                m.id.to_lowercase().contains(q) || m.name.to_lowercase().contains(q)
            });
            mod_ok && q_ok
        })
        .collect();
    sort_and_cap_models(kept)
}

/// `provider.models`: lista modelos do provedor vivo via API; se a API falhar
/// ou voltar vazia, cai para os modelos declarados na configuração
/// (`ProviderCfg.models`, tipados como `ModelCfg`) e, sem eles, devolve
/// `source:"none"` sem erro, para a UI cair no modo manual. Nunca expõe
/// chave/segredo: o erro vai resumido e mascarado.
pub fn provider_models(app: &App, p: &Value) -> Result<Value> {
    let name = required_str(p, "name")?;
    let modality = optional_str_param(p, "modality")?
        .map(|m| m.to_lowercase())
        .filter(|m| !m.is_empty());
    let query = optional_str_param(p, "query")?;
    let live = app.live();
    let provider = live
        .registry
        .get(&name)
        .ok_or_else(|| anyhow!("provedor não configurado: {name}"))?;
    let kind = provider.kind().to_string();
    let pcfg = live.cfg.providers.iter().find(|c| c.name == name);
    let secret = pcfg.and_then(resolved_key_for);

    let (listed, api_warning) = match provider.list_models(modality.as_deref(), query.as_deref()) {
        Ok(listed) if !listed.is_empty() => (Some(listed), None),
        Ok(_) => (
            None,
            Some("provedor não listou modelos via API".to_string()),
        ),
        Err(e) => (
            None,
            Some(format!(
                "listagem via API falhou: {}",
                summarize_provider_error(&e.to_string(), secret.as_deref())
            )),
        ),
    };

    let (models, source, warning): (Vec<kai_providers::ModelInfo>, &str, Option<String>) =
        if let Some(listed) = listed {
            (sort_and_cap_models(listed), "api", None)
        } else {
            let fallback = pcfg.map_or_else(Vec::new, |c| {
                filter_models(
                    c.models.iter().map(|m| m.to_info()).collect(),
                    modality.as_deref(),
                    query.as_deref(),
                )
            });
            let source = if fallback.is_empty() {
                "none"
            } else {
                "config"
            };
            (fallback, source, api_warning)
        };

    Ok(json!({
        "provider": name,
        "kind": kind,
        "models": serde_json::to_value(&models)?,
        "source": source,
        "warning": warning,
    }))
}

pub fn provider_test(app: &App, p: &Value) -> Result<Value> {
    let name = p
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let live = app.live();
    let provider = live
        .registry
        .get(&name)
        .ok_or_else(|| anyhow!("provedor não configurado: {name}"))?;
    let pcfg = live.cfg.providers.iter().find(|c| c.name == name);
    let secret = pcfg.and_then(resolved_key_for);
    let mask = |s: String| -> String {
        match &secret {
            Some(k) if k.len() >= 4 => s.replace(k.as_str(), "***"),
            _ => s,
        }
    };
    let start = Instant::now();
    let listed = provider.list_models(None, None);
    if let Ok(models) = &listed {
        if !models.is_empty() {
            return Ok(json!({
                "ok": true,
                "latency_ms": start.elapsed().as_millis() as u64,
                "detail": format!("{} modelo(s) listado(s)", models.len()),
            }));
        }
    }
    let model = pcfg
        .and_then(|c| c.model.clone())
        .filter(|m| !m.is_empty())
        .or_else(|| {
            live.registry
                .router
                .default_chain
                .iter()
                .find(|t| t.provider == name)
                .map(|t| t.model.clone())
        })
        .unwrap_or_default();
    let req = kai_providers::ChatRequest {
        model,
        messages: vec![kai_providers::Message::user("ping")],
        max_tokens: 8,
        ..Default::default()
    };
    let start = Instant::now();
    let res = provider.chat(&req, &mut |_| {});
    let latency_ms = start.elapsed().as_millis() as u64;
    Ok(match res {
        Ok(_) => json!({"ok": true, "latency_ms": latency_ms, "detail": "chat mínimo respondeu"}),
        Err(e) => json!({"ok": false, "latency_ms": latency_ms, "detail": mask(e.to_string())}),
    })
}

fn audit_secret(app: &App, actor: &str, method: &str, name: &str) {
    let mut st = app.store.lock().unwrap();
    let _ = st.audit(
        actor,
        "",
        "secret.write",
        &json!({"method": method, "name": name}),
    );
}

fn run_secret_tool(args: &[&str], stdin: Option<&str>) -> Result<()> {
    let mut child = Command::new(secret_tool_bin())
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("secret-tool indisponível (instale libsecret): {e}"))?;
    if let Some(data) = stdin {
        let mut pipe = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("secret-tool sem stdin"))?;
        pipe.write_all(data.as_bytes())?;
        drop(pipe);
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let mut err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if let Some(data) = stdin {
            if !data.is_empty() {
                err = err.replace(data, "***");
            }
        }
        let err: String = err.chars().take(200).collect();
        bail!(
            "secret-tool {} falhou (status {}){}",
            args.first().copied().unwrap_or(""),
            out.status.code().unwrap_or(-1),
            if err.is_empty() {
                String::new()
            } else {
                format!(": {err}")
            }
        );
    }
    Ok(())
}

pub fn secret_set(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
    require_secret_name(name)?;
    let value = match p.get("value") {
        Some(Value::String(s)) => s.as_str(),
        _ => bail!("parâmetro 'value' (texto) obrigatório"),
    };
    if value.is_empty() {
        bail!("valor do segredo vazio");
    }
    if value.len() > MAX_SECRET_BYTES {
        bail!("valor do segredo excede {MAX_SECRET_BYTES} bytes");
    }
    let label = format!("--label=kAI {name}");
    run_secret_tool(
        &["store", &label, "service", "kai", "name", name],
        Some(value),
    )?;
    audit_secret(app, actor, kai_protocol::methods::SECRET_SET, name);
    let warnings = app.rebuild_registry();
    Ok(json!({"ok": true, "configured": true, "warnings": warnings}))
}

pub fn secret_delete(app: &App, p: &Value, actor: &str) -> Result<Value> {
    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
    require_secret_name(name)?;
    run_secret_tool(&["clear", "service", "kai", "name", name], None)?;
    audit_secret(app, actor, kai_protocol::methods::SECRET_DELETE, name);
    let warnings = app.rebuild_registry();
    Ok(json!({"ok": true, "warnings": warnings}))
}

pub fn secret_status(p: &Value) -> Result<Value> {
    let names = p
        .get("names")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("parâmetro 'names' (lista) obrigatório"))?;
    if names.len() > 64 {
        bail!("no máximo 64 nomes por consulta");
    }
    let mut out = Map::new();
    for n in names {
        let name = n
            .as_str()
            .ok_or_else(|| anyhow!("names deve conter textos"))?;
        require_secret_name(name)?;
        out.insert(name.to_string(), json!(secret_configured(name)));
    }
    Ok(Value::Object(out))
}

pub fn reload(app: &App, actor: &str) -> Result<Value> {
    let _guard = app.config_write.lock().unwrap_or_else(|e| e.into_inner());
    let path = config_path_or_fail(app)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| anyhow!("não consegui ler {}: {e}", path.display()))?;
    let cfg: Config = serde_yaml::from_str(&text)
        .map_err(|e| anyhow!("configuração inválida em {}: {e}", path.display()))?;
    validate_config(&cfg)?;
    let mut warnings = Vec::new();
    let live = Live::build(cfg, &mut warnings);
    let restart_required = app.apply_live(live, warnings.clone());
    {
        let mut st = app.store.lock().unwrap();
        let _ = st.audit(
            actor,
            "",
            "config.reload",
            &json!({"path": path.display().to_string(), "restart_required": restart_required}),
        );
    }
    Ok(json!({"ok": true, "warnings": warnings, "restart_required": restart_required}))
}

pub fn audit_list(app: &App, p: &Value) -> Result<Value> {
    let limit = p
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(200)
        .clamp(1, 1000) as usize;
    let rows = app.store.lock().unwrap().audit_tail(limit)?;
    Ok(Value::Array(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_names_follow_the_contract() {
        for ok in ["openrouter", "a", "x.y_z-1", &"a".repeat(64)] {
            assert!(valid_secret_name(ok), "{ok}");
        }
        for bad in ["", "A", "a b", "a/b", "ç", &"a".repeat(65)] {
            assert!(!valid_secret_name(bad), "{bad}");
        }
    }

    #[test]
    fn api_key_ref_never_exposes_literals() {
        assert_eq!(api_key_ref(None), "");
        assert_eq!(api_key_ref(Some("")), "");
        assert_eq!(api_key_ref(Some("secret://x")), "secret://x");
        assert_eq!(api_key_ref(Some("env://X_Y")), "env://X_Y");
        assert_eq!(api_key_ref(Some("sk-123")), "literal");
    }

    #[test]
    fn api_key_validation_fails_closed() {
        assert!(validate_api_key("").is_ok());
        assert!(validate_api_key("secret://openrouter").is_ok());
        assert!(validate_api_key("env://OPENAI_API_KEY").is_ok());
        for bad in [
            "sk-abc",
            "secret://",
            "secret://A",
            "env://",
            "env://1X",
            "env://a-b",
        ] {
            let e = validate_api_key(bad).unwrap_err().to_string();
            assert!(!e.contains("sk-abc"), "{e}");
        }
    }

    #[test]
    fn validate_config_rejeita_api_key_literal_sem_ecoar() {
        let literal = "sk-LITERAL-NAO-PODE-VAZAR";
        let mut cfg = Config::default();
        cfg.providers[0].api_key = Some(literal.into());
        let err = validate_config(&cfg).unwrap_err();
        assert!(err.to_string().contains("api_key"), "{err}");
        assert!(!format!("{err:?}").contains(literal), "{err:?}");
        assert!(!err.to_string().contains(literal), "{err}");

        for ok in [
            None,
            Some(""),
            Some("secret://openrouter"),
            Some("env://X_Y"),
        ] {
            let mut cfg = Config::default();
            cfg.providers[0].api_key = ok.map(str::to_string);
            assert!(validate_config(&cfg).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn strict_sections_reject_unknown_keys() {
        assert!(check_strict::<LimitsCfg>("limits", &json!({"max_steps": 3})).is_ok());
        assert!(check_strict::<LimitsCfg>("limits", &json!({"max_stepz": 3})).is_err());
        assert!(check_strict::<LimitsCfg>("limits", &json!([])).is_err());
        assert!(check_strict::<RoutingCfg>(
            "routing",
            &json!({"default": [{"provider": "a", "model": "b", "x": 1}]})
        )
        .is_err());
    }

    #[test]
    fn limites_padrao_novos() {
        let d = LimitsCfg::default();
        assert_eq!(d.max_steps, 64);
        assert_eq!(d.compact_at_tokens, 64_000);
        assert_eq!(d.max_tokens_per_call, 8_192);
        assert_eq!(d.budget_tokens, 4_000_000);
        assert_eq!(d.max_repeats, 3);
        assert_eq!(d.keep_after_compaction, 4);
        assert_eq!(d.max_subagents, 6);
        assert_eq!(d.subagent_max_steps, 32);
        assert!(validate_limits(&d).is_ok());
        // Os campos novos são aceitos pelo check_strict derivado do struct.
        assert!(check_strict::<LimitsCfg>(
            "limits",
            &json!({"max_subagents": 2, "subagent_max_steps": 10})
        )
        .is_ok());
        assert!(check_strict::<LimitsCfg>("limits", &json!({"max_stepz": 3})).is_err());
    }

    #[test]
    fn limites_rejeitam_faixas_absurdas() {
        let rejeita = |campo: &str, mutar: &dyn Fn(&mut LimitsCfg)| {
            let mut limits = LimitsCfg::default();
            mutar(&mut limits);
            let err = validate_limits(&limits).unwrap_err().to_string();
            assert!(err.contains(campo), "{err}");
        };
        rejeita("max_subagents", &|l| l.max_subagents = 0);
        rejeita("max_subagents", &|l| l.max_subagents = 9);
        rejeita("subagent_max_steps", &|l| l.subagent_max_steps = 0);
        rejeita("subagent_max_steps", &|l| l.subagent_max_steps = 65);
        rejeita("max_steps", &|l| l.max_steps = 0);
        rejeita("max_steps", &|l| l.max_steps = 257);
        rejeita("max_tokens_per_call", &|l| l.max_tokens_per_call = 255);
        rejeita("max_tokens_per_call", &|l| l.max_tokens_per_call = 65_537);
        rejeita("budget_tokens", &|l| l.budget_tokens = 9_999);
        rejeita("compact_at_tokens", &|l| l.compact_at_tokens = 999);
        // Bordas válidas passam.
        let limits = LimitsCfg {
            max_subagents: 8,
            subagent_max_steps: 64,
            max_steps: 256,
            max_tokens_per_call: 65_536,
            budget_tokens: 10_000,
            compact_at_tokens: 1_000,
            ..Default::default()
        };
        assert!(validate_limits(&limits).is_ok());
    }

    #[test]
    fn provider_models_filtra_ordena_e_resume_sem_segredo() {
        let mk = |id: &str, input: &[&str], output: &[&str]| kai_providers::ModelInfo {
            id: id.to_string(),
            name: id.to_string(),
            input_modalities: input.iter().map(|s| s.to_string()).collect(),
            output_modalities: output.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let models = vec![
            mk("zeta", &["text"], &["text"]),
            mk("alfa-img", &["text"], &["image"]),
            mk("alfa", &["text", "image"], &["text"]),
        ];
        let filtrados = filter_models(models.clone(), Some("image"), Some("ALFA"));
        let ids: Vec<&str> = filtrados.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["alfa", "alfa-img"]);
        let todos = filter_models(models, None, None);
        let ids: Vec<&str> = todos.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["alfa", "alfa-img", "zeta"]);
        // O resumo nunca carrega a chave resolvida.
        let resumo = summarize_provider_error(
            "falhou com sk-secreto-123\n de novo",
            Some("sk-secreto-123"),
        );
        assert!(!resumo.contains("sk-secreto-123"), "{resumo}");
        assert!(resumo.contains("***"), "{resumo}");
        assert!(!resumo.contains('\n'), "{resumo}");
    }

    #[test]
    fn decision_router_validation_catches_bad_effort_and_routes() {
        use kai_providers::{DecisionRoute, DecisionRouter, RouteTarget};
        let route = |name: &str, effort: Option<&str>| DecisionRoute {
            name: name.into(),
            description: name.into(),
            chain: vec![RouteTarget {
                provider: "mock".into(),
                model: "mock".into(),
            }],
            effort: effort.map(str::to_string),
            ..Default::default()
        };
        let mut d = DecisionRouter {
            enabled: true,
            provider: "openrouter".into(),
            model: "typesafe/jev-1.13".into(),
            efforts: vec!["low".into(), "high".into()],
            default_effort: Some("low".into()),
            fallback_route: Some("chat".into()),
            routes: vec![route("coding", Some("high")), route("chat", None)],
            ..Default::default()
        };
        assert!(validate_decision(&d).is_ok());
        d.efforts.push("turbo".into());
        assert!(validate_decision(&d).is_err());
        d.efforts.pop();
        d.routes.push(route("coding", None));
        assert!(validate_decision(&d).is_err());
        d.routes.pop();
        d.default_effort = Some("max".into());
        assert!(validate_decision(&d).is_err());
        d.default_effort = Some("low".into());
        d.fallback_route = Some("nao-existe".into());
        assert!(validate_decision(&d).is_err());
        d.fallback_route = None;
        d.efforts.clear();
        assert!(validate_decision(&d).is_err(), "default sem efforts");
        d.efforts = vec!["low".into(), "high".into()];
        d.enabled = true;
        d.model.clear();
        assert!(validate_decision(&d).is_err());
        d.model = "m".into();
        d.provider.clear();
        assert!(validate_decision(&d).is_ok(), "provedor vazio = automático");
    }

    #[test]
    fn rules_need_valid_effect_and_known_fields() {
        assert!(parse_rules(&json!([{"tool": "shell.exec", "effect": "DENY"}])).is_ok());
        assert!(parse_rules(&json!([{"tool": "shell.exec", "effect": "talvez"}])).is_err());
        assert!(parse_rules(&json!([{"tool": "shell.exec"}])).is_err());
        assert!(parse_rules(&json!([{"effect": "allow"}])).is_err());
        assert!(parse_rules(&json!([{"effect": "ask"}])).is_ok());
        assert!(parse_rules(&json!([{"effect": "deny", "oops": 1}])).is_err());
    }
}

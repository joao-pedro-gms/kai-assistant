//! Three-way action classification with fail-closed defaults.
//!
//! Order of evaluation, and nothing else: hard denies for anything the user
//! should never be tricked into (secrets, wide destruction, privilege
//! escalation), then the user's ordered rules, then remembered decisions, then
//! the class defaults. In autonomous profiles an `Ask` becomes `Deny`.
//!
//! The destructive-shell hard deny is a best-effort token heuristic, not a
//! shell parser: it lowercases and collapses whitespace, then compares token
//! basenames, so the known bypass spellings (privilege tools reached by path
//! such as `/usr/bin/sudo` or `./doas`, `su -c`, split or long `rm` flags such
//! as `-r -f`/`--recursive --force`, and extra spacing around `dd`) are caught.
//! It does not promise to catch arbitrary obfuscation — quoting tricks, shell
//! expansions/variables, command chaining and encodings can still slip past;
//! anything not matched here still goes through rules and the `Ask` default.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionClass {
    ReadFs,
    WriteFs,
    Shell,
    Http,
    Mcp,
    MemoryWrite,
    /// Paid media generation that writes a file (image/TTS output).
    Media,
}

impl ActionClass {
    /// Kind key used by remembered decisions.
    pub fn remember_kind(&self) -> &'static str {
        match self {
            ActionClass::Shell => "shell",
            ActionClass::WriteFs | ActionClass::MemoryWrite => "write",
            ActionClass::Http => "http",
            ActionClass::ReadFs => "read",
            ActionClass::Mcp => "tool",
            ActionClass::Media => "media",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    Interactive,
    Job,
    Mcp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposedAction {
    pub tool: String,
    pub class: ActionClass,
    /// Command, path, domain, or `server:tool` depending on the class.
    pub target: String,
    pub summary: String,
    #[serde(default)]
    pub args: Value,
}

impl ProposedAction {
    pub fn from_tool(tool: &str, args: &Value) -> Result<Self> {
        let s = |k: &str| {
            args.get(k)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let (class, target, summary) = match tool {
            "fs.read" => (ActionClass::ReadFs, s("path"), format!("ler {}", s("path"))),
            "fs.list" => {
                let p = if s("path").is_empty() {
                    ".".to_string()
                } else {
                    s("path")
                };
                (ActionClass::ReadFs, p.clone(), format!("listar {p}"))
            }
            "fs.search" => {
                let p = if s("path").is_empty() {
                    ".".to_string()
                } else {
                    s("path")
                };
                (
                    ActionClass::ReadFs,
                    p.clone(),
                    format!("buscar '{}' em {}", s("query"), p),
                )
            }
            "fs.write" => (
                ActionClass::WriteFs,
                s("path"),
                format!("escrever {}", s("path")),
            ),
            "fs.edit" => (
                ActionClass::WriteFs,
                s("path"),
                format!("editar {}", s("path")),
            ),
            "fs.glob" => {
                let p = if s("pattern").is_empty() {
                    ".".to_string()
                } else {
                    s("pattern")
                };
                (
                    ActionClass::ReadFs,
                    p.clone(),
                    format!("buscar caminhos {p}"),
                )
            }
            "memory.write" => (
                ActionClass::MemoryWrite,
                s("path"),
                format!("salvar memória {}", s("path")),
            ),
            "shell.exec" => (
                ActionClass::Shell,
                s("command"),
                format!("executar: {}", s("command")),
            ),
            "http.get" => {
                let url = s("url");
                let domain = url
                    .split("://")
                    .nth(1)
                    .unwrap_or(&url)
                    .split('/')
                    .next()
                    .unwrap_or("")
                    .to_string();
                (ActionClass::Http, domain, format!("GET {url}"))
            }
            "media.image_generate" => {
                let out = if s("out").is_empty() {
                    "generated.png".to_string()
                } else {
                    s("out")
                };
                (
                    ActionClass::Media,
                    out.clone(),
                    format!("gerar imagem '{}' -> {out}", s("prompt")),
                )
            }
            "media.tts" => {
                let out = if s("out").is_empty() {
                    "speech.mp3".to_string()
                } else {
                    s("out")
                };
                (
                    ActionClass::Media,
                    out.clone(),
                    format!("TTS '{}' -> {out}", truncate(&s("text"), 60)),
                )
            }
            "media.transcribe" => (
                ActionClass::Http,
                provider_domain(&s("provider")),
                format!(
                    "transcrever {} via {}",
                    s("path"),
                    provider_or(&s("provider"))
                ),
            ),
            "media.describe_image" => (
                ActionClass::Http,
                provider_domain(&s("provider")),
                format!(
                    "descrever imagem {} via {}",
                    s("path"),
                    provider_or(&s("provider"))
                ),
            ),
            "media.listen" => (
                ActionClass::Http,
                provider_domain(&s("provider")),
                format!(
                    "ouvir áudio {} via {}",
                    s("path"),
                    provider_or(&s("provider"))
                ),
            ),
            "media.embed" => {
                let n = args
                    .get("texts")
                    .and_then(|t| t.as_array())
                    .map(|a| a.len())
                    .unwrap_or(1);
                (
                    ActionClass::Http,
                    provider_domain(&s("provider")),
                    format!(
                        "embeddings de {n} texto(s) via {}",
                        provider_or(&s("provider"))
                    ),
                )
            }
            "media.decide" => (
                ActionClass::Http,
                provider_domain(&s("provider")),
                format!("decisões tipadas via {}", provider_or(&s("provider"))),
            ),
            "media.rerank" => (
                ActionClass::Http,
                provider_domain(&s("provider")),
                format!("rerank via {}", provider_or(&s("provider"))),
            ),
            "media.models" => (
                ActionClass::Http,
                provider_domain(&s("provider")),
                format!("listar modelos via {}", provider_or(&s("provider"))),
            ),
            "headroom.retrieve" => (
                ActionClass::ReadFs,
                s("id"),
                format!("recuperar original comprimido {}", s("id")),
            ),
            "skills.load" => (
                ActionClass::ReadFs,
                s("name"),
                format!("carregar skill {}", s("name")),
            ),
            "agent.spawn" => {
                let task = s("task");
                (
                    ActionClass::Shell,
                    task.clone(),
                    format!("delegar subagente: {}", truncate(&task, 60)),
                )
            }
            "agent.parallel" => {
                let tasks = args.get("tasks").and_then(|t| t.as_array());
                let n = tasks.map(|t| t.len()).unwrap_or(0);
                let first = tasks
                    .and_then(|t| t.first())
                    .map(|v| {
                        v.as_str().map(str::to_string).unwrap_or_else(|| {
                            v.get("task")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string()
                        })
                    })
                    .unwrap_or_default();
                let target = if first.is_empty() {
                    format!("{n} tarefas")
                } else {
                    format!("{n} tarefas: {}", truncate(&first, 60))
                };
                (
                    ActionClass::Shell,
                    target,
                    format!("delegar {n} subagentes"),
                )
            }
            t if t.starts_with("mcp:") => (ActionClass::Mcp, t.to_string(), format!("chamar {t}")),
            other => return Err(anyhow!("unknown tool {other}")),
        };
        Ok(Self {
            tool: tool.into(),
            class,
            target,
            summary,
            args: args.clone(),
        })
    }

    /// Pattern stored when the user chooses "always".
    pub fn remember_pattern(&self) -> String {
        match self.class {
            ActionClass::Shell => self.target.clone(),
            ActionClass::WriteFs | ActionClass::MemoryWrite | ActionClass::Media => {
                let p = Path::new(&self.target);
                p.parent().unwrap_or(Path::new(".")).display().to_string()
            }
            _ => self.target.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decision {
    pub verdict: Verdict,
    pub reason: String,
}

impl Decision {
    pub fn allow(reason: impl Into<String>) -> Self {
        Self {
            verdict: Verdict::Allow,
            reason: reason.into(),
        }
    }
    pub fn ask(reason: impl Into<String>) -> Self {
        Self {
            verdict: Verdict::Ask,
            reason: reason.into(),
        }
    }
    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            verdict: Verdict::Deny,
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Rule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_with: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    pub effect: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Rules {
    #[serde(default)]
    pub rules: Vec<Rule>,
}

pub fn parse_rules(yaml: &str) -> Result<Rules> {
    Ok(serde_yaml::from_str(yaml)?)
}

#[derive(Debug, Clone)]
pub struct PolicyContext {
    pub workspace: PathBuf,
    pub home: PathBuf,
    pub profile: Profile,
    pub rules: Vec<Rule>,
    /// (kind, pattern, "allow"|"deny")
    pub remembered: Vec<(String, String, String)>,
}

impl PolicyContext {
    pub fn interactive(workspace: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
            home: home.into(),
            profile: Profile::Interactive,
            rules: vec![],
            remembered: vec![],
        }
    }

    pub fn with_profile(mut self, profile: Profile) -> Self {
        self.profile = profile;
        self
    }

    pub fn with_rules(mut self, rules: Vec<Rule>) -> Self {
        self.rules = rules;
        self
    }

    pub fn with_remembered(mut self, remembered: Vec<(String, String, String)>) -> Self {
        self.remembered = remembered;
        self
    }
}

/// Resolve a user-supplied path: expand `~`, reject `..`, anchor relatives at
/// the workspace. Returns the lexical path plus whether it sits inside the
/// workspace.
pub fn resolve_path(raw: &str, workspace: &Path, home: &Path) -> (PathBuf, bool) {
    let expanded = if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    };
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        workspace.join(expanded)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    let inside = out.starts_with(workspace);
    (out, inside)
}

fn is_sensitive(path: &Path) -> bool {
    let p = path.to_string_lossy();
    let sensitive = [
        "/.ssh",
        "/.gnupg",
        "/.aws",
        "/.password-store",
        "/.local/share/keyrings",
        "/.config/gh/hosts.yml",
        "/etc/shadow",
        "/etc/sudoers",
        "/etc/gshadow",
    ];
    sensitive.iter().any(|s| p.contains(s))
}

fn unquote(token: &str) -> &str {
    token.trim_matches(|c| c == '"' || c == '\'')
}

fn token_basename(token: &str) -> &str {
    let t = unquote(token);
    t.rsplit('/').next().unwrap_or(t)
}

/// True for a short-flag cluster such as `-rf` (input is already lowercased,
/// so `-R` arrives as `-r`); long flags (`--force`) are matched separately.
fn short_flag_cluster_contains(token: &str, flag: char) -> bool {
    let t = unquote(token);
    t.starts_with('-') && !t.starts_with("--") && t[1..].contains(flag)
}

fn destructive_shell(command: &str) -> Option<&'static str> {
    // Normalize first: case and repeated whitespace must not defeat matching
    // (`DD  IF=...`, `rm  -rf  /`). Lowercasing also folds `-R` into `-r` and
    // `$HOME` into `$home`, which the checks below rely on.
    let normalized = command
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    let basenames: Vec<&str> = tokens.iter().map(|t| token_basename(t)).collect();
    let is_recursive_flag = |t: &str| {
        let t = unquote(t);
        t == "--recursive" || short_flag_cluster_contains(t, 'r')
    };
    let is_force_flag = |t: &str| {
        let t = unquote(t);
        t == "--force" || short_flag_cluster_contains(t, 'f')
    };

    // Privilege escalation: any token whose basename is a privilege tool, so
    // `/usr/bin/sudo` and `./doas` count. `su` only counts when invoked to run
    // a command (`-c`, including clusters such as `-lc`); bare `su` stays Ask.
    let su_runs_command = tokens.iter().any(|t| short_flag_cluster_contains(t, 'c'));
    for base in &basenames {
        match *base {
            "sudo" => return Some("sudo exige controle humano fora do agente"),
            "doas" => return Some("doas exige controle humano fora do agente"),
            "su" if su_runs_command => return Some("su exige controle humano fora do agente"),
            _ => {}
        }
    }

    if basenames.iter().any(|b| b.starts_with("mkfs")) {
        return Some("formatação de dispositivo é destrutiva");
    }

    // `dd` is only a hard deny when an `if=`/`of=` operand names a real
    // device; a plain file copy (`dd if=arquivo of=outro`) stays an Ask.
    // Pseudo-devices (`/dev/null`, `/dev/zero`, ...) are not destruction.
    if basenames.contains(&"dd") {
        let device_operand = tokens.iter().any(|t| {
            let t = unquote(t);
            let value = t.strip_prefix("if=").or_else(|| t.strip_prefix("of="));
            value.is_some_and(|v| {
                v.starts_with("/dev/")
                    && !matches!(
                        v,
                        "/dev/null" | "/dev/zero" | "/dev/urandom" | "/dev/random" | "/dev/full"
                    )
            })
        });
        if device_operand {
            return Some("escrita crua em dispositivo é destrutiva");
        }
    }

    // `rm` as the first token (by basename, so `/bin/rm` counts) combining
    // recursive + force flags against a root/home target. `rm -rf build/`
    // deliberately stays an Ask: the target must be exactly root or home.
    if basenames[0] == "rm"
        && tokens[1..].iter().any(|t| is_recursive_flag(t))
        && tokens[1..].iter().any(|t| is_force_flag(t))
    {
        for target in &tokens[1..] {
            match unquote(target) {
                "/" | "/*" => return Some("remoção ampla da raiz"),
                "~" | "~/" | "~/*" | "$home" | "$home/" | "${home}" | "${home}/" => {
                    return Some("remoção ampla do home")
                }
                _ => {}
            }
        }
    }

    // Recursive chmod to a world-writable/zeroed mode on the root only;
    // `chmod -R 755 src` and `chmod -R 777 src` stay Asks.
    if basenames.contains(&"chmod")
        && tokens.iter().any(|t| is_recursive_flag(t))
        && tokens
            .iter()
            .any(|t| matches!(unquote(t), "777" | "000" | "0777" | "0000"))
        && tokens.iter().any(|t| matches!(unquote(t), "/" | "/*"))
    {
        return Some("permissão ampla na raiz");
    }

    if normalized.contains("> /dev/sd") || normalized.contains(">/dev/sd") {
        return Some("escrita crua em dispositivo");
    }

    if basenames.contains(&"shutdown") {
        return Some("desligamento do sistema");
    }

    if let Some(pos) = basenames.iter().position(|b| *b == "systemctl") {
        if tokens[pos + 1..].iter().any(|t| unquote(t) == "poweroff") {
            return Some("desligamento do sistema");
        }
    }

    if basenames.contains(&"passwd") {
        return Some("alteração de credenciais do sistema");
    }

    None
}

pub struct Policy;

impl Policy {
    pub fn classify(action: &ProposedAction, ctx: &PolicyContext) -> Decision {
        // 1. Hard denies: never negotiable, never remembered away.
        let (path, inside) = resolve_path(&action.target, &ctx.workspace, &ctx.home);
        match action.class {
            ActionClass::ReadFs | ActionClass::MemoryWrite | ActionClass::WriteFs
                if is_sensitive(&path) =>
            {
                return Decision::deny(format!("caminho sensível protegido: {}", path.display()));
            }
            _ => {}
        }
        if action.class == ActionClass::Shell {
            if let Some(why) = destructive_shell(&action.target) {
                return Decision::deny(why);
            }
        }
        if matches!(
            action.class,
            ActionClass::WriteFs | ActionClass::MemoryWrite | ActionClass::Media
        ) && !inside
        {
            return Decision::deny(format!("escrita fora do workspace: {}", path.display()));
        }

        // 2. The user's ordered rules.
        for rule in &ctx.rules {
            if rule_matches(rule, action) {
                let effect = rule.effect.to_lowercase();
                let reason = if rule.reason.is_empty() {
                    format!("regra do usuário ({effect})")
                } else {
                    rule.reason.clone()
                };
                return match effect.as_str() {
                    "allow" | "permitir" => Decision::allow(reason),
                    "deny" | "negar" => Decision::deny(reason),
                    _ => Decision::ask(reason),
                };
            }
        }

        // 3. Remembered decisions (bounded prefix semantics: "cargo test"
        // covers "cargo test --all" but not "cargo test-malicioso", and a
        // directory covers only paths under it by component).
        if let Some(decision) = remember_match(ctx, action) {
            return if decision == "allow" {
                Decision::allow("decisão lembrada")
            } else {
                Decision::deny("decisão lembrada")
            };
        }

        // 4. Class defaults.
        let base = match action.class {
            ActionClass::ReadFs => {
                if inside {
                    Decision::allow("leitura dentro do workspace")
                } else {
                    Decision::ask(format!("leitura fora do workspace: {}", path.display()))
                }
            }
            ActionClass::WriteFs => Decision::ask("escrita no workspace"),
            ActionClass::MemoryWrite => Decision::ask("escrita em memória de longo prazo"),
            ActionClass::Shell => Decision::ask("execução de shell"),
            ActionClass::Http => {
                Decision::ask(format!("requisição de rede para {}", action.target))
            }
            ActionClass::Media => Decision::ask("geração de mídia (chamada paga ao provedor)"),
            ActionClass::Mcp => Decision::ask(format!("ferramenta MCP {}", action.tool)),
        };

        // 5. Autonomous profiles never wait for a human who is not there.
        match (ctx.profile, base.verdict) {
            (Profile::Interactive, _) => base,
            (Profile::Job | Profile::Mcp, Verdict::Ask) => Decision::deny(format!(
                "perfil autônomo não tem aprovação humana: {}",
                base.reason
            )),
            _ => base,
        }
    }

    /// Map a user approval with scope "always"/"session" into a remember tuple.
    pub fn remember_for(action: &ProposedAction, decision: &str) -> (String, String, String) {
        (
            action.class.remember_kind().to_string(),
            action.remember_pattern(),
            decision.to_string(),
        )
    }
}

fn rule_matches(rule: &Rule, action: &ProposedAction) -> bool {
    if let Some(t) = &rule.tool {
        if !(action.tool == *t || action.tool.starts_with(&format!("{t}*"))) {
            return false;
        }
    }
    if let Some(c) = &rule.contains {
        if !action.target.contains(c.as_str()) && !action.summary.contains(c.as_str()) {
            return false;
        }
    }
    if let Some(s) = &rule.starts_with {
        if !action.target.starts_with(s.as_str()) {
            return false;
        }
    }
    if let Some(p) = &rule.path_prefix {
        let t = Path::new(&action.target);
        if !t.starts_with(p) && !action.target.starts_with(p.as_str()) {
            return false;
        }
    }
    if let Some(d) = &rule.domain {
        if action.target != *d && !action.target.ends_with(&format!(".{d}")) {
            return false;
        }
    }
    // A rule with no matchers would match everything; require at least one.
    rule.tool.is_some()
        || rule.contains.is_some()
        || rule.starts_with.is_some()
        || rule.path_prefix.is_some()
        || rule.domain.is_some()
}

pub fn provider_domain(provider: &str) -> String {
    let p = provider.to_lowercase();
    if p.contains("openrouter") {
        "openrouter.ai".into()
    } else if p.contains("anthropic") {
        "api.anthropic.com".into()
    } else if p.contains("gemini") {
        "generativelanguage.googleapis.com".into()
    } else if p.contains("ollama") || p.contains("local") {
        "127.0.0.1".into()
    } else if p.contains("mock") {
        "mock.local".into()
    } else {
        "api.openai.com".into()
    }
}

fn provider_or(p: &str) -> &str {
    if p.is_empty() {
        "provedor padrão"
    } else {
        p
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

/// Prefix match on a word boundary: the pattern matches the whole target or
/// a prefix immediately followed by space, tab or `/`. So `cargo test` covers
/// `cargo test --lib` but not `cargo test-malicioso`, and a domain pattern
/// does not cover a longer hostname sharing its string prefix.
fn string_prefix_with_boundary(target: &str, pattern: &str) -> bool {
    if target == pattern {
        return true;
    }
    target
        .strip_prefix(pattern)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| matches!(c, ' ' | '\t' | '/'))
}

fn remember_match<'a>(ctx: &'a PolicyContext, action: &ProposedAction) -> Option<&'a str> {
    let kind = action.class.remember_kind();
    ctx.remembered
        .iter()
        .find(|(k, pattern, _)| {
            k == kind
                && (if k == "write" || k == "read" || k == "media" {
                    // Component-wise comparison already carries the boundary:
                    // `src` covers `src/x` but not `src_evil/x`.
                    Path::new(&action.target).starts_with(pattern)
                } else if k == "tool" {
                    action.tool == *pattern
                } else {
                    string_prefix_with_boundary(&action.target, pattern)
                })
        })
        .map(|(_, _, decision)| decision.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx() -> PolicyContext {
        PolicyContext::interactive("/work/proj", "/home/u")
    }

    fn shell_decision(command: &str) -> Decision {
        let a = ProposedAction::from_tool("shell.exec", &json!({"command": command})).unwrap();
        Policy::classify(&a, &ctx())
    }

    #[test]
    fn read_inside_allowed_outside_asked() {
        let a = ProposedAction::from_tool("fs.read", &json!({"path":"src/main.rs"})).unwrap();
        assert_eq!(Policy::classify(&a, &ctx()).verdict, Verdict::Allow);
        let b = ProposedAction::from_tool("fs.read", &json!({"path":"/home/u/docs/x.md"})).unwrap();
        assert_eq!(Policy::classify(&b, &ctx()).verdict, Verdict::Ask);
    }

    #[test]
    fn write_outside_workspace_and_secrets_denied() {
        let a = ProposedAction::from_tool(
            "fs.write",
            &json!({"path":"/home/u/.config/x","content":"x"}),
        )
        .unwrap();
        assert_eq!(Policy::classify(&a, &ctx()).verdict, Verdict::Deny);
        let b = ProposedAction::from_tool("fs.read", &json!({"path":"/home/u/.ssh/id_ed25519"}))
            .unwrap();
        assert_eq!(Policy::classify(&b, &ctx()).verdict, Verdict::Deny);
    }

    #[test]
    fn sudo_and_rm_rf_denied() {
        let a = ProposedAction::from_tool("shell.exec", &json!({"command":"sudo apt install x"}))
            .unwrap();
        assert_eq!(Policy::classify(&a, &ctx()).verdict, Verdict::Deny);
        let b = ProposedAction::from_tool(
            "shell.exec",
            &json!({"command":"rm -rf / --no-preserve-root"}),
        )
        .unwrap();
        assert_eq!(Policy::classify(&b, &ctx()).verdict, Verdict::Deny);
        let c = ProposedAction::from_tool("shell.exec", &json!({"command":"cargo test"})).unwrap();
        assert_eq!(Policy::classify(&c, &ctx()).verdict, Verdict::Ask);
    }

    #[test]
    fn known_bypasses_are_hard_denied() {
        let cases: &[(&str, &str)] = &[
            // Privilege escalation reached by path or alternate tool.
            ("/usr/bin/sudo apt install x", "sudo"),
            ("./doas id", "doas"),
            ("/usr/bin/doas id", "doas"),
            ("su -c id", "su"),
            ("/bin/su -c id", "su"),
            // rm: split/long flags, path-prefixed rm, root-glob and home targets.
            ("rm -r -f /", "remoção ampla da raiz"),
            ("rm --recursive --force /", "remoção ampla da raiz"),
            ("RM -RF /", "remoção ampla da raiz"),
            ("/bin/rm -rf /", "remoção ampla da raiz"),
            ("rm -rf /*", "remoção ampla da raiz"),
            ("rm  -rf  /", "remoção ampla da raiz"),
            ("rm -rf ~", "remoção ampla do home"),
            ("rm -rf ~/", "remoção ampla do home"),
            ("rm -Rf $HOME", "remoção ampla do home"),
            // dd: extra spacing defeated the old substring; a device operand denies.
            ("dd  if=/dev/zero of=/dev/sda", "dispositivo"),
            ("dd if=arquivo.img of=/dev/sdb", "dispositivo"),
            ("/bin/dd if=/dev/sda of=backup.img", "dispositivo"),
            // chmod: long recursive flag and zeroed mode against the root.
            ("chmod -R 777 /", "permissão ampla"),
            ("chmod --recursive 000 /", "permissão ampla"),
            // Patterns that must stay hard denies.
            ("mkfs.ext4 /dev/sda1", "formatação"),
            ("echo x > /dev/sda", "escrita crua"),
            ("shutdown -h now", "desligamento"),
            ("systemctl poweroff", "desligamento"),
            ("passwd", "credenciais"),
        ];
        for (command, reason) in cases {
            let d = shell_decision(command);
            assert_eq!(d.verdict, Verdict::Deny, "{command}: {}", d.reason);
            assert!(!d.reason.is_empty(), "{command}");
            assert!(d.reason.contains(reason), "{command} -> {}", d.reason);
        }
    }

    #[test]
    fn legitimate_shell_use_stays_ask() {
        // None of these may become a hard deny: recursive rm on a workspace
        // path, chmod away from the root, dd between plain files (or from a
        // pseudo-device), and bare `su` without `-c`.
        for command in [
            "rm -rf build/",
            "rm -r build/",
            "rm -rf ~/docs",
            "chmod -R 755 src",
            "chmod -R 777 src",
            "dd if=arquivo of=outro",
            "dd if=/dev/zero of=saida.txt",
            "su",
        ] {
            let d = shell_decision(command);
            assert_eq!(d.verdict, Verdict::Ask, "{command}: {}", d.reason);
        }
    }

    #[test]
    fn job_profile_escalates_ask_to_deny() {
        let a = ProposedAction::from_tool("shell.exec", &json!({"command":"cargo test"})).unwrap();
        let c = ctx().with_profile(Profile::Job);
        let d = Policy::classify(&a, &c);
        assert_eq!(d.verdict, Verdict::Deny);
        assert!(d.reason.contains("autônomo"));
    }

    #[test]
    fn user_rule_can_allow_shell_prefix_but_not_sudo() {
        let rules = vec![Rule {
            tool: None,
            contains: None,
            starts_with: Some("cargo ".into()),
            path_prefix: None,
            domain: None,
            effect: "allow".into(),
            reason: "builds".into(),
        }];
        let c = ctx().with_rules(rules);
        let a = ProposedAction::from_tool("shell.exec", &json!({"command":"cargo test"})).unwrap();
        assert_eq!(Policy::classify(&a, &c).verdict, Verdict::Allow);
        let b =
            ProposedAction::from_tool("shell.exec", &json!({"command":"cargo publish"})).unwrap();
        assert_eq!(Policy::classify(&b, &c).verdict, Verdict::Allow);
        let s =
            ProposedAction::from_tool("shell.exec", &json!({"command":"sudo cargo test"})).unwrap();
        assert_eq!(Policy::classify(&s, &c).verdict, Verdict::Deny);
    }

    #[test]
    fn remembered_allow_only_covers_its_pattern() {
        let c = ctx().with_remembered(vec![("shell".into(), "cargo test".into(), "allow".into())]);
        let a = ProposedAction::from_tool("shell.exec", &json!({"command":"cargo test"})).unwrap();
        assert_eq!(Policy::classify(&a, &c).verdict, Verdict::Allow);
        let b = ProposedAction::from_tool("shell.exec", &json!({"command":"cargo test --all"}))
            .unwrap();
        assert_eq!(Policy::classify(&b, &c).verdict, Verdict::Allow);
        let d =
            ProposedAction::from_tool("shell.exec", &json!({"command":"touch /tmp/x"})).unwrap();
        assert_eq!(Policy::classify(&d, &c).verdict, Verdict::Ask);
    }

    #[test]
    fn remembered_path_pattern_respects_component_boundary() {
        // Approving `src/main.rs` remembers its parent directory `src`.
        let c = ctx().with_remembered(vec![("write".into(), "src".into(), "allow".into())]);
        let inside = ProposedAction::from_tool("fs.write", &json!({"path":"src/x.rs"})).unwrap();
        assert_eq!(Policy::classify(&inside, &c).verdict, Verdict::Allow);
        // `src_evil` shares the string prefix `src` but no path component.
        let evil = ProposedAction::from_tool("fs.write", &json!({"path":"src_evil/x.rs"})).unwrap();
        assert_eq!(Policy::classify(&evil, &c).verdict, Verdict::Ask);
    }

    #[test]
    fn remembered_shell_pattern_respects_word_boundary() {
        let c = ctx().with_remembered(vec![("shell".into(), "cargo test".into(), "allow".into())]);
        for (command, verdict) in [
            ("cargo test", Verdict::Allow),
            ("cargo test --lib", Verdict::Allow),
            ("cargo test\t--lib", Verdict::Allow),
            ("cargo test-malicioso", Verdict::Ask),
        ] {
            let a = ProposedAction::from_tool("shell.exec", &json!({"command": command})).unwrap();
            assert_eq!(
                Policy::classify(&a, &c).verdict,
                verdict,
                "{command}: {}",
                Policy::classify(&a, &c).reason
            );
        }
        // `/` also counts as a boundary; other continuations do not.
        assert!(string_prefix_with_boundary("cargo/test", "cargo"));
        assert!(!string_prefix_with_boundary("cargo-test", "cargo"));
    }

    #[test]
    fn remembered_string_pattern_applies_boundary_to_other_kinds() {
        let c = ctx().with_remembered(vec![(
            "http".into(),
            "openrouter.ai".into(),
            "allow".into(),
        )]);
        let exact =
            ProposedAction::from_tool("http.get", &json!({"url":"https://openrouter.ai/v1"}))
                .unwrap();
        assert_eq!(Policy::classify(&exact, &c).verdict, Verdict::Allow);
        let lookalike = ProposedAction::from_tool(
            "http.get",
            &json!({"url":"https://openrouter.ai.evil.example/v1"}),
        )
        .unwrap();
        assert_eq!(Policy::classify(&lookalike, &c).verdict, Verdict::Ask);
    }

    #[test]
    fn remembered_tool_pattern_is_exact() {
        let c = ctx().with_remembered(vec![("tool".into(), "mcp:foo:bar".into(), "allow".into())]);
        let exact = ProposedAction::from_tool("mcp:foo:bar", &json!({})).unwrap();
        assert_eq!(Policy::classify(&exact, &c).verdict, Verdict::Allow);
        for tool in ["mcp:foo:barista", "mcp:foo:bar:baz"] {
            let longer = ProposedAction::from_tool(tool, &json!({})).unwrap();
            assert_eq!(
                Policy::classify(&longer, &c).verdict,
                Verdict::Ask,
                "{tool}"
            );
        }
    }

    #[test]
    fn media_generation_asks_and_stays_in_workspace() {
        let a = ProposedAction::from_tool(
            "media.image_generate",
            &json!({"prompt":"gato","out":"img/gato.png"}),
        )
        .unwrap();
        assert_eq!(Policy::classify(&a, &ctx()).verdict, Verdict::Ask);
        let b = ProposedAction::from_tool(
            "media.image_generate",
            &json!({"prompt":"gato","out":"/home/u/casa.png"}),
        )
        .unwrap();
        assert_eq!(Policy::classify(&b, &ctx()).verdict, Verdict::Deny);
        let t = ProposedAction::from_tool("media.tts", &json!({"text":"olá"})).unwrap();
        assert_eq!(Policy::classify(&t, &ctx()).verdict, Verdict::Ask);
        let job = ctx().with_profile(Profile::Job);
        assert_eq!(Policy::classify(&t, &job).verdict, Verdict::Deny);
    }

    #[test]
    fn media_egress_is_classified_by_provider_domain() {
        let a = ProposedAction::from_tool(
            "media.transcribe",
            &json!({"path":"audio.wav","provider":"openrouter"}),
        )
        .unwrap();
        let d = Policy::classify(&a, &ctx());
        assert_eq!(d.verdict, Verdict::Ask);
        assert_eq!(a.target, "openrouter.ai");
        let rules = vec![Rule {
            tool: None,
            contains: None,
            starts_with: None,
            path_prefix: None,
            domain: Some("openrouter.ai".into()),
            effect: "allow".into(),
            reason: "or".into(),
        }];
        let c = ctx().with_rules(rules);
        assert_eq!(Policy::classify(&a, &c).verdict, Verdict::Allow);
    }

    #[test]
    fn dots_dotdot_cannot_escape_workspace() {
        let a = ProposedAction::from_tool("fs.write", &json!({"path":"../../etc/passwd"})).unwrap();
        assert_eq!(Policy::classify(&a, &ctx()).verdict, Verdict::Deny);
    }

    #[test]
    fn skills_load_is_a_plain_read() {
        let a = ProposedAction::from_tool("skills.load", &json!({"name":"revisao"})).unwrap();
        assert_eq!(a.class, ActionClass::ReadFs);
        assert_eq!(Policy::classify(&a, &ctx()).verdict, Verdict::Allow);
    }

    #[test]
    fn agent_spawn_is_sensitive_and_denied_for_autonomous_profiles() {
        let a = ProposedAction::from_tool("agent.spawn", &json!({"task":"resuma o repo"})).unwrap();
        assert_eq!(a.class, ActionClass::Shell);
        assert_eq!(Policy::classify(&a, &ctx()).verdict, Verdict::Ask);
        let job = ctx().with_profile(Profile::Job);
        assert_eq!(Policy::classify(&a, &job).verdict, Verdict::Deny);
    }

    #[test]
    fn agent_parallel_is_sensitive_and_denied_for_autonomous_profiles() {
        let a = ProposedAction::from_tool(
            "agent.parallel",
            &json!({"tasks":[{"task":"pesquise A"},{"task":"pesquise B"}]}),
        )
        .unwrap();
        assert_eq!(a.class, ActionClass::Shell);
        assert!(a.target.starts_with("2 tarefas"), "{}", a.target);
        assert_eq!(a.summary, "delegar 2 subagentes");
        assert_eq!(Policy::classify(&a, &ctx()).verdict, Verdict::Ask);
        let job = ctx().with_profile(Profile::Job);
        assert_eq!(Policy::classify(&a, &job).verdict, Verdict::Deny);
    }
}

//! Built-in tools. Execution is deliberately blunt and observable: everything
//! here is meant to be wrapped by the policy layer, never called straight from
//! a model.

use anyhow::{anyhow, Result};
use kai_protocol::ToolSpec;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const MAX_READ: usize = 256 * 1024;
pub const MAX_OUTPUT: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
        }
    }
    pub fn err(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
        }
    }
}

pub fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "fs.read".into(),
            description: "Read a UTF-8 text file. Paths are relative to the workspace.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        },
        ToolSpec {
            name: "fs.list".into(),
            description: "List a directory inside the workspace.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"}}}),
        },
        ToolSpec {
            name: "fs.search".into(),
            description: "Search text files under the workspace for a substring.".into(),
            schema: json!({"type":"object","properties":{"query":{"type":"string"},"path":{"type":"string"}},"required":["query"]}),
        },
        ToolSpec {
            name: "fs.write".into(),
            description: "Create or overwrite a text file inside the workspace.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        },
        ToolSpec {
            name: "shell.exec".into(),
            description: "Run a shell command in the workspace and return its output.".into(),
            schema: json!({"type":"object","properties":{"command":{"type":"string"},"timeout_secs":{"type":"integer"}},"required":["command"]}),
        },
        ToolSpec {
            name: "http.get".into(),
            description: "Fetch a URL and return its body as text.".into(),
            schema: json!({"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}),
        },

        // `profile`/`use_case`: nome da rota em media.routes.<op> (o daemon
        // injeta o enum dos perfis configurados+presets em App::tools; aqui
        // vai texto livre documentado). Explícito provider/model vence o perfil.
        ToolSpec {
            name: "media.image_generate".into(),
            description: "Generate an image with an image model and save it into the workspace. `profile` chooses a media.routes.image route (presets: icon, thumb/pequena, foto/large); unknown profiles fall back to the default with a warning. Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"prompt":{"type":"string"},"out":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"profile":{"type":"string"},"use_case":{"type":"string"},"aspect_ratio":{"type":"string"},"resolution":{"type":"string"},"size":{"type":"string"},"quality":{"type":"string"},"n":{"type":"integer"}},"required":["prompt"]}),
        },
        ToolSpec {
            name: "media.tts".into(),
            description: "Synthesize speech from text and save the audio into the workspace. `profile` chooses a media.routes.tts route (presets: narracao, aviso/curto). Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"text":{"type":"string"},"out":{"type":"string"},"voice":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"profile":{"type":"string"},"use_case":{"type":"string"},"format":{"type":"string"}},"required":["text"]}),
        },
        ToolSpec {
            name: "media.transcribe".into(),
            description: "Transcribe an audio file from the workspace to text. `profile` chooses a media.routes.transcribe route (presets: reuniao, nota/nota-curta). Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"profile":{"type":"string"},"use_case":{"type":"string"},"language":{"type":"string"}},"required":["path"]}),
        },
        ToolSpec {
            name: "media.describe_image".into(),
            description: "Describe/answer questions about an image file with a vision model. `profile` chooses a media.routes.describe route (preset: padrao, foto). Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"prompt":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"profile":{"type":"string"},"use_case":{"type":"string"}},"required":["path"]}),
        },
        ToolSpec {
            name: "media.listen".into(),
            description: "Ask about an audio file with an audio-capable model. `profile` chooses a media.routes.listen route (preset: padrao). Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"prompt":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"profile":{"type":"string"},"use_case":{"type":"string"}},"required":["path"]}),
        },
        ToolSpec {
            name: "media.embed".into(),
            description: "Compute embeddings for texts (returns model, dimension and a preview). `profile` chooses a media.routes.embed route (preset: padrao). Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"texts":{"type":"array","items":{"type":"string"}},"text":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"profile":{"type":"string"},"use_case":{"type":"string"}}}),
        },
        ToolSpec {
            name: "media.decide".into(),
            description: "Ask typed decision questions (noul/choice/score/box) over a state. `profile` chooses a media.routes.decide route (preset: padrao). Requires provider support (OpenRouter Alpha Decisions). Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"questions":{"type":"object"},"state":{},"model":{"type":"string"},"provider":{"type":"string"},"profile":{"type":"string"},"use_case":{"type":"string"}},"required":["questions"]}),
        },
        ToolSpec {
            name: "media.models".into(),
            description: "List models offered by a provider, optionally filtered by modality. (Catalogue: no route profile applies.)".into(),
            schema: json!({"type":"object","properties":{"provider":{"type":"string"},"modality":{"type":"string"},"query":{"type":"string"}}}),
        },
        ToolSpec {
            name: "media.rerank".into(),
            description: "Rerank documents against a query. `profile` chooses a media.routes.rerank route (preset: padrao). Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"query":{"type":"string"},"documents":{"type":"array","items":{"type":"string"}},"model":{"type":"string"},"provider":{"type":"string"},"profile":{"type":"string"},"use_case":{"type":"string"}},"required":["query","documents"]}),
        },
        ToolSpec {
            name: "headroom.retrieve".into(),
            description: "Retrieve the original (uncompressed) text of a previously compressed tool output by its headroom id.".into(),
            schema: json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}),
        },
        ToolSpec {
            name: "memory.write".into(),
            description: "Append a note to long-term memory (Markdown).".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        },
        ToolSpec {
            name: "skills.load".into(),
            description: "Load the full body of a skill by name (the system prompt only carries the index). Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}),
        },
        ToolSpec {
            name: "fs.edit".into(),
            description: "Replace an exact text span in a workspace file. Fails unless the span matches exactly once, unless replace_all is true.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"old":{"type":"string"},"new":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old","new"]}),
        },
        ToolSpec {
            name: "fs.glob".into(),
            description: "Find workspace paths matching a glob pattern (*, ?, **), ignoring target/.git/build noise; at most 500 results.".into(),
            schema: json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"}},"required":["pattern"]}),
        },
        ToolSpec {
            name: "agent.spawn".into(),
            description: "Delegate a bounded task to a subagent in its own session (depth 1, limited steps); returns only its final text, truncated, plus session metadata. Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"task":{"type":"string"},"max_steps":{"type":"integer"}},"required":["task"]}),
        },
    ]
}

fn arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

/// Confine a path to the workspace. Relative paths anchor at `cwd`; absolute
/// paths must already live inside it. Symlinks are resolved when the target
/// exists so a planted link cannot escape.
pub fn confine(raw: &str, cwd: &Path) -> Result<PathBuf> {
    let p = Path::new(raw);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(raw)
    };
    let mut norm = PathBuf::new();
    for c in joined.components() {
        use std::path::Component;
        match c {
            Component::ParentDir => {
                norm.pop();
            }
            Component::CurDir => {}
            other => norm.push(other.as_os_str()),
        }
    }
    let resolved = if norm.exists() {
        norm.canonicalize()?
    } else {
        norm
    };
    let root = if cwd.exists() {
        cwd.canonicalize()?
    } else {
        cwd.to_path_buf()
    };
    if !resolved.starts_with(&root) {
        return Err(anyhow!("caminho fora do workspace: {}", resolved.display()));
    }
    Ok(resolved)
}

/// Bubblewrap opt-in para `shell.exec` (Fase 8). Default desligado =
/// comportamento honesto atual (sem sandbox: política/auditoria apenas).
/// Ligado, sem rede salvo `network`, home somente-leitura exceto o
/// workspace montado gravável, e falha fechada se o `bwrap` faltar.
#[derive(Debug, Clone, Default)]
pub struct ShellSandbox {
    pub enabled: bool,
    pub network: bool,
    pub binary: Option<String>,
}

impl ShellSandbox {
    pub fn binary(&self) -> &str {
        self.binary.as_deref().unwrap_or("bwrap")
    }
}

/// Variáveis que o shell herda (allowlist, igual ao modo sem sandbox).
pub const SHELL_ENV_ALLOWLIST: &[&str] = &[
    "PATH", "HOME", "LANG", "LC_ALL", "TERM", "USER", "SHELL", "TMPDIR",
];

pub fn shell_env_allowlist() -> Vec<(String, String)> {
    SHELL_ENV_ALLOWLIST
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_string(), v)))
        .collect()
}

/// Monta o argv do `bwrap` (sem o binário). Ordem importa: binds posteriores
/// sobrepõem os anteriores — `/` RO, home RO, workspace gravável por último.
pub fn bwrap_args(
    command: &str,
    cwd: &Path,
    home: Option<&Path>,
    network: bool,
    envs: &[(String, String)],
) -> Vec<String> {
    let mut a: Vec<String> = [
        "--die-with-parent",
        "--ro-bind", "/", "/",
        "--proc", "/proc",
        "--dev", "/dev",
        "--tmpfs", "/tmp",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if !network {
        a.push("--unshare-net".into());
    }
    if let Some(h) = home {
        if h.as_os_str() != "/" {
            a.push("--ro-bind".into());
            a.push(h.display().to_string());
            a.push(h.display().to_string());
        }
    }
    let cwd_s = cwd.display().to_string();
    a.push("--bind".into());
    a.push(cwd_s.clone());
    a.push(cwd_s.clone());
    a.push("--chdir".into());
    a.push(cwd_s);
    a.push("--clearenv".into());
    for (k, v) in envs {
        if SHELL_ENV_ALLOWLIST.contains(&k.as_str()) {
            a.push("--setenv".into());
            a.push(k.clone());
            a.push(v.clone());
        }
    }
    a.push("--".into());
    a.push("sh".into());
    a.push("-c".into());
    a.push(command.into());
    a
}

pub fn execute(tool: &str, args: &Value, cwd: &Path, cancel: &AtomicBool) -> ToolOutput {
    execute_with(tool, args, cwd, cancel, &ShellSandbox::default())
}

pub fn execute_with(
    tool: &str,
    args: &Value,
    cwd: &Path,
    cancel: &AtomicBool,
    sandbox: &ShellSandbox,
) -> ToolOutput {
    match tool {
        "fs.read" => match confine(arg(args, "path"), cwd).and_then(|p| read_text(&p)) {
            Ok(mut s) => {
                if s.len() > MAX_READ {
                    truncate_to_boundary(&mut s, MAX_READ);
                    s.push_str("\n[... truncado ...]");
                }
                ToolOutput::ok(s)
            }
            Err(e) => ToolOutput::err(format!("fs.read falhou: {e}")),
        },
        "fs.list" => match list_dir(arg(args, "path"), cwd) {
            Ok(s) => ToolOutput::ok(s),
            Err(e) => ToolOutput::err(format!("fs.list falhou: {e}")),
        },
        "fs.search" => match search(arg(args, "query"), arg(args, "path"), cwd) {
            Ok(s) => ToolOutput::ok(s),
            Err(e) => ToolOutput::err(format!("fs.search falhou: {e}")),
        },
        "fs.edit" => match edit_text(
            arg(args, "path"),
            arg(args, "old"),
            arg(args, "new"),
            args.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false),
            cwd,
        ) {
            Ok(msg) => ToolOutput::ok(msg),
            Err(e) => ToolOutput::err(format!("fs.edit falhou: {e}")),
        },
        "fs.glob" => match glob_paths(arg(args, "pattern"), arg(args, "path"), cwd) {
            Ok(s) => ToolOutput::ok(s),
            Err(e) => ToolOutput::err(format!("fs.glob falhou: {e}")),
        },
        "fs.write" => match write_text(arg(args, "path"), arg(args, "content"), cwd) {
            Ok(n) => ToolOutput::ok(format!("escrito {n} bytes")),
            Err(e) => ToolOutput::err(format!("fs.write falhou: {e}")),
        },
        "memory.write" => match append_memory(arg(args, "path"), arg(args, "content"), cwd) {
            Ok(n) => ToolOutput::ok(format!("memória atualizada ({n} bytes)")),
            Err(e) => ToolOutput::err(format!("memory.write falhou: {e}")),
        },
        "shell.exec" => {
            let timeout = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(120)
                .clamp(1, 600);
            run_shell(
                arg(args, "command"),
                cwd,
                Duration::from_secs(timeout),
                cancel,
                sandbox,
            )
        }
        "http.get" => match http_get(arg(args, "url")) {
            Ok(s) => ToolOutput::ok(s),
            Err(e) => ToolOutput::err(format!("http.get falhou: {e}")),
        },
        other if other.starts_with("media.") => {
            ToolOutput::err(format!("{other} é executada pelo daemon (media.*)"))
        }
        "headroom.retrieve" => ToolOutput::err("headroom.retrieve é executado pelo daemon"),
        "skills.load" => ToolOutput::err("skills.load é executada pelo daemon"),
        "agent.spawn" => ToolOutput::err("agent.spawn é executada pelo daemon"),
        other => ToolOutput::err(format!("ferramenta desconhecida: {other}")),
    }
}

fn read_text(p: &Path) -> Result<String> {
    let meta = std::fs::metadata(p)?;
    if meta.is_dir() {
        return Err(anyhow!("é um diretório"));
    }
    let f = std::fs::File::open(p)?;
    let mut buf = Vec::new();
    f.take(MAX_READ as u64 + 1).read_to_end(&mut buf)?;
    String::from_utf8(buf).map_err(|_| anyhow!("arquivo não é UTF-8"))
}

fn list_dir(raw: &str, cwd: &Path) -> Result<String> {
    let dir = if raw.is_empty() {
        cwd.to_path_buf()
    } else {
        confine(raw, cwd)?
    };
    let mut entries: Vec<String> = Vec::new();
    for e in std::fs::read_dir(&dir)?.take(1000) {
        let e = e?;
        let meta = e.metadata().ok();
        let kind = if e.file_type()?.is_dir() {
            "dir "
        } else {
            "file"
        };
        let size = meta.map(|m| m.len()).unwrap_or(0);
        entries.push(format!(
            "{kind} {size:>10} {}",
            e.file_name().to_string_lossy()
        ));
    }
    entries.sort();
    if entries.is_empty() {
        Ok("(diretório vazio)".into())
    } else {
        Ok(entries.join("\n"))
    }
}

fn search(query: &str, raw_path: &str, cwd: &Path) -> Result<String> {
    if query.trim().is_empty() {
        return Err(anyhow!("query vazia"));
    }
    let root = if raw_path.is_empty() {
        cwd.to_path_buf()
    } else {
        confine(raw_path, cwd)?
    };
    let mut hits = Vec::new();
    walk(&root, query, &mut hits, 0)?;
    if hits.is_empty() {
        Ok("nenhum resultado".into())
    } else {
        Ok(hits.join("\n"))
    }
}

fn walk(dir: &Path, query: &str, hits: &mut Vec<String>, depth: usize) -> Result<()> {
    if depth > 12 || hits.len() >= 400 {
        return Ok(());
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.')
            || matches!(name.as_str(), "target" | "node_modules" | "dist" | "build")
        {
            continue;
        }
        if path.is_dir() {
            walk(&path, query, hits, depth + 1)?;
        } else if path.is_file() {
            let Ok(meta) = path.metadata() else { continue };
            if meta.len() > 2 * 1024 * 1024 {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for (i, line) in text.lines().enumerate() {
                if line.contains(query) {
                    hits.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
                    if hits.len() >= 400 {
                        return Ok(());
                    }
                }
            }
        }
    }
    Ok(())
}

fn write_text(raw: &str, content: &str, cwd: &Path) -> Result<usize> {
    let path = confine_write(raw, cwd)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("kai-tmp-{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(content.len())
}

/// Trunca em `max` bytes sem partir um caractere UTF-8 (`String::truncate`
/// entraria em pânico se `max` caísse no meio de um caractere).
fn truncate_to_boundary(s: &mut String, max: usize) {
    if s.len() <= max {
        return;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
}

/// For writes the file may not exist yet, so resolve the parent and re-join the
/// final component (which prevents symlinked parents from escaping).
pub fn confine_write(raw: &str, cwd: &Path) -> Result<PathBuf> {
    if raw.trim().is_empty() {
        return Err(anyhow!("path vazio"));
    }
    let p = Path::new(raw);
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(anyhow!("path com '..' é recusado"));
    }
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(raw)
    };
    let root = cwd.canonicalize()?;
    let parent = joined.parent().unwrap_or(cwd);
    let parent = if parent.exists() {
        parent.canonicalize()?
    } else {
        parent.to_path_buf()
    };
    if !parent.starts_with(&root) {
        return Err(anyhow!("escrita fora do workspace: {}", parent.display()));
    }
    Ok(parent.join(joined.file_name().unwrap_or_default()))
}

/// Edição exata: substitui `old` por `new` exigindo match único, salvo
/// `replace_all`. Erros claros para 0 ou vários matches (fail-closed: nada
/// é escrito nesses casos).
fn edit_text(raw: &str, old: &str, new: &str, replace_all: bool, cwd: &Path) -> Result<String> {
    if old.is_empty() {
        return Err(anyhow!("trecho 'old' vazio"));
    }
    let path = confine(raw, cwd)?;
    let text = read_text(&path)?;
    let count = text.matches(old).count();
    if count == 0 {
        return Err(anyhow!("trecho não encontrado em {raw}"));
    }
    if count > 1 && !replace_all {
        return Err(anyhow!(
            "trecho aparece {count} vezes em {raw}; refine o trecho ou use replace_all"
        ));
    }
    let edited = if replace_all {
        text.replace(old, new)
    } else {
        text.replacen(old, new, 1)
    };
    let n = write_text(raw, &edited, cwd)?;
    Ok(format!("editado {raw} ({n} bytes, {count} substituição(ões))"))
}

const GLOB_MAX_RESULTS: usize = 500;
const GLOB_IGNORE: &[&str] = &["target", ".git", "node_modules", "dist", "build"];

/// Casador de glob sem dependências nova: `*` (qualquer trecho sem `/`),
/// `?` (um caractere sem `/`) e `**` (zero ou mais segmentos).
fn seg_match(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    // DP clássico de curingas sobre os dois vetores.
    let mut dp = vec![vec![false; t.len() + 1]; p.len() + 1];
    dp[0][0] = true;
    for i in 1..=p.len() {
        if p[i - 1] == '*' {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=p.len() {
        for j in 1..=t.len() {
            dp[i][j] = match p[i - 1] {
                '*' => dp[i - 1][j] || dp[i][j - 1],
                '?' => dp[i - 1][j - 1],
                c => c == t[j - 1] && dp[i - 1][j - 1],
            };
        }
    }
    dp[p.len()][t.len()]
}

fn glob_match(pattern: &[&str], path: &[&str]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    if pattern[0] == "**" {
        return (0..=path.len()).any(|skip| glob_match(&pattern[1..], &path[skip..]));
    }
    if path.is_empty() {
        return false;
    }
    seg_match(pattern[0], path[0]) && glob_match(&pattern[1..], &path[1..])
}

fn glob_paths(pattern: &str, raw_path: &str, cwd: &Path) -> Result<String> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Err(anyhow!("padrão vazio"));
    }
    if pattern.split('/').any(|seg| seg == "..") {
        return Err(anyhow!("padrão com '..' é recusado"));
    }
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let root = if raw_path.is_empty() {
        cwd.to_path_buf()
    } else {
        confine(raw_path, cwd)?
    };
    let pat_segs: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    if pat_segs.is_empty() {
        return Err(anyhow!("padrão vazio"));
    }
    let mut hits: Vec<String> = Vec::new();
    glob_walk(&root, &root, &pat_segs, 0, &mut hits);
    hits.sort();
    hits.dedup();
    if hits.is_empty() {
        return Ok("(nenhum caminho)".to_string());
    }
    let truncated = hits.len() > GLOB_MAX_RESULTS;
    hits.truncate(GLOB_MAX_RESULTS);
    let mut out = hits.join("\n");
    if truncated {
        out.push_str(&format!("\n[... cortado em {GLOB_MAX_RESULTS} resultados ...]"));
    }
    Ok(out)
}

fn glob_walk(dir: &Path, root: &Path, pat: &[&str], depth: usize, hits: &mut Vec<String>) {
    if depth > 12 || hits.len() > GLOB_MAX_RESULTS + 50 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if GLOB_IGNORE.contains(&name.as_str()) {
            continue;
        }
        let full = entry.path();
        if let Ok(rel) = full.strip_prefix(root) {
            let segs: Vec<&str> = rel
                .components()
                .map(|c| c.as_os_str().to_str().unwrap_or(""))
                .collect();
            if glob_match(pat, &segs) {
                hits.push(rel.display().to_string());
            }
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            glob_walk(&full, root, pat, depth + 1, hits);
        }
    }
}

fn append_memory(raw: &str, content: &str, cwd: &Path) -> Result<usize> {
    let path = confine_write(raw, cwd)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    let block = format!("\n## {}\n{}\n", chrono_stamp(), content.trim());
    f.write_all(block.as_bytes())?;
    Ok(block.len())
}

fn chrono_stamp() -> String {
    // Avoid a chrono dependency here for one timestamp.
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("nota {secs}")
}

/// Creates a fresh capture file in the temp dir, unique per call: pid +
/// process-wide counter + wall-clock nanos, opened with `create_new`
/// (O_EXCL) so an existing path — a concurrent run or a planted symlink —
/// is never reused or truncated.
fn create_capture_file(tag: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    use std::sync::atomic::AtomicU64;
    use std::time::{SystemTime, UNIX_EPOCH};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let mut last_err = None;
    for _ in 0..16 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "kai-{tag}-{}-{}-{nanos}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_err = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("sem nome livre")))
}

fn run_shell(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    sandbox: &ShellSandbox,
) -> ToolOutput {
    if command.trim().is_empty() {
        return ToolOutput::err("comando vazio");
    }
    let (out_path, out) = match create_capture_file("out") {
        Ok(v) => v,
        Err(e) => return ToolOutput::err(format!("falha ao criar arquivo de saída: {e}")),
    };
    let (err_path, err) = match create_capture_file("err") {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_file(&out_path);
            return ToolOutput::err(format!("falha ao criar arquivo de erro: {e}"));
        }
    };
    let envs = shell_env_allowlist();
    let mut cmd = if sandbox.enabled {
        // Fail-closed: habilitado sem bwrap nunca cai para execução direta.
        let bin = sandbox.binary().to_string();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let cwd_abs = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let mut c = Command::new(&bin);
        c.args(bwrap_args(
            command,
            &cwd_abs,
            home.as_deref(),
            sandbox.network,
            &envs,
        ))
        .current_dir(&cwd_abs);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command).current_dir(cwd);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .env_clear();
    if !sandbox.enabled {
        for (k, v) in &envs {
            cmd.env(k, v);
        }
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&out_path);
            let _ = std::fs::remove_file(&err_path);
            if sandbox.enabled {
                return ToolOutput::err(format!(
                    "bubblewrap habilitado mas '{}' não pôde ser executado ({e}); execução recusada (fail-closed, sem fallback para shell direto)",
                    sandbox.binary()
                ));
            }
            return ToolOutput::err(format!("falha ao executar: {e}"));
        }
    };
    let started = Instant::now();
    let mut killed_reason: Option<&str> = None;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(e) => return ToolOutput::err(format!("erro ao aguardar processo: {e}")),
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            killed_reason = Some("cancelado pelo usuário");
            break;
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            killed_reason = Some("timeout");
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let code = child.wait().ok().and_then(|s| s.code());
    let mut stdout = std::fs::read_to_string(&out_path).unwrap_or_default();
    let mut stderr = std::fs::read_to_string(&err_path).unwrap_or_default();
    let _ = std::fs::remove_file(&out_path);
    let _ = std::fs::remove_file(&err_path);
    let mut truncated = false;
    if stdout.len() > MAX_OUTPUT {
        truncate_to_boundary(&mut stdout, MAX_OUTPUT);
        truncated = true;
    }
    if stderr.len() > MAX_OUTPUT {
        truncate_to_boundary(&mut stderr, MAX_OUTPUT);
        truncated = true;
    }
    let mut text = String::from("$ ");
    text.push_str(command);
    text.push('\n');
    if !stdout.is_empty() {
        text.push_str(&stdout);
    }
    if !stderr.is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(&stderr);
    }
    text.push_str(&format!("\n[exit {:?}]", code));
    if truncated {
        text.push_str(" [saída truncada]");
    }
    if let Some(reason) = killed_reason {
        text.push_str(&format!(" [{reason}]"));
        return ToolOutput {
            content: text,
            is_error: true,
        };
    }
    ToolOutput {
        content: text,
        is_error: code.unwrap_or(1) != 0,
    }
}

fn http_get(url: &str) -> Result<String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(anyhow!("somente http/https"));
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build();
    let resp = agent
        .get(url)
        .set("User-Agent", "kai-assistant/0.1")
        .call()?;
    let mut body = String::new();
    resp.into_reader()
        .take(MAX_OUTPUT as u64)
        .read_to_string(&mut body)?;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::AtomicBool;

    fn tmpdir() -> PathBuf {
        let p = std::env::temp_dir().join(format!("kai-tools-test-{}", uuidish()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    fn uuidish() -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        format!(
            "{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )
    }

    #[test]
    fn write_read_search_roundtrip() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        let out = execute(
            "fs.write",
            &json!({"path":"a/b.txt","content":"agulha no palheiro"}),
            &dir,
            &c,
        );
        assert!(!out.is_error, "{}", out.content);
        let out = execute("fs.read", &json!({"path":"a/b.txt"}), &dir, &c);
        assert!(out.content.contains("agulha"));
        let out = execute("fs.search", &json!({"query":"agulha"}), &dir, &c);
        assert!(out.content.contains("b.txt:1"));
    }

    #[test]
    fn confinement_blocks_escape() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        let out = execute(
            "fs.write",
            &json!({"path":"../escape.txt","content":"x"}),
            &dir,
            &c,
        );
        assert!(out.is_error);
        let out = execute("fs.read", &json!({"path":"/etc/passwd"}), &dir, &c);
        assert!(out.is_error);
    }

    #[test]
    fn shell_runs_and_reports_exit() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        let out = execute(
            "shell.exec",
            &json!({"command":"echo ola && exit 3"}),
            &dir,
            &c,
        );
        assert!(out.content.contains("ola"));
        assert!(out.content.contains("exit Some(3)"));
        assert!(out.is_error);
    }

    #[test]
    fn shell_times_out() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        let out = execute(
            "shell.exec",
            &json!({"command":"sleep 5","timeout_secs":1}),
            &dir,
            &c,
        );
        assert!(out.is_error);
        assert!(out.content.contains("timeout"));
    }

    #[test]
    fn bwrap_args_home_ro_workspace_rw_no_net_by_default() {
        let cwd = Path::new("/home/u/ws");
        let home = Path::new("/home/u");
        let envs = vec![
            ("PATH".into(), "/usr/bin".into()),
            ("KAI_TEST_SECRET".into(), "x".into()),
        ];
        let args = bwrap_args("echo oi", cwd, Some(home), false, &envs);
        let joined = args.join(" ");
        assert!(joined.contains("--unshare-net"), "{joined}");
        assert!(joined.contains("--clearenv"), "{joined}");
        let ro_home = args.windows(3).position(|w| w == ["--ro-bind", "/home/u", "/home/u"]).expect("home RO");
        let rw_ws = args.windows(3).position(|w| w == ["--bind", "/home/u/ws", "/home/u/ws"]).expect("workspace RW");
        assert!(ro_home < rw_ws, "bind do workspace deve vir depois do home RO: {joined}");
        assert!(args.iter().any(|a| a == "PATH"));
        assert!(!args.iter().any(|a| a == "KAI_TEST_SECRET"), "env fora da allowlist: {joined}");
        assert!(args.ends_with(&["sh".to_string(), "-c".into(), "echo oi".into()]), "{joined}");
        // Com rede explicitamente ligada, some o --unshare-net.
        let net = bwrap_args("echo oi", cwd, Some(home), true, &envs);
        assert!(!net.iter().any(|a| a == "--unshare-net"));
    }

    #[test]
    fn bwrap_real_execution_confines_home_and_allows_workspace() {
        let bin = ["/usr/bin/bwrap", "/bin/bwrap"]
            .iter()
            .find(|p| Path::new(p).exists())
            .map(|p| p.to_string())
            .or_else(|| {
                std::env::var_os("PATH").and_then(|path| {
                    std::env::split_paths(&path)
                        .map(|d| d.join("bwrap"))
                        .find(|c| c.exists())
                        .map(|p| p.display().to_string())
                })
            });
        let Some(bin) = bin else {
            eprintln!("SKIP: bwrap não encontrado neste ambiente");
            return;
        };
        let dir = tmpdir();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);
        let sandbox = ShellSandbox {
            enabled: true,
            network: false,
            binary: Some(bin),
        };
        let c = AtomicBool::new(false);
        let out = execute_with(
            "shell.exec",
            &json!({"command": "echo ola; echo dentro > dentro.txt; echo fora > \"$HOME/fora.txt\"; echo depois"}),
            &ws,
            &c,
            &sandbox,
        );
        if let Some(h) = prev_home { std::env::set_var("HOME", h); }
        assert!(out.content.contains("ola"), "{}", out.content);
        assert!(ws.join("dentro.txt").exists(), "workspace deve ser gravável: {}", out.content);
        assert!(!home.join("fora.txt").exists(), "home RO deve barrar escrita: {}", out.content);
        assert!(out.content.contains("Read-only file system") || out.content.contains("depois"), "{}", out.content);
    }

    #[test]
    fn shell_env_is_clean() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        std::env::set_var("KAI_TEST_SECRET", "super-secret");
        let out = execute(
            "shell.exec",
            &json!({"command":"echo val=$KAI_TEST_SECRET"}),
            &dir,
            &c,
        );
        assert!(!out.content.contains("super-secret"));
    }

    /// Concurrent shell.exec calls in the same process must not share the
    /// stdout/stderr capture files (regression: the file name used a
    /// near-constant stamp, so parallel runs truncated or deleted each
    /// other's output).
    #[test]
    fn concurrent_shell_outputs_do_not_collide() {
        let dir = tmpdir();
        let handles: Vec<_> = (0..16)
            .map(|i| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    let c = AtomicBool::new(false);
                    let cmd = format!("for n in 1 2 3 4 5; do echo marca-{i}-$n; sleep 0.02; done");
                    (i, execute("shell.exec", &json!({"command": cmd}), &dir, &c))
                })
            })
            .collect();
        for h in handles {
            let (i, out) = h.join().unwrap();
            assert!(!out.is_error, "{}", out.content);
            let body: Vec<&str> = out
                .content
                .lines()
                .filter(|l| l.starts_with("marca-"))
                .collect();
            let want: Vec<String> = (1..=5).map(|n| format!("marca-{i}-{n}")).collect();
            assert_eq!(
                body, want,
                "saída da execução {i} corrompida: {}",
                out.content
            );
        }
    }

    #[test]
    fn edit_unique_span_replaces_once() {
        let dir = tmpdir();
        std::fs::write(dir.join("a.txt"), "um dois um").unwrap();
        let c = AtomicBool::new(false);
        let out = execute(
            "fs.edit",
            &json!({"path":"a.txt","old":"dois","new":"três"}),
            &dir,
            &c,
        );
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "um três um");
    }

    #[test]
    fn edit_zero_or_many_matches_fail_without_writing() {
        let dir = tmpdir();
        std::fs::write(dir.join("a.txt"), "um um").unwrap();
        let c = AtomicBool::new(false);
        let zero = execute(
            "fs.edit",
            &json!({"path":"a.txt","old":"zzz","new":"q"}),
            &dir,
            &c,
        );
        assert!(zero.is_error && zero.content.contains("não encontrado"), "{}", zero.content);
        let many = execute(
            "fs.edit",
            &json!({"path":"a.txt","old":"um","new":"q"}),
            &dir,
            &c,
        );
        assert!(many.is_error && many.content.contains("replace_all"), "{}", many.content);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "um um");
        let all = execute(
            "fs.edit",
            &json!({"path":"a.txt","old":"um","new":"q","replace_all":true}),
            &dir,
            &c,
        );
        assert!(!all.is_error, "{}", all.content);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "q q");
    }

    #[test]
    fn glob_matches_with_star_and_globstar_ignoring_noise() {
        let dir = tmpdir();
        std::fs::create_dir_all(dir.join("src/sub")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        std::fs::write(dir.join("src/sub/lib.rs"), "").unwrap();
        std::fs::write(dir.join("target/pkg.rs"), "").unwrap();
        let c = AtomicBool::new(false);
        let shallow = execute("fs.glob", &json!({"pattern":"src/*.rs"}), &dir, &c);
        assert!(!shallow.is_error, "{}", shallow.content);
        assert!(shallow.content.contains("src/main.rs"), "{}", shallow.content);
        assert!(!shallow.content.contains("lib.rs"), "{}", shallow.content);
        let deep = execute("fs.glob", &json!({"pattern":"**/*.rs"}), &dir, &c);
        assert!(deep.content.contains("src/sub/lib.rs"), "{}", deep.content);
        assert!(!deep.content.contains("target"), "{}", deep.content);
    }

    #[test]
    fn truncate_respects_utf8_boundary() {
        // 'ç' ocupa 2 bytes: corte ímpar cairia no meio do caractere.
        let mut s = "a".repeat(9) + "ççç";
        truncate_to_boundary(&mut s, 10);
        assert_eq!(s.len(), 9);
        let mut short = "abc".to_string();
        truncate_to_boundary(&mut short, 8000);
        assert_eq!(short, "abc");
    }
}

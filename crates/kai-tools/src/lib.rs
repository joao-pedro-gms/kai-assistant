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

pub mod net;

pub const MAX_READ: usize = 256 * 1024;
pub const MAX_OUTPUT: usize = 64 * 1024;
/// Teto de download do `http.get` antes do recorte de saída (issue #13).
const HTTP_GET_MAX_BYTES: u64 = 8 * 1024 * 1024;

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

        ToolSpec {
            name: "media.image_generate".into(),
            description: "Generate an image with an image model and save it into the workspace. Executed by the daemon.".into(),
            schema: json!({"type":"object","properties":{"prompt":{"type":"string"},"out":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"aspect_ratio":{"type":"string"},"resolution":{"type":"string"},"size":{"type":"string"},"quality":{"type":"string"},"n":{"type":"integer"}},"required":["prompt"]}),
        },
        ToolSpec {
            name: "media.tts".into(),
            description: "Synthesize speech from text and save the audio into the workspace.".into(),
            schema: json!({"type":"object","properties":{"text":{"type":"string"},"out":{"type":"string"},"voice":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"format":{"type":"string"}},"required":["text"]}),
        },
        ToolSpec {
            name: "media.transcribe".into(),
            description: "Transcribe an audio file from the workspace to text.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"},"language":{"type":"string"}},"required":["path"]}),
        },
        ToolSpec {
            name: "media.describe_image".into(),
            description: "Describe/answer questions about an image file with a vision model.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"prompt":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"}},"required":["path"]}),
        },
        ToolSpec {
            name: "media.listen".into(),
            description: "Ask about an audio file with an audio-capable model.".into(),
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"prompt":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"}},"required":["path"]}),
        },
        ToolSpec {
            name: "media.embed".into(),
            description: "Compute embeddings for texts (returns model, dimension and a preview).".into(),
            schema: json!({"type":"object","properties":{"texts":{"type":"array","items":{"type":"string"}},"text":{"type":"string"},"model":{"type":"string"},"provider":{"type":"string"}}}),
        },
        ToolSpec {
            name: "media.decide".into(),
            description: "Ask typed decision questions (noul/choice/score/box) over a state. Requires provider support (OpenRouter Alpha Decisions).".into(),
            schema: json!({"type":"object","properties":{"questions":{"type":"object"},"state":{},"model":{"type":"string"},"provider":{"type":"string"}},"required":["questions"]}),
        },
        ToolSpec {
            name: "media.models".into(),
            description: "List models offered by a provider, optionally filtered by modality.".into(),
            schema: json!({"type":"object","properties":{"provider":{"type":"string"},"modality":{"type":"string"},"query":{"type":"string"}}}),
        },
        ToolSpec {
            name: "media.rerank".into(),
            description: "Rerank documents against a query.".into(),
            schema: json!({"type":"object","properties":{"query":{"type":"string"},"documents":{"type":"array","items":{"type":"string"}},"model":{"type":"string"},"provider":{"type":"string"}},"required":["query","documents"]}),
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
        ToolSpec {
            name: "agent.parallel".into(),
            description: "Run 2-8 bounded subagent tasks in parallel, each in its own job session (depth 1, no nested spawning). Returns per-task final text (truncated) and metadata. Use for independent research/checks; do not use when tasks depend on each other.".into(),
            schema: json!({"type":"object","properties":{"tasks":{"type":"array","minItems":2,"maxItems":8},"max_steps":{"type":"integer"},"concurrency":{"type":"integer"}},"required":["tasks"]}),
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

pub fn execute(tool: &str, args: &Value, cwd: &Path, cancel: &AtomicBool) -> ToolOutput {
    match tool {
        "fs.read" => match confine(arg(args, "path"), cwd).and_then(|p| read_text(&p)) {
            Ok(mut s) => {
                kai_protocol::clip_text(&mut s, MAX_READ);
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
            args.get("replace_all")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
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
        "agent.parallel" => ToolOutput::err("agent.parallel é executada pelo daemon"),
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
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.clone());
    walk(&root, &canonical_root, query, &mut hits, 0)?;
    if hits.is_empty() {
        Ok("nenhum resultado".into())
    } else {
        Ok(hits.join("\n"))
    }
}

fn walk(dir: &Path, root: &Path, query: &str, hits: &mut Vec<String>, depth: usize) -> Result<()> {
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
        // `file_type()` é lstat (não segue symlink): link — para dentro ou
        // para fora — nunca é atravessado nem lido (issue #4), como em
        // `kai-daemon/src/files.rs`.
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            // Defesa em profundidade: bind mount/race não pode sair da raiz.
            let Ok(canonical) = path.canonicalize() else {
                continue;
            };
            if !canonical.starts_with(root) {
                continue;
            }
            walk(&path, root, query, hits, depth + 1)?;
        } else if file_type.is_file() {
            let Ok(meta) = entry.metadata() else { continue };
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

/// Normalização lexical (sem tocar o disco): descarta `CurDir` e resolve
/// `ParentDir` com `pop`, preservando raiz/prefixo como em `confine`.
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut norm = PathBuf::new();
    for c in path.components() {
        use std::path::Component;
        match c {
            Component::ParentDir => {
                norm.pop();
            }
            Component::CurDir => {}
            other => norm.push(other.as_os_str()),
        }
    }
    norm
}

/// Recusa `path` se qualquer componente estritamente abaixo de `base` que
/// exista (`symlink_metadata`) for um symlink. Componentes inexistentes não
/// têm link a seguir; o próprio `base` é ignorado (a raiz canônica já o
/// resolveu). Vale também para o componente final (arquivo/link).
fn reject_symlink_components(path: &Path, base: &Path) -> Result<()> {
    let mut cur = PathBuf::new();
    for c in path.components() {
        use std::path::Component;
        match c {
            Component::CurDir => continue,
            Component::ParentDir => {
                cur.pop();
                continue;
            }
            other => cur.push(other.as_os_str()),
        }
        if cur == base || !cur.starts_with(base) {
            continue;
        }
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(anyhow!(
                    "escrita recusada: componente symlink no caminho: {}",
                    cur.display()
                ));
            }
        }
    }
    Ok(())
}

/// For writes the file may not exist yet, so canonicalize the nearest
/// existing ancestor of the parent, require it to stay inside the
/// workspace, and rebuild the resolved path from it plus the remaining
/// (nonexistent) components and the final file name. This closes the
/// escape where the parent does not exist yet (`link/novo/file.txt` with
/// `link` pointing outside): a purely lexical `starts_with` check would
/// pass and `create_dir_all` would then follow the link out of the
/// workspace. Any existing symlink component below the workspace is also
/// refused outright (fail-closed), including a symlinked final file.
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
    let norm = normalize_lexical(&joined);
    let root = cwd.canonicalize()?;
    let parent = norm
        .parent()
        .ok_or_else(|| anyhow!("path sem diretório pai: {}", norm.display()))?;
    let file_name = norm
        .file_name()
        .ok_or_else(|| anyhow!("path sem nome de arquivo: {}", norm.display()))?;
    let ancestor = parent
        .ancestors()
        .find(|preset| preset.exists())
        .ok_or_else(|| anyhow!("nenhum ancestral existente para: {}", parent.display()))?;
    let canonical_ancestor = ancestor.canonicalize()?;
    if !canonical_ancestor.starts_with(&root) {
        return Err(anyhow!(
            "escrita fora do workspace: {}",
            canonical_ancestor.display()
        ));
    }
    let remaining = parent
        .strip_prefix(ancestor)
        .map_err(|_| anyhow!("ancestral não é prefixo do caminho: {}", parent.display()))?;
    let resolved = canonical_ancestor.join(remaining).join(file_name);
    reject_symlink_components(&norm, &normalize_lexical(cwd))?;
    reject_symlink_components(&resolved, &root)?;
    Ok(resolved)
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
    Ok(format!(
        "editado {raw} ({n} bytes, {count} substituição(ões))"
    ))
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
        out.push_str(&format!(
            "\n[... cortado em {GLOB_MAX_RESULTS} resultados ...]"
        ));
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

/// Mata o grupo inteiro do comando (filhos e netos em background
/// incluídos): SIGTERM ao grupo, ~200 ms de graça e SIGKILL ao grupo,
/// com `child.kill()` de reserva caso o grupo já tenha sumido.
fn kill_process_group(child: &mut std::process::Child) {
    let pgid = child.id() as libc::pid_t;
    unsafe {
        libc::kill(-pgid, libc::SIGTERM);
    }
    std::thread::sleep(Duration::from_millis(200));
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn capture_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Lê no máximo MAX_OUTPUT + 1 bytes do arquivo de captura: nunca aloca
/// o arquivo inteiro (o +1 preserva a detecção de truncamento do clip).
/// Saída que não é UTF-8 válido (ou cortada no meio de um caractere)
/// cai para leitura lossy limitada ao mesmo teto.
fn read_capture_limited(path: &Path) -> String {
    let Ok(file) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut text = String::new();
    if file
        .take((MAX_OUTPUT + 1) as u64)
        .read_to_string(&mut text)
        .is_ok()
    {
        return text;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = file.take((MAX_OUTPUT + 1) as u64).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn run_shell(command: &str, cwd: &Path, timeout: Duration, cancel: &AtomicBool) -> ToolOutput {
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
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .env_clear();
    for key in [
        "PATH", "HOME", "LANG", "LC_ALL", "TERM", "USER", "SHELL", "TMPDIR",
    ] {
        if let Ok(v) = std::env::var(key) {
            cmd.env(key, v);
        }
    }
    // Sessão/grupo próprio: cancel/timeout/teto matam o grupo inteiro
    // (issue #10), incluindo netos deixados em background pelo `sh`.
    use std::os::unix::process::CommandExt;
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&out_path);
            let _ = std::fs::remove_file(&err_path);
            return ToolOutput::err(format!("falha ao executar: {e}"));
        }
    };
    let started = Instant::now();
    let mut killed_reason: Option<&str> = None;
    loop {
        // Teto durante a execução, checado antes do try_wait: um comando
        // rápido que já terminou acima do teto também é marcado (a
        // saída dele nunca é lida por inteiro, ver read_capture_limited).
        if capture_len(&out_path) + capture_len(&err_path) > (2 * MAX_OUTPUT) as u64 {
            kill_process_group(&mut child);
            killed_reason = Some("saída excedeu o teto");
            break;
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(e) => return ToolOutput::err(format!("erro ao aguardar processo: {e}")),
        }
        if cancel.load(Ordering::SeqCst) {
            kill_process_group(&mut child);
            killed_reason = Some("cancelado pelo usuário");
            break;
        }
        if started.elapsed() > timeout {
            kill_process_group(&mut child);
            killed_reason = Some("timeout");
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let code = child.wait().ok().and_then(|s| s.code());
    let mut stdout = read_capture_limited(&out_path);
    let mut stderr = read_capture_limited(&err_path);
    let _ = std::fs::remove_file(&out_path);
    let _ = std::fs::remove_file(&err_path);
    let truncated = stdout.len() > MAX_OUTPUT || stderr.len() > MAX_OUTPUT;
    kai_protocol::clip_text(&mut stdout, MAX_OUTPUT);
    kai_protocol::clip_text(&mut stderr, MAX_OUTPUT);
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
    // Anti-SSRF (issue #13): redirects manuais com revalidação de cada
    // salto em `net::fetch_limited`; o corpo devolvido segue limitado a
    // MAX_OUTPUT e exigindo UTF-8 válido, como antes.
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .redirects(0)
        .build();
    let mut bytes = net::fetch_limited(&agent, url, HTTP_GET_MAX_BYTES)?;
    bytes.truncate(MAX_OUTPUT);
    String::from_utf8(bytes).map_err(|_| anyhow!("corpo não é UTF-8"))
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

    /// Regressão (issue #4): symlink aninhado para fora do workspace não é
    /// seguido — arquivo lá fora com a query não vaza; o real dentro aparece.
    #[test]
    fn search_nao_segue_symlink_para_diretorio_fora_do_workspace() {
        let base = tmpdir();
        let dir = base.join("ws");
        let outside = base.join("fora");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(dir.join("reais.txt"), "agulha-fora-teste dentro").unwrap();
        std::fs::write(outside.join("id_rsa"), "agulha-fora-teste segredo-fora").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        let c = AtomicBool::new(false);
        let out = execute("fs.search", &json!({"query":"agulha-fora-teste"}), &dir, &c);
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("reais.txt:1"), "{}", out.content);
        assert!(!out.content.contains("link"), "{}", out.content);
        assert!(!out.content.contains("segredo-fora"), "{}", out.content);
        assert!(!out.content.contains("id_rsa"), "{}", out.content);
    }

    /// Symlink para arquivo dentro do workspace também é pulado
    /// (consistente com `kai-daemon/src/files.rs`): só o real aparece.
    #[test]
    fn search_pula_symlink_para_arquivo_dentro_do_workspace() {
        let dir = tmpdir();
        std::fs::write(dir.join("real.txt"), "agulha-link-teste conteudo-real").unwrap();
        std::os::unix::fs::symlink(dir.join("real.txt"), dir.join("link.txt")).unwrap();
        let c = AtomicBool::new(false);
        let out = execute("fs.search", &json!({"query":"agulha-link-teste"}), &dir, &c);
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("real.txt:1"), "{}", out.content);
        assert!(!out.content.contains("link.txt"), "{}", out.content);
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

    /// Regressão (issue #3): `link -> fora` com pai ainda inexistente
    /// (`link/novo/file.txt`) escapava — a checagem lexical passava e
    /// `create_dir_all` seguia o symlink para fora do workspace.
    #[test]
    fn write_through_symlink_with_nonexistent_parent_is_refused() {
        let base = tmpdir();
        let dir = base.join("ws");
        let outside = base.join("fora");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        let c = AtomicBool::new(false);
        let out = execute(
            "fs.write",
            &json!({"path":"link/novo/file.txt","content":"x"}),
            &dir,
            &c,
        );
        assert!(out.is_error, "{}", out.content);
        assert!(
            !outside.join("novo/file.txt").exists(),
            "fs.write criou arquivo fora do workspace"
        );
        assert!(
            !outside.join("novo").exists(),
            "fs.write criou diretório fora do workspace"
        );
        let out = execute(
            "memory.write",
            &json!({"path":"link/novo/nota.md","content":"x"}),
            &dir,
            &c,
        );
        assert!(out.is_error, "{}", out.content);
        assert!(!outside.join("novo").exists());
    }

    /// Componente final que já é symlink também é recusado (append e
    /// `fs::write` seguiriam o link; nada é criado/alterado fora).
    #[test]
    fn write_to_symlinked_file_is_refused() {
        let base = tmpdir();
        let dir = base.join("ws");
        let outside = base.join("fora");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("alvo.txt"), "original").unwrap();
        std::os::unix::fs::symlink(outside.join("alvo.txt"), dir.join("link.txt")).unwrap();
        let c = AtomicBool::new(false);
        let out = execute(
            "memory.write",
            &json!({"path":"link.txt","content":"x"}),
            &dir,
            &c,
        );
        assert!(out.is_error, "{}", out.content);
        assert_eq!(
            std::fs::read_to_string(outside.join("alvo.txt")).unwrap(),
            "original"
        );
    }

    #[test]
    fn write_inside_workspace_still_works_and_dotdot_refused() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        // Caminho normal, com subdiretórios ainda inexistentes.
        let out = execute(
            "fs.write",
            &json!({"path":"real/novo/sub/file.txt","content":"conteúdo"}),
            &dir,
            &c,
        );
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(
            std::fs::read_to_string(dir.join("real/novo/sub/file.txt")).unwrap(),
            "conteúdo"
        );
        // `..` continua recusado, inclusive fora do início do path.
        for path in ["../escape.txt", "real/../../escape.txt"] {
            let out = execute("fs.write", &json!({"path": path, "content": "x"}), &dir, &c);
            assert!(out.is_error, "{path}: {}", out.content);
        }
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

    /// Regressão (issue #10): saída acima do teto é interrompida rápido,
    /// marcada com o motivo e nunca lida por inteiro (a saída devolvida
    /// fica limitada ao clip de MAX_OUTPUT).
    #[test]
    fn shell_saida_acima_do_teto_mata_e_marca_motivo() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        let started = Instant::now();
        let out = execute(
            "shell.exec",
            &json!({"command":"head -c 200000 /dev/zero | tr '\\0' x", "timeout_secs":5}),
            &dir,
            &c,
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "demorou {:?}",
            started.elapsed()
        );
        assert!(out.is_error, "{}", out.content);
        assert!(
            out.content.contains("saída excedeu o teto"),
            "{}",
            out.content
        );
        assert!(out.content.contains("saída truncada"), "{}", out.content);
        assert!(
            out.content.len() <= MAX_OUTPUT + 1024,
            "len={}",
            out.content.len()
        );
    }

    #[test]
    fn shell_saida_pequena_continua_completa() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        let out = execute(
            "shell.exec",
            &json!({"command":"head -c 1000 /dev/zero | tr '\\0' x"}),
            &dir,
            &c,
        );
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("exit Some(0)"), "{}", out.content);
        assert!(!out.content.contains("truncada"), "{}", out.content);
        assert!(!out.content.contains("excedeu o teto"), "{}", out.content);
        assert!(out.content.matches('x').count() >= 1000, "{}", out.content);
    }

    fn pid_vivo(pid: i32) -> bool {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let Some(end) = stat.rfind(')') else {
            return false;
        };
        let state = stat[end + 1..].trim_start().chars().next().unwrap_or('?');
        !matches!(state, 'Z' | 'X' | 'x')
    }

    fn assert_pid_morto(pid: i32) {
        for _ in 0..50 {
            if !pid_vivo(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        panic!("processo neto {pid} sobreviveu ao kill do grupo");
    }

    fn ler_pid_neto(dir: &Path) -> i32 {
        let text =
            std::fs::read_to_string(dir.join("neto.pid")).expect("neto.pid criado pelo comando");
        text.trim().parse().expect("pid do neto válido")
    }

    /// Regressão (issue #10): neto em background (`sleep 30 &`) não
    /// sobrevive ao timeout — o kill atinge o grupo, não só o `sh`.
    #[test]
    fn shell_timeout_mata_neto_em_background() {
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        let out = execute(
            "shell.exec",
            &json!({"command":"sleep 30 & echo $! > neto.pid; sleep 30", "timeout_secs":1}),
            &dir,
            &c,
        );
        assert!(out.is_error, "{}", out.content);
        assert!(out.content.contains("timeout"), "{}", out.content);
        assert_pid_morto(ler_pid_neto(&dir));
    }

    /// Regressão (issue #10): idem no cancelamento pelo usuário.
    #[test]
    fn shell_cancel_mata_neto_em_background() {
        let dir = tmpdir();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let cancel_thread = std::sync::Arc::clone(&cancel);
        let dir_thread = dir.clone();
        let handle = std::thread::spawn(move || {
            execute(
                "shell.exec",
                &json!({"command":"sleep 30 & echo $! > neto.pid; sleep 30", "timeout_secs":10}),
                &dir_thread,
                &cancel_thread,
            )
        });
        let mut neto: Option<i32> = None;
        for _ in 0..50 {
            if let Ok(text) = std::fs::read_to_string(dir.join("neto.pid")) {
                if let Ok(pid) = text.trim().parse::<i32>() {
                    neto = Some(pid);
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let neto = neto.expect("neto.pid não apareceu dentro do prazo");
        cancel.store(true, Ordering::SeqCst);
        let out = handle.join().expect("thread do shell.exec");
        assert!(out.is_error, "{}", out.content);
        assert!(
            out.content.contains("cancelado pelo usuário"),
            "{}",
            out.content
        );
        assert_pid_morto(neto);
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
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "um três um"
        );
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
        assert!(
            zero.is_error && zero.content.contains("não encontrado"),
            "{}",
            zero.content
        );
        let many = execute(
            "fs.edit",
            &json!({"path":"a.txt","old":"um","new":"q"}),
            &dir,
            &c,
        );
        assert!(
            many.is_error && many.content.contains("replace_all"),
            "{}",
            many.content
        );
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
        assert!(
            shallow.content.contains("src/main.rs"),
            "{}",
            shallow.content
        );
        assert!(!shallow.content.contains("lib.rs"), "{}", shallow.content);
        let deep = execute("fs.glob", &json!({"pattern":"**/*.rs"}), &dir, &c);
        assert!(deep.content.contains("src/sub/lib.rs"), "{}", deep.content);
        assert!(!deep.content.contains("target"), "{}", deep.content);
    }

    #[test]
    fn agent_parallel_spec_declarada_e_execute_exige_daemon() {
        assert!(
            specs().iter().any(|t| t.name == "agent.parallel"),
            "spec de agent.parallel ausente em specs()"
        );
        let dir = tmpdir();
        let c = AtomicBool::new(false);
        let out = execute(
            "agent.parallel",
            &json!({"tasks":["pesquise A","pesquise B"]}),
            &dir,
            &c,
        );
        assert!(out.is_error, "{}", out.content);
        assert!(
            out.content
                .contains("agent.parallel é executada pelo daemon"),
            "{}",
            out.content
        );
    }
}

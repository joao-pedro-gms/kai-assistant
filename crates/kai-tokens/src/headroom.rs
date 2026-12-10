//! Headroom-style compression of tool outputs before the model reads them.
//!
//! Two backends, one interface:
//! - **Native** (always available): SmartCrusher-like JSON crushing
//!   (first/last + error items + statistical outliers + even sampling),
//!   error-preserving log dedup, diff condensation, generic head/tail caps.
//! - **External**: the real `headroom-ai` Python library (`compress()`) in a
//!   venv the daemon can install with `kai tokens headroom-install`. Driven
//!   over stdin/stdout JSON; any failure falls back to native.
//!
//! Compression is reversible (CCR): callers store the original by id and the
//! model/user can retrieve it later (`headroom.retrieve`).

use crate::estimate_tokens;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::{net::UnixStream, process::CommandExt};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct CompressOutcome {
    pub text: String,
    pub tokens_before: u64,
    pub tokens_after: u64,
    pub kind: String,
    pub changed: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct NativeCfg {
    /// Only compress outputs at least this many estimated tokens.
    pub min_tokens: u64,
    /// Max items kept from a crushed JSON array.
    pub max_items: usize,
}

impl Default for NativeCfg {
    fn default() -> Self {
        Self {
            min_tokens: 250,
            max_items: 50,
        }
    }
}

const ERROR_MARKERS: &[&str] = &[
    "error",
    "fatal",
    "panic",
    "exception",
    "traceback",
    "failed",
    "failure",
    "denied",
    "timeout",
    "abort",
];

fn contains_error(text: &str) -> bool {
    let lower = text.to_lowercase();
    ERROR_MARKERS.iter().any(|m| lower.contains(m))
}

fn is_routine_log(line: &str) -> bool {
    let u = line.to_uppercase();
    u.contains("INFO") || u.contains("DEBUG") || u.contains("TRACE")
}

/// Compress one tool output. `kind` in the outcome reports what fired:
/// `json`, `diff`, `log`, `generic`, `external` or `none`.
pub fn compress_native(text: &str, cfg: NativeCfg) -> CompressOutcome {
    let before = estimate_tokens(text);
    let unchanged = |kind: &str| CompressOutcome {
        text: text.to_string(),
        tokens_before: before,
        tokens_after: before,
        kind: kind.to_string(),
        changed: false,
    };
    if before < cfg.min_tokens || text.trim().is_empty() {
        return unchanged("none");
    }

    // 1) JSON (arrays, or objects carrying a large array).
    let trimmed = text.trim();
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(crushed) = crush_json_value(&v, cfg) {
                let out = serde_json::to_string(&crushed).unwrap_or_default();
                return finish(text.to_string(), out, before, "json");
            }
        }
    }

    // 2) Diffs.
    if looks_like_diff(text) {
        let out = condense_diff(text);
        if estimate_tokens(&out) < before {
            return finish(text.to_string(), out, before, "diff");
        }
    }

    // 3) Logs / line-oriented text.
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() >= 40 {
        let out = compress_lines(&lines, cfg);
        if estimate_tokens(&out) < before {
            return finish(text.to_string(), out, before, "log");
        }
    }

    // 4) Generic head/tail cap for anything else large.
    if before > cfg.min_tokens * 4 {
        let out = head_tail(text, cfg);
        if estimate_tokens(&out) < before {
            return finish(text.to_string(), out, before, "generic");
        }
    }
    unchanged("none")
}

fn finish(_orig: String, text: String, before: u64, kind: &str) -> CompressOutcome {
    let after = estimate_tokens(&text);
    CompressOutcome {
        text,
        tokens_before: before,
        tokens_after: after,
        kind: kind.to_string(),
        changed: after < before,
    }
}

fn looks_like_diff(text: &str) -> bool {
    let mut plus = 0;
    let mut minus = 0;
    let mut hunks = 0;
    for line in text.lines().take(400) {
        if line.starts_with("@@") {
            hunks += 1;
        } else if line.starts_with('+') && !line.starts_with("+++") {
            plus += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            minus += 1;
        }
    }
    hunks >= 1 && plus + minus >= 3
}

fn condense_diff(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut context_left = 0usize;
    let mut dropped: usize = 0;
    let flush_dropped = |out: &mut Vec<String>, dropped: &mut usize| {
        if *dropped > 0 {
            out.push(format!("… [{dropped} linhas de contexto omitidas]"));
            *dropped = 0;
        }
    };
    for line in text.lines() {
        if line.starts_with("diff --git")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("@@")
            || line.starts_with('+')
            || line.starts_with('-')
        {
            flush_dropped(&mut out, &mut dropped);
            out.push(line.to_string());
            context_left = 1;
        } else if context_left > 0 {
            out.push(line.to_string());
            context_left -= 1;
        } else {
            dropped += 1;
        }
        if out.len() > 600 {
            out.push("… [diff truncado (headroom)]".to_string());
            break;
        }
    }
    flush_dropped(&mut out, &mut dropped);
    out.join("\n")
}

fn compress_lines(lines: &[&str], cfg: NativeCfg) -> String {
    // Deduplicate consecutive repeats first: `INFO x` ×3000 -> one line + count.
    let mut deduped: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let mut j = i + 1;
        while j < lines.len() && lines[j] == lines[i] {
            j += 1;
        }
        if j - i > 1 {
            deduped.push(format!("{} ×{}", lines[i], j - i));
        } else {
            deduped.push(lines[i].to_string());
        }
        i = j;
    }

    let has_errors = deduped.iter().any(|l| contains_error(l));
    let budget = (cfg.min_tokens as usize / 2).max(120);
    if deduped.len() <= budget {
        return deduped.join("\n");
    }

    if has_errors {
        // Keep every error line (capped), plus first/last routine lines.
        let mut kept: Vec<String> = Vec::new();
        let mut routine: Vec<String> = Vec::new();
        for l in &deduped {
            if contains_error(l) {
                kept.push(l.clone());
            } else if is_routine_log(l) {
                routine.push(l.clone());
            } else {
                kept.push(l.clone());
            }
        }
        let dropped = routine.len().saturating_sub(6);
        let mut out: Vec<String> = Vec::new();
        out.extend(routine.iter().take(3).cloned());
        if dropped > 0 {
            out.push(format!("… [{dropped} linhas de rotina omitidas]"));
        }
        out.extend(
            routine
                .iter()
                .skip(routine.len().saturating_sub(3))
                .cloned(),
        );
        out.extend(kept.iter().take(200).cloned());
        if kept.len() > 200 {
            out.push(format!("… [{} linhas de erro omitidas]", kept.len() - 200));
        }
        out.join("\n")
    } else {
        head_tail_lines(&deduped, budget)
    }
}

fn head_tail_lines(lines: &[String], budget: usize) -> String {
    let head = budget * 2 / 3;
    let tail = budget - head;
    let mut out: Vec<String> = lines.iter().take(head).cloned().collect();
    let dropped = lines.len().saturating_sub(head + tail);
    if dropped > 0 {
        out.push(format!("… [{dropped} linhas omitidas]"));
    }
    out.extend(lines.iter().skip(lines.len().saturating_sub(tail)).cloned());
    out.join("\n")
}

fn head_tail(text: &str, cfg: NativeCfg) -> String {
    let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    let budget = (cfg.min_tokens as usize * 2).max(200);
    head_tail_lines(&lines, budget)
}

/// SmartCrusher-like array crushing: boundaries + errors + outliers + sample.
fn crush_json_value(v: &Value, cfg: NativeCfg) -> Option<Value> {
    match v {
        Value::Array(arr) => crush_array(arr, cfg),
        Value::Object(obj) => {
            // Crush the largest array field, if any.
            let mut best: Option<(String, usize)> = None;
            for (k, val) in obj {
                if let Value::Array(a) = val {
                    if best.as_ref().map(|(_, n)| a.len() > *n).unwrap_or(true) {
                        best = Some((k.clone(), a.len()));
                    }
                }
            }
            let (key, _) = best?;
            let mut obj = obj.clone();
            if let Value::Array(arr) = obj.get(&key).cloned()? {
                obj.insert(key, crush_array(&arr, cfg)?);
            }
            Some(Value::Object(obj))
        }
        _ => None,
    }
}

fn item_is_error(item: &Value) -> bool {
    match item {
        Value::Object(obj) => obj.iter().any(|(k, v)| {
            let kl = k.to_lowercase();
            let vl = v.to_string().to_lowercase();
            kl.contains("error")
                || kl.contains("status") && (vl.contains("error") || vl.contains("fail"))
                || vl.contains("\"error\"")
                || vl.contains("fatal")
        }),
        Value::String(s) => contains_error(s),
        _ => false,
    }
}

fn crush_array(arr: &[Value], cfg: NativeCfg) -> Option<Value> {
    if arr.len() <= cfg.max_items + 10 {
        return None;
    }
    let n = arr.len();
    let keep_first = 3usize;
    let keep_last = 2usize;
    let mut keep: Vec<bool> = vec![false; n];
    for i in (0..keep_first.min(n)).chain(n.saturating_sub(keep_last)..n) {
        keep[i] = true;
    }
    let mut errors = 0usize;
    for (i, item) in arr.iter().enumerate() {
        if item_is_error(item) {
            keep[i] = true;
            errors += 1;
        }
    }
    // Statistical outliers on numeric fields (top-level object keys).
    let mut numeric_keys: Vec<String> = Vec::new();
    if let Some(first) = arr.iter().find_map(|v| {
        if let Value::Object(o) = v {
            Some(o)
        } else {
            None
        }
    }) {
        for (k, val) in first {
            if val.is_number() {
                numeric_keys.push(k.clone());
            }
        }
    }
    for key in &numeric_keys {
        let vals: Vec<f64> = arr
            .iter()
            .filter_map(|it| it.get(key).and_then(|v| v.as_f64()))
            .collect();
        if vals.len() < 8 {
            continue;
        }
        let mean = vals.iter().sum::<f64>() / vals.len() as f64;
        let var = vals.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / vals.len() as f64;
        let sd = var.sqrt();
        if sd == 0.0 {
            continue;
        }
        for (i, item) in arr.iter().enumerate() {
            if let Some(x) = item.get(key).and_then(|v| v.as_f64()) {
                if (x - mean).abs() > 2.0 * sd {
                    keep[i] = true;
                }
            }
        }
    }
    // Evenly sample the rest up to the budget.
    let budget = cfg.max_items;
    let currently = keep.iter().filter(|b| **b).count();
    if currently < budget {
        let remaining = (budget - currently) as f64;
        let candidates: Vec<usize> = (0..n).filter(|i| !keep[*i]).collect();
        let step = (candidates.len() as f64 / remaining.max(1.0)).max(1.0);
        let mut picked = 0usize;
        let mut idx = 0.0f64;
        while (picked as f64) < remaining && (idx as usize) < candidates.len() {
            keep[candidates[idx as usize]] = true;
            picked += 1;
            idx += step;
        }
    }
    let kept_count = keep.iter().filter(|b| **b).count();
    let omitted = n - kept_count;
    if omitted == 0 {
        return None;
    }
    let mut out: Vec<Value> = Vec::new();
    let mut marker_inserted = false;
    for (i, item) in arr.iter().enumerate() {
        if keep[i] {
            out.push(item.clone());
        } else if !marker_inserted {
            marker_inserted = true;
            out.push(json!({"_headroom_omitted": omitted, "_note": "itens omitidos; originais no CCR local (headroom.retrieve)"}));
        }
    }
    let _ = errors;
    Some(Value::Array(out))
}

// ------------------------------------------------------------ external -----

/// Drives the real `headroom-ai` Python library over a subprocess.
///
/// Protocol: stdin JSON `{"text": ..., "kind": ..., "model": ...}`, stdout
/// JSON `{"text": ..., "tokens_before": N, "tokens_after": M}`. The Python
/// side builds a tool-message envelope so Headroom's own pipeline (SmartCrusher
/// etc.) sees the payload exactly as a tool result.
pub struct ExternalHeadroom {
    pub python: PathBuf,
    pub model: String,
}

const EXTERNAL_SCRIPT: &str = r#"
import json, sys
from headroom import compress
data = json.load(sys.stdin)
text = data.get("text", "")
msgs = [
    {"role": "user", "content": "analyze"},
    {"role": "assistant", "content": None,
     "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "t", "arguments": "{}"}}]},
    {"role": "tool", "tool_call_id": "c1", "content": text},
]
r = compress(msgs, model=data.get("model") or "gpt-4o-mini")
c = r.messages[-1].get("content")
if isinstance(c, list):
    c = "".join(p.get("text", "") if isinstance(p, dict) else str(p) for p in c)
json.dump({"text": c, "tokens_before": r.tokens_before, "tokens_after": r.tokens_after}, sys.stdout)
"#;

const INPUT_LIMIT: usize = 8 * 1024 * 1024;
const STDOUT_LIMIT: usize = 8 * 1024 * 1024;
const STDERR_LIMIT: usize = 64 * 1024;

// Bound the encoded request as well as the original text (JSON can expand it).
#[derive(Default)]
struct ExternalInput(Vec<u8>);

impl Write for ExternalInput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > INPUT_LIMIT - self.0.len() {
            return Err(io::Error::other("limite de stdin (8 MiB) excedido"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ExternalHeadroom {
    pub fn new(python: PathBuf, model: String) -> Self {
        Self { python, model }
    }

    /// Candidate python executables, in order: configured, the daemon-managed
    /// venv (`~/.local/share/kai/headroom/bin/python`), then `python3`.
    pub fn candidates(configured: Option<&str>, data_dir: &std::path::Path) -> Vec<PathBuf> {
        let mut v = Vec::new();
        if let Some(p) = configured {
            if !p.is_empty() {
                v.push(PathBuf::from(p));
            }
        }
        v.push(data_dir.join("headroom/bin/python"));
        v.push(data_dir.join("headroom/bin/python3"));
        v.push(PathBuf::from("python3"));
        v
    }

    pub fn venv_python(data_dir: &std::path::Path) -> PathBuf {
        data_dir.join("headroom/bin/python")
    }

    /// Is `headroom` importable by this interpreter? (Offline, short timeout.)
    pub fn available(python: &std::path::Path) -> bool {
        run_external(
            Command::new(python).args([
                "-c",
                "import headroom; print(getattr(headroom, '__version__', 'ok'))",
            ]),
            &[],
            Duration::from_secs(3),
        )
        .is_ok_and(|out| out.status.success())
    }

    pub fn compress_text(&self, text: &str) -> Result<CompressOutcome, String> {
        #[derive(serde::Serialize)]
        struct Request<'a> {
            text: &'a str,
            model: &'a str,
        }
        let mut payload = ExternalInput::default();
        serde_json::to_writer(
            &mut payload,
            &Request {
                text,
                model: &self.model,
            },
        )
        .map_err(|e| format!("headroom externo: {e}"))?;
        let output = run_external(
            Command::new(&self.python).args(["-c", EXTERNAL_SCRIPT]),
            &payload.0,
            Duration::from_secs(30),
        )?;
        if !output.status.success() {
            return Err(external_error(
                &format!("falhou ({})", output.status),
                &output.stderr,
            ));
        }
        let v: Value = serde_json::from_slice(&output.stdout)
            .map_err(|e| format!("resposta inválida do headroom: {e}"))?;
        let compressed = v
            .get("text")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        let before = v
            .get("tokens_before")
            .and_then(|t| t.as_u64())
            .unwrap_or_else(|| estimate_tokens(text));
        let after = v
            .get("tokens_after")
            .and_then(|t| t.as_u64())
            .unwrap_or_else(|| estimate_tokens(&compressed));
        Ok(CompressOutcome {
            text: compressed,
            tokens_before: before,
            tokens_after: after,
            kind: "external".into(),
            changed: after < before,
        })
    }

    /// Install `headroom-ai` into the daemon-managed venv with `uv`
    /// (falling back to stdlib venv+pip). Returns the combined log tail.
    pub fn install(data_dir: &std::path::Path) -> Result<String, String> {
        let venv = data_dir.join("headroom");
        let python = Self::venv_python(data_dir);
        let mut log = String::new();
        let run = |cmd: &mut Command| -> Result<std::process::Output, String> {
            cmd.output()
                .map_err(|e| format!("falha ao executar {:?}: {e}", cmd.get_program()))
        };
        if !python.exists() {
            let created = run(Command::new("uv").arg("venv").arg(&venv));
            match created {
                Ok(o) if o.status.success() => log.push_str("uv venv ok\n"),
                _ => {
                    let o = run(Command::new("python3").arg("-m").arg("venv").arg(&venv))?;
                    if !o.status.success() {
                        return Err(format!(
                            "não consegui criar o venv em {}: {}",
                            venv.display(),
                            String::from_utf8_lossy(&o.stderr)
                        ));
                    }
                    log.push_str("python3 -m venv ok\n");
                }
            }
        }
        let installed = run(Command::new("uv")
            .args(["pip", "install", "--python"])
            .arg(&python)
            .arg("headroom-ai"));
        match installed {
            Ok(o) if o.status.success() => {
                log.push_str(&String::from_utf8_lossy(&o.stdout));
                log.push_str(&String::from_utf8_lossy(&o.stderr));
            }
            _ => {
                let pip = python.with_file_name("pip");
                let o = run(Command::new(&pip).args(["install", "headroom-ai"]))?;
                if !o.status.success() {
                    return Err(format!(
                        "uv pip e pip falharam:\n{}",
                        String::from_utf8_lossy(&o.stderr)
                            .chars()
                            .take(1500)
                            .collect::<String>()
                    ));
                }
                log.push_str(&String::from_utf8_lossy(&o.stdout));
            }
        }
        if !Self::available(&python) {
            return Err(format!(
                "instalação concluída mas `import headroom` falha com {}",
                python.display()
            ));
        }
        Ok(log.chars().take(4000).collect())
    }
}

fn external_error(message: &str, stderr: &[u8]) -> String {
    let diagnostic: String = String::from_utf8_lossy(stderr)
        .trim()
        .chars()
        .take(500)
        .collect();
    if diagnostic.is_empty() {
        format!("headroom externo {message}")
    } else {
        format!("headroom externo {message}: {diagnostic}")
    }
}

fn run_external(cmd: &mut Command, input: &[u8], timeout: Duration) -> Result<Output, String> {
    // Only the parent's ends are nonblocking. The Python JSON protocol still
    // uses ordinary blocking stdio, while every parent read/write has the same deadline.
    fn channel() -> Result<(UnixStream, Stdio), String> {
        let (parent, child) = UnixStream::pair().map_err(|e| format!("canal do headroom: {e}"))?;
        parent
            .set_nonblocking(true)
            .map_err(|e| format!("canal do headroom: {e}"))?;
        Ok((parent, Stdio::from(OwnedFd::from(child))))
    }

    let (stdin, child_stdin) = if input.is_empty() {
        (None, Stdio::null())
    } else {
        let (stdin, child_stdin) = channel()?;
        (Some(stdin), child_stdin)
    };
    let (stdout, child_stdout) = channel()?;
    let (stderr, child_stderr) = channel()?;
    let deadline = Instant::now() + timeout;
    let child = cmd
        .env("HEADROOM_OFFLINE", "1")
        .stdin(child_stdin)
        .stdout(child_stdout)
        .stderr(child_stderr)
        .process_group(0)
        .spawn()
        .map_err(|e| format!("spawn python falhou: {e}"));
    // Command keeps its own copies of child-side descriptors. Close those
    // copies before waiting for EOF.
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = child?;
    let mut stderr_bytes = Vec::new();
    match exchange(
        &mut child,
        stdin,
        stdout,
        stderr,
        input,
        &mut stderr_bytes,
        deadline,
    ) {
        Ok((status, _, false)) if status.success() => Err(external_error(
            "fechou stdin antes de receber a entrada",
            &stderr_bytes,
        )),
        Ok((status, stdout, _)) => Ok(Output {
            status,
            stdout,
            stderr: stderr_bytes,
        }),
        Err(error) => {
            stop_external(&mut child);
            Err(external_error(&error.to_string(), &stderr_bytes))
        }
    }
}

fn read_pipe(pipe: &mut Option<UnixStream>, buffer: &mut [u8]) -> io::Result<usize> {
    let Some(stream) = pipe else {
        return Ok(0);
    };
    match stream.read(buffer) {
        Ok(0) => {
            *pipe = None;
            Ok(0)
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(0)
        }
        result => result,
    }
}

fn exchange(
    child: &mut Child,
    mut stdin: Option<UnixStream>,
    stdout: UnixStream,
    stderr: UnixStream,
    mut input: &[u8],
    stderr_bytes: &mut Vec<u8>,
    deadline: Instant,
) -> io::Result<(std::process::ExitStatus, Vec<u8>, bool)> {
    let (mut stdout, mut stderr) = (Some(stdout), Some(stderr));
    let mut stdout_bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "estourou o timeout",
            ));
        }
        let stderr_read = read_pipe(&mut stderr, &mut buffer)?;
        let keep = stderr_read.min(STDERR_LIMIT - stderr_bytes.len());
        stderr_bytes.extend_from_slice(&buffer[..keep]);
        let stdout_read = read_pipe(&mut stdout, &mut buffer)?;
        if stdout_read > STDOUT_LIMIT - stdout_bytes.len() {
            return Err(io::Error::other("excedeu o limite de stdout (8 MiB)"));
        }
        stdout_bytes.extend_from_slice(&buffer[..stdout_read]);

        let mut written = 0;
        if let Some(stream) = &mut stdin {
            match stream.write(&input[..input.len().min(buffer.len())]) {
                Ok(n) => {
                    written = n;
                    input = &input[n..];
                    if input.is_empty() {
                        stdin = None; // EOF for json.load(sys.stdin).
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => stdin = None,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e),
            }
        }

        // Delay reaping until EOF, so a descendant retaining a descriptor can't
        // hang the exchange or leave the process group without a reserved PID.
        if stdout.is_none() && stderr.is_none() {
            if let Some(status) = child.try_wait()? {
                return Ok((status, stdout_bytes, input.is_empty()));
            }
        }
        if (stderr_read | stdout_read | written) == 0 {
            std::thread::sleep(
                Duration::from_millis(5).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}

fn stop_external(child: &mut Child) {
    extern "C" {
        fn kill(pid: std::ffi::c_int, signal: std::ffi::c_int) -> std::ffi::c_int;
    }
    const SIGKILL: std::ffi::c_int = 9;
    // SAFETY: process_group(0) makes the still-unreaped child the leader;
    // a negative PID signals only that dedicated group.
    unsafe { kill(-(child.id() as std::ffi::c_int), SIGKILL) };
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_array_crush_keeps_errors_boundaries_and_outliers() {
        let mut items: Vec<Value> = (0..2000)
            .map(|i| json!({"id": i, "status": "ok", "value": 10}))
            .collect();
        items[500] = json!({"id": 500, "status": "error", "value": 10, "message": "FATAL disk"});
        items[1234] = json!({"id": 1234, "status": "ok", "value": 99999});
        let text = serde_json::to_string(&Value::Array(items)).unwrap();
        let out = compress_native(&text, NativeCfg::default());
        assert!(
            out.changed,
            "deveria comprimir: {} -> {}",
            out.tokens_before, out.tokens_after
        );
        assert!(out.text.contains("FATAL disk"), "erro preservado");
        assert!(out.text.contains("\"id\":0"), "primeiro preservado");
        assert!(out.text.contains("99999"), "outlier preservado");
        assert!(out.text.contains("_headroom_omitted"), "marcador presente");
        assert!(
            out.tokens_after < out.tokens_before / 4,
            "{} -> {}",
            out.tokens_before,
            out.tokens_after
        );
    }

    #[test]
    fn log_dedup_keeps_fatal_and_collapses_info() {
        let mut text = (0..3000)
            .map(|i| format!("INFO step {i} ok"))
            .collect::<Vec<_>>()
            .join("\n");
        text.push_str("\nFATAL disk full\nINFO done");
        let out = compress_native(&text, NativeCfg::default());
        assert!(out.changed);
        assert!(out.text.contains("FATAL disk full"));
        assert!(
            out.text.contains("omitidas")
                || out.text.contains("×")
                || out.tokens_after < out.tokens_before / 10
        );
        assert!(
            out.tokens_after < 400,
            "muito menor: {} -> {}",
            out.tokens_before,
            out.tokens_after
        );
    }

    #[test]
    fn consecutive_duplicates_collapse_with_counts() {
        let text = std::iter::repeat_n("same line here", 600)
            .collect::<Vec<_>>()
            .join("\n");
        let out = compress_native(&text, NativeCfg::default());
        assert!(
            out.text.contains("×600") || out.tokens_after < 50,
            "{}",
            &out.text[..out.text.len().min(200)]
        );
    }

    #[test]
    fn diff_condensation_keeps_changes_drops_context() {
        let mut diff =
            String::from("diff --git a/f.rs b/f.rs\n--- a/f.rs\n+++ b/f.rs\n@@ -1,30 +1,30 @@\n");
        for i in 0..30 {
            diff.push_str(&format!(" context line {i}\n"));
        }
        diff.push_str("-removed line\n+added line\n");
        for i in 30..60 {
            diff.push_str(&format!(" context line {i}\n"));
        }
        let out = compress_native(&diff, NativeCfg::default());
        assert!(out.text.contains("-removed line") && out.text.contains("+added line"));
        assert!(out.text.contains("@@"));
        assert!(
            out.tokens_after < out.tokens_before,
            "{} -> {}",
            out.tokens_before,
            out.tokens_after
        );
    }

    #[test]
    fn small_outputs_are_untouched() {
        let out = compress_native("hello world", NativeCfg::default());
        assert!(!out.changed);
        assert_eq!(out.kind, "none");
    }

    #[test]
    fn external_client_speaks_the_json_protocol() {
        // Fake `python`: ignores -c script, consumes stdin, emits canned JSON.
        let dir = std::env::temp_dir().join(format!("kai-headroom-fake-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fakepython");
        std::fs::write(&fake, "#!/bin/sh\ncat >/dev/null\necho '{\"text\":\"compressed!\\\\nFATAL kept\",\"tokens_before\":1000,\"tokens_after\":25}'\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let client = ExternalHeadroom::new(fake, "gpt-4o-mini".into());
        let out = client
            .compress_text("INFO x\n".repeat(500).as_str())
            .unwrap();
        assert_eq!(out.kind, "external");
        assert_eq!(out.tokens_before, 1000);
        assert_eq!(out.tokens_after, 25);
        assert!(out.text.contains("FATAL"));
        assert!(out.changed);
    }

    #[test]
    fn external_streams_large_io_without_waiting_for_exit() {
        let input = vec![b'x'; 1024 * 1024];
        let output = run_external(
            Command::new("python3").args([
                "-I",
                "-c",
                r#"
import json, sys
sys.stderr.write("a" * (1024 * 1024))
json.dump({"text": "b" * (1024 * 1024)}, sys.stdout)
sys.stdout.flush()
assert len(sys.stdin.buffer.read()) == 1024 * 1024
"#,
            ]),
            &input,
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stderr.len(), STDERR_LIMIT);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["text"].as_str().unwrap().len(), 1024 * 1024);
    }

    #[test]
    fn external_timeout_preserves_stderr_and_reaps_even_with_blocked_stdin() {
        let input = vec![b'x'; 1024 * 1024];
        let start = Instant::now();
        let error = run_external(
            Command::new("python3").args([
                "-I",
                "-c",
                "import os, sys, time; print(os.getpid(), file=sys.stderr, flush=True); time.sleep(30)",
            ]),
            &input,
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5));
        let pid: u32 = error
            .strip_prefix("headroom externo estourou o timeout: ")
            .unwrap_or_else(|| panic!("diagnóstico ausente: {error}"))
            .parse()
            .unwrap();
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn external_rejects_encoded_input_and_stdout_above_their_limits() {
        let client = ExternalHeadroom::new(PathBuf::from("/nonexistent/python"), "test".into());
        let escaped_input = "\0".repeat(INPUT_LIMIT / 2);
        let error = client.compress_text(&escaped_input).unwrap_err();
        assert!(error.contains("limite de stdin"), "{error}");

        let error = run_external(
            Command::new("python3").args([
                "-I",
                "-c",
                "import sys; sys.stdout.write('x' * (9 * 1024 * 1024))",
            ]),
            &[],
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(error.contains("limite de stdout"), "{error}");
    }
}

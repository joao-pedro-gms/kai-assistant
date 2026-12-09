//! RTK (Rust Token Killer) bridge.
//!
//! RTK sits between the agent and dev tools: `rtk git status` runs git and
//! returns a compact summary instead of the raw output. Our shell tool
//! normally runs `sh -c <command>`; when RTK mode is on we rewrite eligible
//! simple commands to `rtk <command>` before execution — the same
//! transparent rewrite RTK's own agent hooks perform. Anything RTK cannot
//! handle still runs (RTK never blocks and passes exit codes through).

use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RtKMode {
    #[default]
    Auto,
    Off,
    Require,
}

impl RtKMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "off" | "none" | "false" | "0" => RtKMode::Off,
            "require" | "required" | "strict" => RtKMode::Require,
            _ => RtKMode::Auto,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            RtKMode::Auto => "auto",
            RtKMode::Off => "off",
            RtKMode::Require => "require",
        }
    }
}

/// Tools for which `rtk <tool> ...` is a filtered proxy (from `rtk --help`).
const PROXY_TOOLS: &[&str] = &[
    "git",
    "gh",
    "glab",
    "cargo",
    "npm",
    "pnpm",
    "bun",
    "bunx",
    "npx",
    "ls",
    "tree",
    "grep",
    "rg",
    "ast-grep",
    "find",
    "docker",
    "kubectl",
    "oc",
    "aws",
    "psql",
    "dotnet",
    "jest",
    "vitest",
    "tsc",
    "eslint",
    "lint",
    "prettier",
    "format",
    "playwright",
    "prisma",
    "next",
    "ng",
    "ctest",
    "wc",
    "curl",
    "wget",
    "env",
    "deps",
    "log",
    "diff",
    "json",
];

pub struct Rtk {
    pub binary: PathBuf,
    support_cache: Mutex<HashMap<String, bool>>,
}

impl Rtk {
    /// Locate the `rtk` binary: explicit path, `$PATH`, `~/.local/bin/rtk`.
    pub fn detect(explicit: Option<&str>) -> Option<Self> {
        if let Some(p) = explicit {
            let pb = PathBuf::from(p);
            if is_executable(&pb) {
                return Some(Self {
                    binary: pb,
                    support_cache: Mutex::new(HashMap::new()),
                });
            }
        }
        if let Ok(path) = std::env::var("PATH") {
            for dir in path.split(':') {
                if dir.is_empty() {
                    continue;
                }
                let cand = PathBuf::from(dir).join("rtk");
                if is_executable(&cand) {
                    return Some(Self {
                        binary: cand,
                        support_cache: Mutex::new(HashMap::new()),
                    });
                }
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            let cand = PathBuf::from(home).join(".local/bin/rtk");
            if is_executable(&cand) {
                return Some(Self {
                    binary: cand,
                    support_cache: Mutex::new(HashMap::new()),
                });
            }
        }
        None
    }

    pub fn version(&self) -> Option<String> {
        let out = Command::new(&self.binary).arg("--version").output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() {
            None
        } else {
            Some(text.lines().next().unwrap_or("").to_string())
        }
    }

    /// Does `rtk <tool>` exist as a subcommand here? Probed once, cached.
    pub fn supports(&self, tool: &str) -> bool {
        if let Some(v) = self.support_cache.lock().unwrap().get(tool) {
            return *v;
        }
        let ok = Command::new(&self.binary)
            .args([tool, "--help"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        self.support_cache
            .lock()
            .unwrap()
            .insert(tool.to_string(), ok);
        ok
    }

    /// Rewrite a simple shell command to its RTK form, when eligible.
    /// Returns `None` when the command must run untouched (compound shell,
    /// already filtered, unsupported tool, or RTK unavailable).
    pub fn rewrite(&self, command: &str) -> Option<String> {
        rewrite_command(command, &self.binary, |tool| self.supports(tool))
    }

    /// `rtk gain --format json` parsed, when available.
    pub fn gain(&self) -> Option<Value> {
        let out = Command::new(&self.binary)
            .args(["gain", "--format", "json"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        serde_json::from_slice(&out.stdout).ok()
    }
}

/// Pure rewrite rule (testable without the binary): only simple commands —
/// a single command line, no shell operators, no substitutions — whose first
/// word RTK proxies. `cat <file>` maps to `rtk read <file>`.
pub fn rewrite_command(
    command: &str,
    binary: &std::path::Path,
    supports: impl Fn(&str) -> bool,
) -> Option<String> {
    let cmd = command.trim();
    if cmd.is_empty() || cmd.contains('\n') {
        return None;
    }
    // Already going through RTK (by name or full path).
    let first = cmd.split_whitespace().next()?;
    if first == "rtk" || first == binary {
        return None;
    }
    // Compound shell stays untouched: rewriting inside pipes/redirects could
    // change semantics, and RTK's own hooks only rewrite simple invocations.
    if cmd
        .chars()
        .any(|c| matches!(c, ';' | '&' | '|' | '>' | '<' | '`' | '$' | '\n'))
    {
        return None;
    }
    let bin = binary
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "rtk".into());
    if first == "cat" || first == "head" || first == "tail" {
        // `rtk read` is the filtered reader; flags would change meaning too
        // much for head/tail, so only plain `cat <path>` rewrites.
        if first == "cat" && supports("read") {
            let rest = cmd.strip_prefix("cat")?.trim();
            if !rest.is_empty() && !rest.starts_with('-') {
                return Some(format!("{bin} read {rest}"));
            }
        }
        return None;
    }
    if PROXY_TOOLS.contains(&first) && supports(first) {
        return Some(format!("{bin} {cmd}"));
    }
    None
}

fn is_executable(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Run `rtk gain` style probing with a hard timeout for doctor paths.
pub fn probe_timeout() -> Duration {
    Duration::from_secs(5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes(_: &str) -> bool {
        true
    }
    fn no(_: &str) -> bool {
        false
    }

    #[test]
    fn rewrites_simple_supported_commands() {
        let bin = PathBuf::from("rtk");
        assert_eq!(
            rewrite_command("git status", &bin, yes).as_deref(),
            Some("rtk git status")
        );
        assert_eq!(
            rewrite_command("cargo test --workspace", &bin, yes).as_deref(),
            Some("rtk cargo test --workspace")
        );
        assert_eq!(
            rewrite_command("cat src/main.rs", &bin, yes).as_deref(),
            Some("rtk read src/main.rs")
        );
        assert_eq!(
            rewrite_command("rg foo crates", &bin, yes).as_deref(),
            Some("rtk rg foo crates")
        );
    }

    #[test]
    fn leaves_compound_and_unknown_commands_alone() {
        let bin = PathBuf::from("rtk");
        assert_eq!(rewrite_command("git status && ls", &bin, yes), None);
        assert_eq!(rewrite_command("echo hi | wc -l", &bin, yes), None);
        assert_eq!(rewrite_command("ls > /tmp/x", &bin, yes), None);
        assert_eq!(rewrite_command("echo $HOME", &bin, yes), None);
        assert_eq!(rewrite_command("rtk git status", &bin, yes), None);
        assert_eq!(rewrite_command("./build.sh", &bin, yes), None);
        assert_eq!(rewrite_command("unknown-tool --x", &bin, yes), None);
        assert_eq!(
            rewrite_command("git status", &bin, no),
            None,
            "sem suporte do binário, não reescreve"
        );
        assert_eq!(
            rewrite_command("cat -n f.rs", &bin, yes),
            None,
            "flags de cat não viram read"
        );
        assert_eq!(rewrite_command("head -5 f.rs", &bin, yes), None);
        assert_eq!(rewrite_command("", &bin, yes), None);
    }

    #[test]
    fn mode_parsing() {
        assert_eq!(RtKMode::parse("auto"), RtKMode::Auto);
        assert_eq!(RtKMode::parse("off"), RtKMode::Off);
        assert_eq!(RtKMode::parse("require"), RtKMode::Require);
        assert_eq!(RtKMode::parse(""), RtKMode::Auto);
    }

    #[test]
    fn detect_finds_installed_rtk_when_present() {
        // This dev environment has rtk; CI may not. Either answer is valid,
        // but detection must never panic or invent a path.
        if let Some(r) = Rtk::detect(None) {
            assert!(r.binary.to_string_lossy().ends_with("rtk"));
            let _ = r.version();
        }
    }
}

//! Knowledge files: Markdown chunking, hashes, and declarative Skills.
//!
//! The daemon indexes these files into SQLite; it never writes them on its own.
//! Writing is a governed action (`memory.write`) performed by the tools layer.

use anyhow::Result;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub path: String,
    pub heading: String,
    pub content: String,
    pub sha: String,
}

pub fn sha256(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    format!("{:x}", h.finalize())
}

/// Split a Markdown document at `#`/`##`/`###` headings, then cap each section
/// at roughly `max_chars` so one giant section does not swallow the index.
pub fn chunk_markdown(path: &str, text: &str, max_chars: usize) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut heading = String::from("(intro)");
    let mut buf = String::new();
    let flush = |heading: &str, buf: &mut String, out: &mut Vec<Chunk>| {
        let trimmed = buf.trim();
        if trimmed.is_empty() {
            return;
        }
        let sha = sha256(trimmed);
        // Split oversized sections at paragraph boundaries.
        let mut start = 0;
        let chars: Vec<char> = trimmed.chars().collect();
        while start < chars.len() {
            let end = (start + max_chars).min(chars.len());
            let piece: String = chars[start..end].iter().collect();
            out.push(Chunk {
                path: path.into(),
                heading: heading.into(),
                content: piece,
                sha: sha.clone(),
            });
            start = end;
        }
        buf.clear();
    };
    for line in text.lines() {
        let is_heading = line.starts_with('#');
        if is_heading {
            flush(&heading, &mut buf, &mut out);
            heading = line.trim_start_matches('#').trim().to_string();
            if heading.is_empty() {
                heading = "(sem título)".into();
            }
        } else {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    flush(&heading, &mut buf, &mut out);
    out
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Skill {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub task_type: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
    /// Claude Code marks slash-command-only skills with
    /// `disable-model-invocation: true`. They stay loadable (and usable via
    /// `@skill:<nome>` / `/skill <nome>`), but the model must not pick them
    /// on its own, so they are left out of the system-prompt index.
    #[serde(
        default,
        rename = "disable-model-invocation",
        alias = "disable_model_invocation",
        alias = "disableModelInvocation"
    )]
    pub disable_model_invocation: bool,
}

impl Skill {
    /// Whether the skill belongs in the automatic system-prompt index.
    pub fn auto_indexed(&self) -> bool {
        !self.disabled && !self.disable_model_invocation
    }
}

/// Skills are Markdown files with YAML front matter:
/// ```text
/// ---
/// name: Fix tests
/// task_type: coding
/// ---
/// instructions...
/// ```
pub fn parse_skill(text: &str) -> Result<Skill> {
    let mut skill = Skill::default();
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            let header = &rest[..end];
            let mut parsed: Skill = serde_yaml::from_str(header)?;
            if parsed.name.is_empty() {
                parsed.name = "(sem nome)".into();
            }
            body = &rest[end + 4..];
            skill = parsed;
        }
    }
    if skill.instructions.is_empty() {
        skill.instructions = body.trim().to_string();
    }
    Ok(skill)
}

pub fn load_skills(dir: &Path) -> Vec<Skill> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        // Two layouts are accepted:
        // - `<dir>/nome.md` (kAI's original flat layout), and
        // - `<dir>/<nome>/SKILL.md` (Agent Skills layout used by Claude,
        //   Codex, OpenCode and skills.sh).
        // Only `SKILL.md` is read from a skill directory: companion files in
        // `references/` or `scripts/` are not skills themselves.
        let (path, fallback) = if p.is_dir() {
            let skill_file = p.join("SKILL.md");
            if !skill_file.is_file() {
                continue;
            }
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            (skill_file, name)
        } else if p.extension().and_then(|x| x.to_str()) == Some("md") {
            let name = p
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            (p, name)
        } else {
            continue;
        };
        if let Ok(text) = std::fs::read_to_string(&path) {
            match parse_skill(&text) {
                Ok(mut s) => {
                    if s.name == "(sem nome)" || s.name.is_empty() {
                        s.name = fallback;
                    }
                    if !s.disabled {
                        out.push(s);
                    }
                }
                Err(_) => continue,
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Load skills from several roots, highest precedence first. On a name
/// collision (case-insensitive) the first root wins; the result is sorted by
/// name for a stable prompt. Both layouts are accepted by [`load_skills`]:
/// flat `<root>/nome.md` and Agent Skills `<root>/<nome>/SKILL.md`.
pub fn load_skills_from(roots: &[PathBuf]) -> Vec<Skill> {
    let mut out: Vec<Skill> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for root in roots {
        for s in load_skills(root) {
            let key = s.name.trim().to_lowercase();
            if key.is_empty() || !seen.insert(key) {
                continue;
            }
            out.push(s);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// All Markdown files under `root`, ignoring build/VCS noise and huge files.
pub fn markdown_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        if depth > 10 || out.len() > 5000 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.')
                || matches!(name.as_str(), "target" | "node_modules" | "dist" | "build")
            {
                continue;
            }
            if p.is_dir() {
                walk(&p, out, depth + 1);
            } else if matches!(
                p.extension().and_then(|x| x.to_str()),
                Some("md") | Some("markdown")
            ) && p
                .metadata()
                .map(|m| m.len() < 2 * 1024 * 1024)
                .unwrap_or(false)
            {
                out.push(p);
            }
        }
    }
    walk(root, &mut out, 0);
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_split_on_headings() {
        let text = "# Perfil\nGosto de café.\n\n## Preferências\nRespostas curtas.\n";
        let chunks = chunk_markdown("notes.md", text, 200);
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().any(|c| c.heading == "Perfil"));
        assert!(chunks.iter().any(|c| c.heading == "Preferências"));
        assert!(chunks[0].sha.len() == 64);
    }

    #[test]
    fn oversized_section_is_split() {
        let text = format!("# Grande\n{}", "x".repeat(1000));
        let chunks = chunk_markdown("big.md", &text, 300);
        assert!(chunks.len() >= 4);
    }

    #[test]
    fn skill_with_frontmatter() {
        let text = "---\nname: Testes\ntask_type: coding\ntools:\n  - shell.exec\n---\nSempre rode cargo test antes de dizer que terminou.\n";
        let s = parse_skill(text).unwrap();
        assert_eq!(s.name, "Testes");
        assert_eq!(s.task_type, "coding");
        assert!(s.instructions.contains("cargo test"));
        assert_eq!(s.tools, vec!["shell.exec"]);
    }

    #[test]
    fn skill_without_frontmatter_uses_body() {
        let s = parse_skill("Apenas instruções.").unwrap();
        assert_eq!(s.instructions, "Apenas instruções.");
    }

    #[test]
    fn load_skills_accepts_flat_and_agent_layouts() {
        let dir = std::env::temp_dir().join(format!("kai-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agente")).unwrap();
        std::fs::create_dir_all(dir.join("sem-skill-md")).unwrap();
        std::fs::write(
            dir.join("flat.md"),
            "---\nname: Flat\ndescription: plano\n---\ncorpo flat",
        )
        .unwrap();
        std::fs::write(
            dir.join("agente/SKILL.md"),
            "---\nname: Agente\ndescription: subpasta\n---\ncorpo agente",
        )
        .unwrap();
        std::fs::write(dir.join("agente/extra.md"), "não é skill").unwrap();
        std::fs::write(dir.join("sem-skill-md/README.md"), "ignorado").unwrap();

        let skills = load_skills(&dir);
        assert_eq!(skills.len(), 2, "flat + <nome>/SKILL.md: {skills:?}");
        assert!(skills.iter().any(|s| s.name == "Flat"));
        assert!(skills.iter().any(|s| s.name == "Agente"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disable_model_invocation_is_parsed_and_not_auto_indexed() {
        let s = parse_skill(
            "---\nname: check\ndescription: roda o CI\ndisable-model-invocation: true\n---\ncorpo",
        )
        .unwrap();
        assert!(s.disable_model_invocation);
        assert!(!s.auto_indexed());
        assert_eq!(s.instructions, "corpo");

        let normal = parse_skill("---\nname: normal\ndescription: x\n---\ncorpo").unwrap();
        assert!(!normal.disable_model_invocation);
        assert!(normal.auto_indexed());
    }

    #[test]
    fn load_skills_from_first_root_wins_on_name_collision() {
        let base = std::env::temp_dir().join(format!("kai-skills-multi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let r1 = base.join("workspace/.claude/skills");
        let r2 = base.join("home/.agents/skills");
        std::fs::create_dir_all(&r1).unwrap();
        std::fs::create_dir_all(r2.join("Compartilhada")).unwrap();
        std::fs::write(
            r1.join("compartilhada.md"),
            "---\nname: Compartilhada\ndescription: raiz 1\n---\nprimeira",
        )
        .unwrap();
        std::fs::write(
            r2.join("Compartilhada/SKILL.md"),
            "---\nname: compartilhada\ndescription: raiz 2\n---\nsegunda",
        )
        .unwrap();
        std::fs::write(
            r2.join("so-r2.md"),
            "---\nname: So-r2\ndescription: exclusiva\n---\ncorpo",
        )
        .unwrap();

        let skills = load_skills_from(&[r1, r2]);
        assert_eq!(skills.len(), 2, "{skills:?}");
        let shared = skills
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case("compartilhada"))
            .unwrap();
        assert_eq!(shared.instructions, "primeira", "primeira raiz deve vencer");
        assert!(skills.iter().any(|s| s.name == "So-r2"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn load_and_chunk_files() {
        let dir = std::env::temp_dir().join(format!("kai-mem-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "# A\nconteúdo A").unwrap();
        std::fs::write(dir.join("b.md"), "# B\nconteúdo B").unwrap();
        let files = markdown_files(&dir);
        assert_eq!(files.len(), 2);
    }
}

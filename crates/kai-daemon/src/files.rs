//! `files.search`: caminhos relativos do workspace para o autocomplete de
//! `@` nos clientes (GUI/TUI/CLI). Só nomes — nunca lê conteúdo.
//!
//! A raiz é o workspace efetivo (`app.workspace()`, já resolvido com o
//! projeto ativo), canonicalizada; a varredura nunca sai dela: symlinks não
//! são seguidos (`symlink_metadata`) nem listados, diretórios ocultos/de
//! build são pulados e a profundidade é limitada. A `query` é substring do
//! caminho relativo, nunca um caminho do cliente.

use crate::app::App;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 6;
const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

/// Diretórios de build/dependências pulados mesmo sem serem ocultos.
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".next",
    ".venv",
    "venv",
    "__pycache__",
];

#[derive(Debug, Clone)]
struct SearchParams {
    query: String,
    limit: usize,
    include_dirs: bool,
}

fn parse_params(p: &Value) -> Result<SearchParams> {
    let query = match p.get("query") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => bail!("parâmetro 'query' deve ser texto"),
    };
    let limit = match p.get("limit") {
        None | Some(Value::Null) => DEFAULT_LIMIT,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| anyhow!("parâmetro 'limit' deve ser um inteiro"))?
            .clamp(1, MAX_LIMIT as u64) as usize,
    };
    let include_dirs = match p.get("dirs") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => bail!("parâmetro 'dirs' deve ser booleano"),
    };
    Ok(SearchParams {
        query,
        limit,
        include_dirs,
    })
}

#[derive(Debug)]
struct Hit {
    path: String,
    name: String,
    dir: bool,
}

/// Rank de ordenação: prefixo do nome primeiro, depois prefixo do caminho,
/// depois qualquer substring; dentro do rank, alfabético pelo caminho.
fn rank_of(hit: &Hit, query_lower: &str) -> u8 {
    if query_lower.is_empty() || hit.name.to_lowercase().starts_with(query_lower) {
        0
    } else if hit.path.to_lowercase().starts_with(query_lower) {
        1
    } else {
        2
    }
}

fn collect(dir: &Path, root: &Path, depth: usize, params: &SearchParams, out: &mut Vec<Hit>) {
    // `depth` é a profundidade de `dir` (a raiz é 0); suas entradas estão em
    // `depth + 1` e só entram até MAX_DEPTH.
    if depth >= MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() {
            continue;
        }
        // Nunca seguir nem listar symlink (para dentro ou para fora).
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            continue;
        }
        let is_dir = file_type.is_dir();
        if !is_dir && !file_type.is_file() {
            continue;
        }
        // Ocultos e diretórios de build não entram nem são atravessados.
        if name.starts_with('.') || (is_dir && SKIP_DIRS.contains(&name.as_str())) {
            continue;
        }
        let rel = match path.strip_prefix(root) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel.to_path_buf(),
            _ => continue,
        };
        // Defesa extra: nenhum componente pode escapar da raiz.
        if rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            continue;
        }
        if !is_dir || params.include_dirs {
            let rel_str = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join("/");
            out.push(Hit {
                path: rel_str,
                name: name.clone(),
                dir: is_dir,
            });
        }
        // Diretórios pulados já caíram no `continue` acima.
        if is_dir {
            collect(&path, root, depth + 1, params, out);
        }
    }
}

fn search_root(root: &Path, params: &SearchParams) -> Value {
    let mut hits: Vec<Hit> = Vec::new();
    collect(root, root, 0, params, &mut hits);

    let query_lower = params.query.to_lowercase();
    if !query_lower.is_empty() {
        hits.retain(|h| h.path.to_lowercase().contains(&query_lower));
    }
    hits.sort_by(|a, b| {
        rank_of(a, &query_lower)
            .cmp(&rank_of(b, &query_lower))
            .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
            .then_with(|| a.path.cmp(&b.path))
    });
    let truncated = hits.len() > params.limit;
    hits.truncate(params.limit);

    json!({
        "files": hits
            .iter()
            .map(|h| json!({"path": h.path, "name": h.name, "dir": h.dir}))
            .collect::<Vec<_>>(),
        "truncated": truncated,
        "root": root.display().to_string(),
    })
}

/// Raiz canônica de `raw` (o workspace efetivo). Erro claro se não existir.
fn canonical_root(raw: &Path) -> Result<PathBuf> {
    raw.canonicalize()
        .map_err(|e| anyhow!("workspace não acessível: {} ({e})", raw.display()))
}

pub fn search(app: &App, p: &Value) -> Result<Value> {
    let params = parse_params(p)?;
    let root = canonical_root(&app.workspace())?;
    Ok(search_root(&root, &params))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn fixture() -> (PathBuf, PathBuf) {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("kai-files-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("ws");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("src/app.css"), "css").unwrap();
        std::fs::write(root.join("src/other.txt"), "txt").unwrap();
        std::fs::write(root.join("README.md"), "oi").unwrap();
        std::fs::write(root.join("apple.txt"), "a").unwrap();
        std::fs::write(root.join("pineapple.txt"), "p").unwrap();
        std::fs::write(root.join(".hidden/secret.txt"), "s").unwrap();
        std::fs::write(root.join(".env"), "SEGREDO").unwrap();
        std::fs::write(root.join("target/built.js"), "b").unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "n").unwrap();
        std::fs::write(outside.join("fora.txt"), "fora").unwrap();
        // Symlinks para fora do workspace: arquivo e diretório.
        std::os::unix::fs::symlink(outside.join("fora.txt"), root.join("link-fora.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linkdir")).unwrap();
        (base, root)
    }

    fn run(root: &Path, params: &SearchParams) -> Vec<Value> {
        let root = canonical_root(root).unwrap();
        search_root(&root, params)["files"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn paths(files: &[Value]) -> Vec<&str> {
        files.iter().map(|f| f["path"].as_str().unwrap()).collect()
    }

    #[test]
    fn devolve_relativos_sem_ocultos_build_nem_symlinks() {
        let (_base, root) = fixture();
        let files = run(
            &root,
            &SearchParams {
                query: String::new(),
                limit: 50,
                include_dirs: false,
            },
        );
        let got = paths(&files);
        assert!(got.contains(&"src/app.css"), "{got:?}");
        assert!(got.contains(&"README.md"), "{got:?}");
        assert!(!got.iter().any(|p| p.contains(".hidden")), "{got:?}");
        assert!(!got.iter().any(|p| p.contains(".env")), "{got:?}");
        assert!(!got.iter().any(|p| p.contains("target")), "{got:?}");
        assert!(!got.iter().any(|p| p.contains("node_modules")), "{got:?}");
        assert!(!got.iter().any(|p| p.contains("link")), "{got:?}");
        assert!(!got.iter().any(|p| p.contains("fora")), "{got:?}");
        assert!(files.iter().all(|f| f["dir"] == false), "{files:?}");
    }

    #[test]
    fn filtra_case_insensitive_e_ordena_prefixo_primeiro() {
        let (_base, root) = fixture();
        let files = run(
            &root,
            &SearchParams {
                query: "APP".to_string(),
                limit: 50,
                include_dirs: false,
            },
        );
        // Nome começando com a query (apple.txt, src/app.css via nome,
        // pineapple.txt só contém) — prefixo antes do alfabético puro.
        assert_eq!(
            paths(&files),
            vec!["apple.txt", "src/app.css", "pineapple.txt"]
        );

        let by_path = run(
            &root,
            &SearchParams {
                query: "src/".to_string(),
                limit: 50,
                include_dirs: false,
            },
        );
        assert_eq!(paths(&by_path), vec!["src/app.css", "src/other.txt"]);
    }

    #[test]
    fn dirs_true_inclui_diretorios_e_limit_trunca() {
        let (_base, root) = fixture();
        let files = run(
            &root,
            &SearchParams {
                query: "src".to_string(),
                limit: 50,
                include_dirs: true,
            },
        );
        let src = files.iter().find(|f| f["path"] == "src").unwrap();
        assert_eq!(src["dir"], true);
        assert_eq!(src["name"], "src");

        let root_c = canonical_root(&root).unwrap();
        let limited = search_root(
            &root_c,
            &SearchParams {
                query: String::new(),
                limit: 2,
                include_dirs: false,
            },
        );
        assert_eq!(limited["files"].as_array().unwrap().len(), 2);
        assert_eq!(limited["truncated"], true);
        assert_eq!(limited["root"], root_c.display().to_string());
    }

    #[test]
    fn profundidade_maxima_seis() {
        let (_base, root) = fixture();
        // Arquivo na profundidade 6 entra; na 7 fica fora.
        let d6 = root.join("a/b/c/d/e");
        std::fs::create_dir_all(&d6).unwrap();
        std::fs::write(d6.join("seis.txt"), "6").unwrap();
        let d7 = d6.join("f");
        std::fs::create_dir_all(&d7).unwrap();
        std::fs::write(d7.join("sete.txt"), "7").unwrap();
        let files = run(
            &root,
            &SearchParams {
                query: "txt".to_string(),
                limit: 50,
                include_dirs: false,
            },
        );
        let got = paths(&files);
        assert!(got.contains(&"a/b/c/d/e/seis.txt"), "{got:?}");
        assert!(!got.contains(&"a/b/c/d/e/f/sete.txt"), "{got:?}");
    }

    #[test]
    fn parse_params_clampa_e_recusa_tipos_errados() {
        let p = parse_params(&json!({})).unwrap();
        assert_eq!(p.query, "");
        assert_eq!(p.limit, 50);
        assert!(!p.include_dirs);
        let p = parse_params(&json!({"query": " x ", "limit": 999, "dirs": true})).unwrap();
        assert_eq!(p.query, "x");
        assert_eq!(p.limit, 200);
        assert!(p.include_dirs);
        assert_eq!(parse_params(&json!({"limit": 0})).unwrap().limit, 1);
        assert!(parse_params(&json!({"limit": "muitos"})).is_err());
        assert!(parse_params(&json!({"query": 3})).is_err());
        assert!(parse_params(&json!({"dirs": "sim"})).is_err());
    }
}

//! Ações locais da interface que não passam pelo daemon: iniciar o daemon,
//! escolher/salvar arquivos pelo diálogo do sistema e abrir um caminho.
//! A GUI nunca grava configuração nem segredos por aqui.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn run(method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "local.start_daemon" => start_daemon(),
        "local.pick_file" => pick_file(
            params["start_dir"].as_str().unwrap_or(""),
            params["kinds"]
                .as_array()
                .map(|a| a.iter().filter_map(|k| k.as_str()).collect::<Vec<_>>())
                .unwrap_or_default(),
        ),
        "local.open_path" => open_path(params["path"].as_str().unwrap_or("")),
        other => Err(format!("ação local desconhecida: {other}")),
    }
}

fn start_daemon() -> Result<Value, String> {
    // 1) unidade systemd do usuário, se instalada
    let systemd = Command::new("systemctl")
        .args(["--user", "start", "kai-daemon.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if matches!(systemd, Ok(s) if s.success()) {
        return Ok(json!({"how": "systemd"}));
    }
    // 2) binário ao lado da GUI, depois no PATH
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let candidates = [
        me.parent().map(|p| p.join("kai-daemon")),
        Some(PathBuf::from("kai-daemon")),
    ];
    for cand in candidates.into_iter().flatten() {
        if cand.is_absolute() && !cand.exists() {
            continue;
        }
        if Command::new(&cand)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            return Ok(json!({"how": "processo"}));
        }
    }
    Err("binário kai-daemon não encontrado (nem unidade systemd kai-daemon.service)".into())
}

fn filter_for(kinds: &[&str]) -> (String, String) {
    let mut exts: Vec<&str> = Vec::new();
    for k in kinds {
        match *k {
            "image" => exts.extend(["png", "jpg", "jpeg", "webp", "gif"]),
            "audio" => exts.extend(["mp3", "wav", "ogg", "flac", "m4a", "webm"]),
            _ => {}
        }
    }
    let globs: Vec<String> = exts.iter().map(|e| format!("*.{e}")).collect();
    (globs.join(" "), "Imagens e áudio".into())
}

fn pick_file(start_dir: &str, kinds: Vec<&str>) -> Result<Value, String> {
    let start = if !start_dir.is_empty() && Path::new(start_dir).is_dir() {
        start_dir.to_string()
    } else {
        kai_client::paths::home().to_string_lossy().to_string()
    };
    let (globs, label) = filter_for(&kinds);
    let attempts: Vec<(String, Vec<String>)> = vec![
        (
            "kdialog".into(),
            vec![
                "--getopenfilename".into(),
                start.clone(),
                if globs.is_empty() {
                    String::new()
                } else {
                    format!("{label} ({globs})")
                },
            ],
        ),
        ("zenity".into(), {
            let mut a = vec![
                "--file-selection".into(),
                format!("--filename={}/", start),
                "--title=Escolher arquivo".into(),
            ];
            if !globs.is_empty() {
                a.push(format!("--file-filter={label} | {globs}"));
            }
            a
        }),
    ];
    for (bin, args) in attempts {
        let out = Command::new(&bin)
            .args(args.iter().filter(|a| !a.is_empty()))
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if path.is_empty() {
                    return Err("cancelado".into());
                }
                return Ok(json!({"path": path}));
            }
            // Diálogo existe e o usuário cancelou.
            Ok(_) => return Err("cancelado".into()),
            Err(_) => continue,
        }
    }
    Err("nenhum seletor de arquivos encontrado (instale kdialog ou zenity)".into())
}

fn open_path(path: &str) -> Result<Value, String> {
    if path.is_empty() || !Path::new(path).exists() {
        return Err(format!("caminho inexistente: {path}"));
    }
    Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| json!({"ok": true}))
        .map_err(|e| format!("xdg-open falhou: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_local_action_errors() {
        assert!(run("local.nope", &json!({})).is_err());
    }

    #[test]
    fn open_path_rejects_missing() {
        assert!(open_path("/caminho/que/nao/existe").is_err());
    }

    #[test]
    fn filters_cover_kinds() {
        let (g, _) = filter_for(&["image", "audio"]);
        assert!(g.contains("*.png") && g.contains("*.mp3"));
    }
}

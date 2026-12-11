//! Ações locais da interface que não passam pelo daemon: iniciar o daemon,
//! escolher/salvar arquivos pelo diálogo do sistema e abrir um caminho.
//! A GUI nunca grava configuração nem segredos por aqui.
//!
//! Falhas distinguem três casos, para a tela poder oferecer a saída certa:
//! cancelamento pelo usuário, ferramenta ausente e ferramenta presente que
//! falhou (a mensagem sempre traz o caminho e a alternativa manual).

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Cancelamento não é erro operacional: as telas o tratam como neutro.
#[allow(dead_code)]
pub const CANCELLED: &str = "cancelado";

pub fn run(method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "local.start_daemon" => start_daemon(params["socket"].as_str().unwrap_or("")),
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

/// Inicia o daemon localmente (systemd do usuário ou binário ao lado da GUI).
#[tauri::command]
pub async fn local_start_daemon(socket: Option<String>) -> Result<Value, String> {
    let params = json!({ "socket": socket.unwrap_or_default() });
    tauri::async_runtime::spawn_blocking(move || run("local.start_daemon", &params))
        .await
        .map_err(|e| e.to_string())?
}

/// Abre o seletor de arquivos do sistema; tipos aceitos: `image`, `audio`.
#[tauri::command]
pub async fn local_pick_file(start_dir: String, kinds: Vec<String>) -> Result<Value, String> {
    let params = json!({ "start_dir": start_dir, "kinds": kinds });
    tauri::async_runtime::spawn_blocking(move || run("local.pick_file", &params))
        .await
        .map_err(|e| e.to_string())?
}

/// Abre um caminho com o aplicativo associado do sistema.
#[tauri::command]
pub async fn local_open_path(path: String) -> Result<Value, String> {
    let params = json!({ "path": path });
    tauri::async_runtime::spawn_blocking(move || run("local.open_path", &params))
        .await
        .map_err(|e| e.to_string())?
}

fn start_daemon(socket: &str) -> Result<Value, String> {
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
    // 2) binário ao lado da GUI, depois no PATH — repassando o socket da GUI,
    // para que o processo iniciado escute exatamente onde a interface procura.
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let candidates = [
        me.parent().map(|p| p.join("kai-daemon")),
        Some(PathBuf::from("kai-daemon")),
    ];
    let mut tried = Vec::new();
    for cand in candidates.into_iter().flatten() {
        if cand.is_absolute() && !cand.exists() {
            continue;
        }
        let mut cmd = Command::new(&cand);
        if !socket.is_empty() {
            cmd.args(["--socket", socket]);
        }
        match cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => return Ok(json!({"how": "processo", "socket": socket})),
            Err(e) => tried.push(format!("{}: {e}", cand.display())),
        }
    }
    Err(missing_daemon_error(socket, &tried))
}

fn missing_daemon_error(socket: &str, tried: &[String]) -> String {
    format!(
        "binário kai-daemon não encontrado (nem unidade systemd kai-daemon.service). \
         Socket esperado: {}. Tentativas: {}. Inicie manualmente com `kai-daemon{}` \
         ou instale a unidade do usuário e tente de novo.",
        if socket.is_empty() { "padrão" } else { socket },
        if tried.is_empty() {
            "nenhum caminho existente".to_string()
        } else {
            tried.join("; ")
        },
        if socket.is_empty() {
            String::new()
        } else {
            format!(" --socket {socket}")
        }
    )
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

/// Código de saída que os seletores usam para "o usuário fechou".
fn is_cancel_code(code: Option<i32>) -> bool {
    code == Some(1)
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
    let mut failed = Vec::new();
    for (bin, args) in attempts {
        let out = Command::new(&bin)
            .args(args.iter().filter(|a| !a.is_empty()))
            .stdin(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if path.is_empty() {
                    return Err(CANCELLED.into());
                }
                return Ok(json!({"path": path}));
            }
            Ok(o) if is_cancel_code(o.status.code()) => return Err(CANCELLED.into()),
            // A ferramenta existe e falhou: informe o motivo e a alternativa.
            Ok(o) => {
                let detail = String::from_utf8_lossy(&o.stderr).trim().to_string();
                failed.push(format!(
                    "{bin} saiu com {} ({})",
                    o.status,
                    if detail.is_empty() {
                        "sem detalhe"
                    } else {
                        &detail
                    }
                ));
            }
            Err(e) => failed.push(format!("{bin}: {e}")),
        }
    }
    Err(format!(
        "Não foi possível abrir o seletor de arquivos. Informe o caminho completo manualmente \
         (por exemplo, {start}/arquivo.png) e tente de novo. Detalhes: {}",
        if failed.is_empty() {
            "nenhum seletor disponível (instale kdialog ou zenity)".to_string()
        } else {
            failed.join("; ")
        }
    ))
}

fn open_path(path: &str) -> Result<Value, String> {
    if path.is_empty() || !Path::new(path).exists() {
        return Err(format!("caminho inexistente: {path}"));
    }
    let mut child = Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("xdg-open indisponível ({e}). Abra manualmente: {path}"))?;
    // O spawn só prova que o processo começou. Uma saída imediata com erro
    // (sem aplicativo associado) precisa aparecer como falha, não como sucesso.
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(json!({"ok": true, "path": path})),
            Ok(Some(status)) => {
                return Err(format!(
                    "xdg-open não conseguiu abrir o arquivo ({status}). \
                     O caminho continua disponível para cópia ou abertura manual: {path}"
                ))
            }
            Ok(None) if Instant::now() >= deadline => return Ok(json!({"ok": true, "path": path})),
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                return Err(format!(
                    "xdg-open iniciado, mas o resultado é desconhecido ({e}). \
                     Abra manualmente: {path}"
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acao_local_desconhecida_erro() {
        assert!(run("local.nope", &json!({})).is_err());
    }

    #[test]
    fn caminho_inexistente_rejeitado() {
        let err = open_path("/caminho/que/nao/existe").unwrap_err();
        assert!(err.contains("/caminho/que/nao/existe"), "{err}");
    }

    #[test]
    fn filtros_cobrem_tipos() {
        let (g, _) = filter_for(&["image", "audio"]);
        assert!(g.contains("*.png") && g.contains("*.mp3"));
    }

    #[test]
    fn cancelamento_so_no_codigo_do_dialogo() {
        assert!(is_cancel_code(Some(1)));
        assert!(!is_cancel_code(Some(2)));
        assert!(!is_cancel_code(None));
        assert!(!is_cancel_code(Some(0)));
    }

    #[test]
    fn erro_sem_daemon_explica_socket_e_alternativa_manual() {
        let err = missing_daemon_error("/tmp/kai-teste.sock", &["x: não encontrado".into()]);
        assert!(err.contains("/tmp/kai-teste.sock"), "{err}");
        assert!(
            err.contains("kai-daemon --socket /tmp/kai-teste.sock"),
            "{err}"
        );
        assert!(err.contains("x: não encontrado"), "{err}");
    }
}

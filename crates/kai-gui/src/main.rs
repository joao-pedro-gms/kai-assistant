//! kai-gui: cliente gráfico do daemon kAI (Tauri v2 + webview).
//!
//! O webview só fala com os comandos deste binário; o único caminho até o
//! daemon é `bridge::rpc`, que embrulha `kai_client::Client::call`. Ações
//! locais (iniciar daemon, diálogos, sons) e preferências ficam aqui, fora
//! do protocolo.

mod audio;
mod bridge;
mod local;
mod prefs;
mod sound;

use bridge::Bridge;
use tauri::Manager;

fn main() -> anyhow::Result<()> {
    let mut socket = kai_client::paths::socket_path();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => {
                socket = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--socket exige caminho"))?
                    .into();
            }
            "-h" | "--help" => {
                println!("kai-gui [--socket CAMINHO]\n\nInterface gráfica do kAI. Conecta ao daemon pelo socket Unix.");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("kai-gui {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => anyhow::bail!("argumento desconhecido: {other} (use --help)"),
        }
    }

    tauri::Builder::default()
        // Single-instance (#113): a segunda instância não abre janela nova
        // nem disputa o `gui.json` — o plugin encerra o processo recém-aberto
        // e este callback só foca/desminimiza a janela existente (`main` em
        // `tauri.conf.json`). Registrado primeiro, como exige o plugin.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            app.manage(Bridge::start(app.handle().clone(), socket.clone()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bridge::rpc,
            bridge::socket_path,
            bridge::connection_state,
            prefs::prefs_get,
            prefs::prefs_set,
            local::local_start_daemon,
            local::local_pick_file,
            local::local_open_path,
            audio::play_sound,
        ])
        .run(tauri::generate_context!())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}

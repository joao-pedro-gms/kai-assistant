use anyhow::{Context, Result};
use kai_core::Profile;
use kai_daemon::app::App;
use kai_daemon::config::Config;
use kai_daemon::{run, server};
use std::path::PathBuf;
use std::sync::Arc;

fn main() -> Result<()> {
    let mut config_path = kai_client::paths::config_path();
    let mut socket_override: Option<PathBuf> = None;
    let mut db_override: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("kai-daemon {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--config" | "-c" => {
                config_path = PathBuf::from(args.next().context("--config exige caminho")?);
            }
            "--socket" | "-s" => {
                socket_override = Some(PathBuf::from(
                    args.next().context("--socket exige caminho")?,
                ));
            }
            "--db" => {
                db_override = Some(PathBuf::from(args.next().context("--db exige caminho")?));
            }
            "--help" | "-h" => {
                println!(
                    "kai-daemon {}\n\nUso: kai-daemon [--config PATH] [--socket PATH] [--db PATH]\n\n\
                     Roda em foreground (pensado para systemd --user).",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(());
            }
            other => eprintln!("[kai] argumento ignorado: {other}"),
        }
    }

    let cfg = Config::load_or_init(&config_path)
        .with_context(|| format!("configuração: {}", config_path.display()))?;
    let socket = socket_override.unwrap_or_else(|| cfg.socket_path());
    let db = db_override.unwrap_or_else(kai_client::paths::db_path);
    let mode = std::fs::metadata(&config_path)
        .map(|m| m.len())
        .unwrap_or(0);
    eprintln!(
        "[kai] iniciando daemon v{} (config {} bytes, workspace {})",
        env!("CARGO_PKG_VERSION"),
        mode,
        cfg.workspace_path().display()
    );
    let app = App::new(cfg, socket.clone(), db)?;
    app.set_config_path(config_path.clone());

    // Scheduler: due jobs run under the narrow autonomous profile.
    {
        let app = app.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            let due = {
                let mut st = app.store.lock().unwrap();
                st.due_jobs(chrono::Utc::now().timestamp())
                    .unwrap_or_default()
            };
            for job in due {
                eprintln!("[kai] job '{}' disparando", job.name);
                match run::spawn_run(
                    app.clone(),
                    run::RunRequest {
                        session_id: job.session_id.clone(),
                        prompt: job.prompt.clone(),
                        profile: Profile::Job,
                        provenance: format!("job:{}", job.name),
                        attachments: vec![],
                        local_only: false,
                        request_id: None,
                        job_id: Some(job.id.clone()),
                        controller: None,
                    },
                ) {
                    Ok(accepted) => {
                        app.emit(
                            &job.session_id,
                            "job.ran",
                            serde_json::json!({"job": job.name, "run_id": accepted.run_id}),
                        );
                    }
                    Err(e) => {
                        // A refused attempt is recorded, never shown as a run.
                        let _ = app
                            .store
                            .lock()
                            .unwrap()
                            .job_start_failed(&job.id, &e.to_string());
                        eprintln!("[kai] job '{}' não rodou: {e}", job.name);
                    }
                }
            }
        });
    }

    // Knowledge watcher.
    {
        let app = app.clone();
        let secs = app.cfg().memory.watch_secs.max(2);
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            app.maybe_reindex();
        });
    }

    server::serve(app.clone(), socket)?;
    Ok(())
}

// Silence "unused" for Arc import if the compiler gets clever.
#[allow(dead_code)]
fn _arc_type(_: Option<Arc<App>>) {}

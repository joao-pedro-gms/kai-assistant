use crate::app::App;
use crate::run;
use crate::settings;
use anyhow::{anyhow, bail, Result};
use kai_core::Profile;
use kai_protocol::{
    methods, read_frame, to_value, write_frame, ApprovalInfo, EventEnvelope, Frame, Request,
    Response, RunInfo, SessionInfo, TurnInfo,
};
use kai_providers::Block;
use serde_json::{json, Value};
use std::io::BufReader;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

pub fn serve(app: Arc<App>, socket: PathBuf) -> Result<()> {
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir)?;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    if socket.exists() {
        if UnixStream::connect(&socket).is_ok() {
            bail!("já existe um daemon escutando em {}", socket.display());
        }
        let _ = std::fs::remove_file(&socket);
    }
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    eprintln!("[kai] daemon escutando em {}", socket.display());
    let cleanup = SocketGuard(socket.clone());
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let app = app.clone();
                std::thread::spawn(move || handle_connection(app, stream));
            }
            Err(e) => eprintln!("[kai] accept falhou: {e}"),
        }
    }
    drop(cleanup);
    Ok(())
}

struct SocketGuard(PathBuf);
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn handle_connection(app: Arc<App>, stream: UnixStream) {
    let conn_id = app.new_connection_id();
    let read_stream = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let writer = Arc::new(Mutex::new(stream));
    let (tx, rx) = channel::<Frame>();
    app.register_connection(conn_id, tx);
    let writer_for_thread = writer.clone();
    let broadcast_thread = std::thread::spawn(move || {
        while let Ok(frame) = rx.recv() {
            let mut w = writer_for_thread.lock().unwrap();
            if write_frame(&mut *w, &frame).is_err() {
                break;
            }
        }
    });

    let mut reader = BufReader::new(read_stream);
    loop {
        match read_frame(&mut reader) {
            Ok(Some(Frame::Request(req))) => {
                let resp = dispatch(&app, &req, conn_id);
                let mut w = writer.lock().unwrap();
                if write_frame(&mut *w, &Frame::Response(resp)).is_err() {
                    break;
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(e) => {
                eprintln!("[kai] conexão {conn_id} encerrada: {e}");
                break;
            }
        }
    }
    app.unregister_connection(conn_id);
    let _ = broadcast_thread.join();
}

fn dispatch(app: &Arc<App>, req: &Request, conn: u64) -> Response {
    match handle(app, &req.method, &req.params, conn) {
        Ok(v) => Response::ok(req.id, v),
        Err(e) => Response::err(req.id, 1, e.to_string()),
    }
}

fn p_str(p: &Value, key: &str) -> Option<String> {
    p.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn actor(conn: u64) -> String {
    format!("client:{conn}")
}

fn require(p: &Value, key: &str) -> Result<String> {
    p_str(p, key)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("parâmetro '{key}' obrigatório"))
}

fn handle(app: &Arc<App>, method: &str, p: &Value, conn: u64) -> Result<Value> {
    match method {
        methods::STATUS => {
            let counts = app.store.lock().unwrap().counts()?;
            Ok(json!({
                "version": env!("CARGO_PKG_VERSION"),
                "protocol": kai_protocol::PROTOCOL_VERSION,
                "pid": std::process::id(),
                "socket": app.socket.display().to_string(),
                "workspace": app.workspace().display().to_string(),
                "uptime_secs": app.started.elapsed().as_secs(),
                "counts": counts,
                "providers": app.registry().info(),
                "mcp_servers": app.mcp.lock().unwrap().server_names(),
            }))
        }
        methods::SESSION_CREATE => {
            let title = p_str(p, "title").unwrap_or_else(|| "nova sessão".into());
            let cwd = p_str(p, "cwd").unwrap_or_else(|| app.workspace().display().to_string());
            let profile = p_str(p, "profile").unwrap_or_else(|| "interactive".into());
            let mut st = app.store.lock().unwrap();
            let s = st.create_session(&title, &cwd, &profile)?;
            Ok(to_value(&s))
        }
        methods::SESSION_LIST => {
            let list = app.store.lock().unwrap().list_sessions()?;
            Ok(to_value(&list))
        }
        methods::SESSION_GET => {
            let sid = require(p, "session_id")?;
            let st = app.store.lock().unwrap();
            let session = st
                .get_session(&sid)?
                .ok_or_else(|| anyhow!("sessão não encontrada"))?;
            let turns = st.turns(&sid)?;
            let approvals = st.pending_approvals(Some(&sid))?;
            let actions = st.recent_actions(&sid, 20)?;
            Ok(json!({
                "session": to_value(&session),
                "turns": to_value(&turns),
                "pending_approvals": to_value(&approvals),
                "recent_actions": to_value(&actions),
            }))
        }
        methods::SESSION_SEND | methods::ASK => {
            let sid = require(p, "session_id")?;
            let prompt = require(p, "prompt")?;
            let profile = match p_str(p, "profile").as_deref() {
                Some("job") => Profile::Job,
                Some("mcp") => Profile::Mcp,
                _ => Profile::Interactive,
            };
            {
                let st = app.store.lock().unwrap();
                if st.get_session(&sid)?.is_none() {
                    return Err(anyhow!("sessão não encontrada: {sid}"));
                }
            }
            // Composição `/` e `@` no caminho central (ADR-0017): expande
            // uma vez aqui para CLI, TUI, GUI e MCP herdarem igual.
            let prompt = {
                let skills_snapshot = app.skills.lock().unwrap().clone();
                let cfg = app.cfg();
                let projects: Vec<(String, PathBuf)> = cfg
                    .projects
                    .iter()
                    .map(|x| (x.name.clone(), crate::config::expand_home(&x.path)))
                    .collect();
                let ws = app.workspace();
                crate::compose::expand(
                    &prompt,
                    &crate::compose::ComposeCtx {
                        workspace: &ws,
                        skills: &skills_snapshot,
                        projects: &projects,
                        active_project: cfg.active_project.as_deref(),
                    },
                )
            };
            let controller = format!("conn:{conn}");
            {
                let mut st = app.store.lock().unwrap();
                st.set_controller(&sid, &controller)?;
            }
            let attachments = parse_attachments(app, p)?;
            // Override por turno (opcionais, aditivos): `model` no formato
            // "provedor/modelo" (o modelo pode conter '/'; o provedor é o
            // primeiro segmento) e `reasoning_effort` low|medium|high.
            // Sem eles, o turno segue o roteamento padrão como sempre.
            let model_override = parse_model_override(p, &app.registry().names())?;
            let reasoning_effort = parse_reasoning_effort(p)?;
            let run_id = run::spawn_run(
                app.clone(),
                sid.clone(),
                prompt,
                profile,
                format!("client:{conn}"),
                attachments,
                model_override,
                reasoning_effort,
            )?;
            if method == methods::ASK {
                let text = wait_for_run(app, &sid, &run_id, 300)?;
                return Ok(json!({"run_id": run_id, "text": text}));
            }
            Ok(json!({"run_id": run_id}))
        }
        methods::SESSION_CANCEL => {
            let sid = require(p, "session_id")?;
            let run_id = match p_str(p, "run_id") {
                Some(r) => r,
                None => app
                    .store
                    .lock()
                    .unwrap()
                    .running_run(&sid)?
                    .ok_or_else(|| anyhow!("nenhuma run em andamento nesta sessão"))?,
            };
            let token = app.runs.lock().unwrap().get(&run_id).cloned();
            match token {
                Some(t) => {
                    t.store(true, std::sync::atomic::Ordering::SeqCst);
                    app.emit(&sid, "run.cancelling", json!({"run_id": run_id}));
                    Ok(json!({"cancelled": run_id}))
                }
                None => Err(anyhow!("run não está ativa: {run_id}")),
            }
        }
        methods::SESSION_TAKE_CONTROL => {
            let sid = require(p, "session_id")?;
            let controller = format!("conn:{conn}");
            app.store
                .lock()
                .unwrap()
                .set_controller(&sid, &controller)?;
            app.emit(&sid, "control.taken", json!({"controller": controller}));
            Ok(json!({"controller": controller}))
        }
        methods::SESSION_RENAME => {
            let sid = require(p, "session_id")?;
            let title = require(p, "title")?;
            app.store.lock().unwrap().rename_session(&sid, &title)?;
            Ok(json!({"ok": true}))
        }
        methods::APPROVAL_LIST => {
            let sid = p_str(p, "session_id");
            let list = app
                .store
                .lock()
                .unwrap()
                .pending_approvals(sid.as_deref())?;
            Ok(to_value(&list))
        }
        methods::APPROVAL_DECIDE => {
            let id = require(p, "approval_id")?;
            let decision = p_str(p, "decision").unwrap_or_else(|| "deny".into());
            let scope = p_str(p, "scope").unwrap_or_else(|| "once".into());
            let by = format!("conn:{conn}");
            run::decide(app, &id, &decision, &scope, &by)?;
            Ok(json!({"ok": true}))
        }
        methods::EVENTS_SUBSCRIBE => {
            let sid = p_str(p, "session_id");
            let after = p.get("after").and_then(|a| a.as_i64()).unwrap_or(0);
            let st = app.store.lock().unwrap();
            let backlog = st.events_since(sid.as_deref(), after, 2000)?;
            let last_seq = backlog.last().map(|e| e.seq).unwrap_or(after);
            Ok(json!({"backlog": to_value(&backlog), "last_seq": last_seq}))
        }
        methods::JOB_LIST => Ok(to_value(&app.store.lock().unwrap().list_jobs()?)),
        methods::JOB_ADD => {
            let name = require(p, "name")?;
            let prompt = require(p, "prompt")?;
            let interval = p
                .get("interval_secs")
                .and_then(|i| i.as_i64())
                .unwrap_or(3600)
                .max(5);
            let sid = match p_str(p, "session_id") {
                Some(s) => s,
                None => {
                    app.store
                        .lock()
                        .unwrap()
                        .create_session(
                            &format!("job: {name}"),
                            &app.workspace().display().to_string(),
                            "job",
                        )?
                        .id
                }
            };
            let job = app
                .store
                .lock()
                .unwrap()
                .add_job(&name, &sid, interval, &prompt, "job")?;
            Ok(to_value(&job))
        }
        methods::JOB_CANCEL => {
            let id = require(p, "job_id")?;
            let ok = app.store.lock().unwrap().cancel_job(&id)?;
            Ok(json!({"ok": ok}))
        }
        methods::MEMORY_INDEX => {
            let (chunks, files) = app.reindex_memory()?;
            Ok(json!({"chunks": chunks, "files": files}))
        }
        methods::MEMORY_SEARCH => {
            let query = require(p, "query")?;
            let limit = p.get("limit").and_then(|l| l.as_u64()).unwrap_or(5) as usize;
            let hits = app.search_memory(&query, limit)?;
            Ok(Value::Array(hits))
        }
        m if m.starts_with("media.") => {
            let (text, detail) = match m {
                methods::MEDIA_MODELS => crate::media::models(app, p)?,
                methods::MEDIA_IMAGE => crate::media::image_generate(app, p)?,
                methods::MEDIA_TTS => crate::media::tts(app, p)?,
                methods::MEDIA_TRANSCRIBE => crate::media::transcribe(app, p)?,
                methods::MEDIA_EMBED => crate::media::embed(app, p)?,
                methods::MEDIA_DESCRIBE => crate::media::describe_image(app, p)?,
                methods::MEDIA_LISTEN => crate::media::listen_audio(app, p)?,
                methods::MEDIA_DECIDE => crate::media::decide(app, p)?,
                methods::MEDIA_RERANK => crate::media::rerank(app, p)?,
                other => return Err(anyhow!("método de mídia desconhecido: {other}")),
            };
            {
                let mut st = app.store.lock().unwrap();
                let _ = st.audit(
                    &format!("client:{conn}"),
                    "",
                    "media.direct",
                    &json!({"method": m, "provider": detail.get("provider"), "model": detail.get("model"), "profile": detail.get("profile"), "warning": detail.get("warning")}),
                );
            }
            let mut out = detail;
            out["text"] = json!(text);
            Ok(out)
        }
        methods::PROVIDER_LIST => {
            let mut list = app.registry().info();
            for item in list.iter_mut() {
                let name = item["name"].as_str().unwrap_or("").to_string();
                if let Some(cfg) = app.cfg().providers.iter().find(|p| p.name == name) {
                    item["configured_kind"] = json!(cfg.kind);
                    item["base_url"] = json!(cfg.base_url);
                    item["model"] = json!(cfg.model);
                    item["auth"] = json!(cfg.auth);
                    item["declared_models"] = json!(cfg.models.len());
                    if let Some(model) = cfg.model.as_deref() {
                        if let Some(v) = kai_providers::intelligence_index_for(model) {
                            item["intelligence_index"] = json!(v);
                        }
                        if let Some(declared) = cfg.models.iter().find(|m| m.id == model) {
                            if declared.price_prompt > 0.0 {
                                item["price_in_per_1m"] =
                                    json!(declared.price_prompt * 1_000_000.0);
                            }
                            if declared.price_completion > 0.0 {
                                item["price_out_per_1m"] =
                                    json!(declared.price_completion * 1_000_000.0);
                            }
                        }
                    }
                    let style = kai_providers::auth_style(
                        cfg.auth.as_deref(),
                        kai_providers::presets::preset(&cfg.kind)
                            .map(|p| p.auth)
                            .unwrap_or(kai_providers::presets::AuthHint::Bearer),
                    );
                    item["auth_style"] = json!(match style {
                        kai_providers::AuthStyle::Bearer => "bearer".to_string(),
                        kai_providers::AuthStyle::Header(h) => format!("header:{h}"),
                        kai_providers::AuthStyle::None => "none".to_string(),
                    });
                }
            }
            Ok(Value::Array(list))
        }
        methods::TOOL_LIST => Ok(to_value(&app.tools())),
        methods::MCP_TOOLS_PENDING => Ok(app.mcp.lock().unwrap().pending_json()),
        methods::MCP_APPROVE_TOOL => {
            let server = require(p, "server")?;
            let tool = p_str(p, "tool").unwrap_or_else(|| "*".into());
            // Clona as pendentes-alvo sem segurar o lock do manager no store.
            let targets: Vec<kai_mcp::PendingTool> = app
                .mcp
                .lock()
                .unwrap()
                .pending()
                .into_iter()
                .filter(|x| x.server == server && (tool == "*" || x.tool == tool))
                .collect();
            if targets.is_empty() {
                return Err(anyhow!(
                    "nenhuma ferramenta MCP pendente para {server}:{tool}"
                ));
            }
            let mut approved_names = Vec::new();
            for t in &targets {
                {
                    let mut st = app.store.lock().unwrap();
                    st.mcp_approve_tool_schema(&t.server, &t.tool, &t.schema_hash, &t.schema)?;
                    let _ = st.audit(
                        &format!("client:{conn}"),
                        "",
                        "mcp.approve_tool_schema",
                        &json!({"server": t.server, "tool": t.tool, "schema_hash": t.schema_hash, "reason": t.reason}),
                    );
                }
                app.mcp.lock().unwrap().approve(&t.server, &t.tool)?;
                approved_names.push(t.name.clone());
            }
            Ok(json!({"ok": true, "approved": approved_names}))
        }
        methods::RUN_GET => {
            let id = require(p, "run_id")?;
            let r = app
                .store
                .lock()
                .unwrap()
                .get_run(&id)?
                .ok_or_else(|| anyhow!("run não encontrada"))?;
            Ok(to_value(&r))
        }
        methods::ROUTING_EXPLAIN => {
            let prompt = p_str(p, "prompt").unwrap_or_default();
            let meta = kai_providers::RunMeta {
                task_type: p_str(p, "task_type"),
                local_only: p
                    .get("local_only")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                needs_tools: p
                    .get("needs_tools")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
                needs_vision: p
                    .get("needs_vision")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                needs_audio_input: p
                    .get("needs_audio_input")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                needs_image_output: p
                    .get("needs_image_output")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            };
            let outcome = app.registry().route_turn(&meta, &prompt);
            Ok(json!({
                "route": outcome.route,
                "source": outcome.source,
                "confidence": outcome.confidence,
                "chain": to_value(&outcome.chain),
                "detail": outcome.detail,
            }))
        }
        methods::TOKENS_STATS => Ok(app.token_opt_status()),
        methods::TOKENS_RETRIEVE => {
            let id = require(p, "id")?;
            let st = app.store.lock().unwrap();
            let (tool, original, ts) = st
                .retrieve_original(&id)?
                .ok_or_else(|| anyhow!("id não encontrado: {id}"))?;
            Ok(json!({"id": id, "tool": tool, "ts": ts, "original": original}))
        }
        methods::TOKENS_HEADROOM_INSTALL => {
            let data_dir = kai_client::paths::data_dir();
            let log = kai_tokens::ExternalHeadroom::install(&data_dir).map_err(|e| anyhow!(e))?;
            *app.headroom_ext_python.lock().unwrap() = None;
            Ok(
                json!({"ok": true, "python": kai_tokens::ExternalHeadroom::venv_python(&data_dir).display().to_string(), "log": log}),
            )
        }
        methods::TOKENS_PONYTAIL_INSTALL => {
            let dir = app.cfg().skills_dir();
            std::fs::create_dir_all(&dir)?;
            let dest = dir.join("ponytail.md");
            std::fs::write(&dest, kai_tokens::ponytail::SKILL_MD)?;
            let _ = app.reindex_memory();
            Ok(
                json!({"ok": true, "path": dest.display().to_string(), "skills": app.skills.lock().unwrap().len()}),
            )
        }
        methods::DOCTOR => Ok(app.doctor()),
        // ---- configuração, segredos, reload e auditoria ----
        methods::CONFIG_GET => Ok(settings::config_get(app)),
        methods::PROVIDER_PRESETS => Ok(settings::presets()),
        methods::CONFIG_PROVIDER_UPSERT => settings::provider_upsert(app, p, &actor(conn)),
        methods::CONFIG_PROVIDER_REMOVE => settings::provider_remove(app, p, &actor(conn)),
        methods::CONFIG_POLICY_SET => settings::policy_set(app, p, &actor(conn)),
        methods::CONFIG_POLICY_PREVIEW => settings::policy_preview(app, p),
        methods::CONFIG_SECTION_SET => settings::section_set(app, p, &actor(conn)),
        methods::PROVIDER_TEST => settings::provider_test(app, p),
        methods::SECRET_SET => settings::secret_set(app, p, &actor(conn)),
        methods::SECRET_DELETE => settings::secret_delete(app, p, &actor(conn)),
        methods::SECRET_STATUS => settings::secret_status(p),
        methods::DAEMON_RELOAD => settings::reload(app, &actor(conn)),
        methods::AUDIT_LIST => settings::audit_list(app, p),
        methods::PROJECT_LIST => Ok(settings::projects_list(app)),
        methods::PROJECT_ADD => settings::project_add(app, p, &actor(conn)),
        methods::PROJECT_USE => settings::project_use(app, p, &actor(conn)),
        methods::PROJECT_SHOW => settings::project_show(app, p),
        methods::PROJECT_REMOVE => settings::project_remove(app, p, &actor(conn)),
        methods::SKILLS_LIST => {
            let skills = app.skills.lock().unwrap().clone();
            Ok(Value::Array(
                skills
                    .iter()
                    .map(|s| {
                        json!({
                            "name": s.name,
                            "task_type": s.task_type,
                            "description": s.description.replace(['\n', '\r'], " ").chars().take(160).collect::<String>(),
                        })
                    })
                    .collect(),
            ))
        }
        methods::SHUTDOWN => {
            eprintln!("[kai] shutdown solicitado");
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(250));
                std::process::exit(0);
            });
            Ok(json!({"ok": true}))
        }
        other => Err(anyhow!("método desconhecido: {other}")),
    }
}

/// Override de modelo por turno: `model` = `"provedor/modelo"` (o modelo
/// pode conter `/`, ex.: `openrouter/openai/gpt-4o-mini`; o provedor é o
/// primeiro segmento). Valida formato e existência do provedor; a lista de
/// disponíveis só tem nomes (nada de segredo). Ausente/vazio = sem override.
fn parse_model_override(p: &Value, available: &[String]) -> Result<Option<(String, String)>> {
    let Some(raw) = p_str(p, "model") else {
        return Ok(None);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let Some((provider, model)) = raw.split_once('/') else {
        return Err(anyhow!(
            "parâmetro 'model' inválido: use provedor/modelo (ex.: openai/gpt-4o-mini)"
        ));
    };
    let (provider, model) = (provider.trim(), model.trim());
    if provider.is_empty() || model.is_empty() {
        return Err(anyhow!(
            "parâmetro 'model' inválido: use provedor/modelo (ex.: openai/gpt-4o-mini)"
        ));
    }
    if !available.iter().any(|n| n == provider) {
        return Err(anyhow!(
            "provedor '{provider}' não configurado (disponíveis: {})",
            available.join(", ")
        ));
    }
    Ok(Some((provider.to_string(), model.to_string())))
}

/// Esforço de raciocínio por turno: `low|medium|high` (aceita os rótulos em
/// português da interface). Vira `reasoning_effort` do `ChatRequest`.
fn parse_reasoning_effort(p: &Value) -> Result<Option<String>> {
    let Some(raw) = p_str(p, "reasoning_effort") else {
        return Ok(None);
    };
    let effort = match raw.trim().to_lowercase().as_str() {
        "" => return Ok(None),
        "low" | "baixo" => "low",
        "medium" | "medio" | "médio" => "medium",
        "high" | "alto" => "high",
        _ => {
            return Err(anyhow!(
                "parâmetro 'reasoning_effort' inválido: use low, medium ou high"
            ))
        }
    };
    Ok(Some(effort.to_string()))
}

fn parse_attachments(app: &Arc<App>, p: &Value) -> Result<Vec<Block>> {
    let mut out = Vec::new();
    let Some(arr) = p.get("attachments").and_then(|a| a.as_array()) else {
        return Ok(out);
    };
    if arr.len() > 4 {
        return Err(anyhow!("máximo de 4 anexos por turno"));
    }
    for item in arr {
        let kind = item.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        let path = item.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
        match kind {
            "image" => {
                if !url.is_empty() {
                    if !url.starts_with("http://") && !url.starts_with("https://") {
                        return Err(anyhow!("anexo de imagem: URL deve ser http(s)"));
                    }
                    out.push(Block::image_url(url.to_string()));
                } else if !path.is_empty() {
                    let confined = kai_tools::confine(path, &app.workspace())?;
                    let bytes = std::fs::read(&confined)?;
                    if bytes.len() > 20 * 1024 * 1024 {
                        return Err(anyhow!("anexo de imagem excede 20 MiB"));
                    }
                    out.push(Block::image_b64(
                        crate::media::media_type_for(path),
                        kai_providers::b64::encode(&bytes),
                    ));
                } else {
                    return Err(anyhow!("anexo de imagem sem path nem url"));
                }
            }
            "audio" => {
                if path.is_empty() {
                    return Err(anyhow!("anexo de áudio requer path no workspace"));
                }
                let confined = kai_tools::confine(path, &app.workspace())?;
                let bytes = std::fs::read(&confined)?;
                if bytes.len() > 25 * 1024 * 1024 {
                    return Err(anyhow!("anexo de áudio excede 25 MiB"));
                }
                let format = path.rsplit('.').next().unwrap_or("mp3").to_lowercase();
                out.push(Block::audio(kai_providers::b64::encode(&bytes), format));
            }
            other => return Err(anyhow!("tipo de anexo desconhecido: {other}")),
        }
    }
    Ok(out)
}

fn wait_for_run(app: &Arc<App>, session: &str, run_id: &str, timeout_secs: u64) -> Result<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        if std::time::Instant::now() > deadline {
            return Err(anyhow!("timeout aguardando a run {run_id}"));
        }
        let (status, pending) = {
            let st = app.store.lock().unwrap();
            (
                st.get_run(run_id)?.map(|r| r.status),
                st.pending_approvals(Some(session))?,
            )
        };
        if status.as_deref() == Some("running") && !pending.is_empty() {
            return Err(anyhow!(
                "esta ação exige aprovação humana; use `kai chat`, ou `kai send` + `kai approvals approve`"
            ));
        }
        match status.as_deref() {
            Some("running") => std::thread::sleep(std::time::Duration::from_millis(150)),
            Some("completed") => {
                let st = app.store.lock().unwrap();
                let turns = st.turns(session)?;
                let text = turns
                    .iter()
                    .rev()
                    .find(|t| t.role == "assistant")
                    .map(|t| t.content.clone())
                    .unwrap_or_default();
                return Ok(text);
            }
            Some(other) => return Err(anyhow!("run terminou com status {other}")),
            None => return Err(anyhow!("run desapareceu")),
        }
    }
}

// Keep the DTOs referenced so a serialization change breaks the build here too.
#[allow(dead_code)]
fn _wire_types(_: SessionInfo, _: TurnInfo, _: ApprovalInfo, _: RunInfo, _: EventEnvelope) {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn available() -> Vec<String> {
        vec!["openai".into(), "openrouter".into(), "mock".into()]
    }

    #[test]
    fn model_override_absent_or_empty_is_none() {
        assert_eq!(
            parse_model_override(&json!({}), &available()).unwrap(),
            None
        );
        assert_eq!(
            parse_model_override(&json!({"model": "  "}), &available()).unwrap(),
            None
        );
    }

    #[test]
    fn model_override_splits_provider_from_model_with_slashes() {
        let got = parse_model_override(
            &json!({"model": "openrouter/openai/gpt-4o-mini"}),
            &available(),
        )
        .unwrap();
        assert_eq!(
            got,
            Some(("openrouter".into(), "openai/gpt-4o-mini".into()))
        );
    }

    #[test]
    fn model_override_rejects_bad_format_and_unknown_provider() {
        let e = parse_model_override(&json!({"model": "gpt-4o-mini"}), &available())
            .unwrap_err()
            .to_string();
        assert!(e.contains("provedor/modelo"), "{e}");
        let e = parse_model_override(&json!({"model": "anthropic/claude"}), &available())
            .unwrap_err()
            .to_string();
        assert!(e.contains("anthropic"), "{e}");
        assert!(e.contains("openai"), "{e}"); // lista os disponíveis (só nomes)
    }

    #[test]
    fn reasoning_effort_accepts_en_and_pt_and_rejects_rest() {
        assert_eq!(parse_reasoning_effort(&json!({})).unwrap(), None);
        for (raw, want) in [
            ("low", "low"),
            ("baixo", "low"),
            ("medium", "medium"),
            ("médio", "medium"),
            ("ALTO", "high"),
        ] {
            assert_eq!(
                parse_reasoning_effort(&json!({"reasoning_effort": raw})).unwrap(),
                Some(want.to_string()),
                "{raw}"
            );
        }
        let e = parse_reasoning_effort(&json!({"reasoning_effort": "turbo"}))
            .unwrap_err()
            .to_string();
        assert!(e.contains("reasoning_effort"), "{e}");
    }
}

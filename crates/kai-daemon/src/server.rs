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
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
    // Timeout de escrita antes do clone (as metades dividem o socket): um
    // cliente que para de ler não pode travar o writer para sempre. Sem
    // read_timeout — conexão idle é legítima.
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let read_stream = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let writer = Arc::new(Mutex::new(stream));
    // Canal limitado: `broadcast` usa try_send e desconecta quem não lê,
    // em vez de enfileirar sem teto a cada evento.
    let (tx, rx) = sync_channel::<Frame>(256);
    app.register_connection(conn_id, tx);
    let writer_for_thread = writer.clone();
    // Detached de propósito (sem join no fim): se travar num cliente que parou
    // de ler, termina sozinho com o write_timeout acima ou ao fechar o par.
    std::thread::spawn(move || {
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
    // unregister dropa o Sender desta conexão da lista do broadcaster; sem
    // join, o writer não segura esta thread se estiver bloqueado em
    // write_frame — o rx fecha quando a fila esvaziar e ele termina sozinho.
    app.unregister_connection(conn_id);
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

/// Diretório canônico de `path`, ou `None` se não existir/não for pasta.
fn canonical_dir(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok().filter(|c| c.is_dir())
}

/// Resolve o `cwd` de uma sessão nova a partir de `project` (nome cadastrado)
/// ou de `cwd` (caminho), sempre validado: o destino precisa ser igual ao
/// workspace efetivo ou a um projeto cadastrado — qualquer outro caminho é
/// recusado, nunca confiado cru do cliente. Sem os dois, vale o workspace
/// efetivo. Devolve `(cwd canônico, nome do projeto, se houver)`; o nome não
/// é persistido (`SessionInfo` não tem campo para ele) — o agrupamento por
/// projeto se faz pelo próprio `cwd`.
fn resolve_session_cwd(app: &App, p: &Value) -> Result<(String, Option<String>)> {
    let live = app.live();
    let cfg = &live.cfg;
    let project_of = |canon: &Path| -> Option<String> {
        cfg.projects.iter().find_map(|x| {
            (canonical_dir(&crate::config::expand_home(&x.path)).as_deref() == Some(canon))
                .then(|| x.name.clone())
        })
    };
    let optional = |key: &str| {
        p_str(p, key)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    if let Some(name) = optional("project") {
        let project = cfg
            .projects
            .iter()
            .find(|x| x.name == name)
            .ok_or_else(|| {
                let available = if cfg.projects.is_empty() {
                    "(nenhum projeto cadastrado)".to_string()
                } else {
                    cfg.projects
                        .iter()
                        .map(|x| x.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                anyhow!("projeto desconhecido: '{name}' (disponíveis: {available})")
            })?;
        let raw = crate::config::expand_home(&project.path);
        let canon = raw.canonicalize().map_err(|e| {
            anyhow!(
                "pasta do projeto '{name}' não encontrada: {} ({e})",
                raw.display()
            )
        })?;
        if !canon.is_dir() {
            bail!(
                "pasta do projeto '{name}' precisa ser uma pasta: {}",
                canon.display()
            );
        }
        return Ok((canon.display().to_string(), Some(name)));
    }
    if let Some(raw_cwd) = optional("cwd") {
        let raw = crate::config::expand_home(&raw_cwd);
        let canon = raw
            .canonicalize()
            .map_err(|e| anyhow!("cwd não encontrado: {} ({e})", raw.display()))?;
        if !canon.is_dir() {
            bail!("cwd precisa ser uma pasta: {}", canon.display());
        }
        let allowed = canonical_dir(&live.workspace).as_deref() == Some(canon.as_path())
            || project_of(&canon).is_some();
        if !allowed {
            bail!(
                "cwd fora do workspace/projetos cadastrados: {}",
                canon.display()
            );
        }
        let name = project_of(&canon);
        return Ok((canon.display().to_string(), name));
    }
    let ws = live.workspace.clone();
    let name = canonical_dir(&ws).and_then(|c| project_of(&c));
    Ok((ws.display().to_string(), name))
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
                "mcp_servers": app.mcp.server_names(),
                // Advertise only what this daemon enforces end to end: older
                // clients must fail closed instead of trusting a flag.
                "capabilities": {"local_only": true, "run_replay": true},
            }))
        }
        methods::SESSION_CREATE => {
            let title = p_str(p, "title").unwrap_or_else(|| "nova sessão".into());
            // `cwd`/`project` do cliente são validados contra o workspace
            // efetivo e os projetos cadastrados — nunca confiados crus.
            let (cwd, _project_name) = resolve_session_cwd(app, p)?;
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
            let run = st.latest_run(&sid)?.unwrap_or(Value::Null);
            let event_cursor = st.event_cursor(&sid)?;
            let after = p
                .get("after_event")
                .and_then(|a| a.as_i64())
                .unwrap_or(0)
                .max(0);
            let events = st.events_since(Some(&sid), after, 2000)?;
            Ok(json!({
                "session": to_value(&session),
                "turns": to_value(&turns),
                "pending_approvals": to_value(&approvals),
                "recent_actions": to_value(&actions),
                // Snapshot for a client that reconnects: the current run and the
                // per-session replay of its events, so a lost notification is
                // recovered once and then deduplicated by `seq`.
                "run": run,
                "event_cursor": event_cursor,
                "events": to_value(&events),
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
            let local_only = p
                .get("local_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let request_id = match p.get("request_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) => {
                    if id.is_empty() || id.len() > 128 {
                        bail!("request_id deve ter de 1 a 128 bytes");
                    }
                    Some(id.clone())
                }
                Some(_) => bail!("request_id deve ser string"),
            };
            // Uma única consulta: existência e `cwd` da sessão saem daqui —
            // anexos por path e a composição `@` se confinam ao workspace
            // efetivo da sessão, não ao global do daemon.
            let session = {
                let st = app.store.lock().unwrap();
                st.get_session(&sid)?
                    .ok_or_else(|| anyhow!("sessão não encontrada: {sid}"))?
            };
            let session_ws = {
                let live = app.live();
                run::session_workspace(app, &session, &live)
            };
            let attachments = parse_attachments(p, &session_ws)?;
            // The local-only promise is checked before anything is persisted:
            // with no local route the turn is refused, never downgraded.
            if local_only {
                let meta = kai_providers::RunMeta {
                    local_only: true,
                    needs_tools: true,
                    needs_vision: attachments.iter().any(|b| b.is_image()),
                    needs_audio_input: attachments.iter().any(|b| b.is_audio()),
                    ..Default::default()
                };
                let outcome = app.registry().preflight(&meta).0;
                if outcome.chain.is_empty() {
                    bail!(
                        "modo somente local indisponível: {}",
                        routed_reason(&outcome)
                    );
                }
            }
            // Composição `/` e `@` no caminho central (ADR-0017): expande
            // uma vez aqui para CLI, TUI, GUI e MCP herdarem igual.
            let prompt = {
                let skills_snapshot = app.skills.lock().unwrap().clone();
                let live = app.live();
                let cfg = live.cfg.clone();
                let projects: Vec<(String, PathBuf)> = cfg
                    .projects
                    .iter()
                    .map(|x| (x.name.clone(), crate::config::expand_home(&x.path)))
                    .collect();
                crate::compose::expand(
                    &prompt,
                    &crate::compose::ComposeCtx {
                        workspace: &session_ws,
                        skills: &skills_snapshot,
                        projects: &projects,
                        active_project: cfg.active_project.as_deref(),
                    },
                )
            };
            let controller = format!("conn:{conn}");
            let accepted = run::spawn_run(
                app.clone(),
                run::RunRequest {
                    session_id: sid.clone(),
                    prompt,
                    profile,
                    provenance: format!("client:{conn}"),
                    attachments,
                    local_only,
                    request_id: request_id.clone(),
                    job_id: None,
                    controller: Some(controller),
                },
            )?;
            let run_id = accepted.run_id;
            if method == methods::ASK {
                let text = wait_for_run(app, &sid, &run_id, 300)?;
                return Ok(json!({"run_id": run_id, "request_id": request_id, "text": text}));
            }
            Ok(json!({
                "run_id": run_id,
                "request_id": request_id,
                "local_only": local_only,
            }))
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
            // The store lock orders this against a concurrent finish: a run that
            // already ended is reported, never silently marked as cancelling.
            let event = {
                let mut st = app.store.lock().unwrap();
                match st.mark_cancelling(&sid, &run_id) {
                    Ok(event) => event,
                    Err(_) => {
                        let run = st.get_run(&run_id)?;
                        if run.as_ref().is_some_and(|r| r.session_id != sid) {
                            bail!("run não pertence à sessão {sid}: {run_id}");
                        }
                        let status = run.map(|r| r.status).unwrap_or_default();
                        match status.as_str() {
                            // The request already arrived: answer the same way.
                            "cancelling" => {
                                return Ok(json!({"cancelled": run_id, "status": "cancelling"}))
                            }
                            "completed" | "failed" | "cancelled" | "interrupted" => {
                                bail!("run já terminou com status {status}");
                            }
                            _ => bail!("run não está ativa: {run_id}"),
                        }
                    }
                }
            };
            if let Some(token) = app.runs.lock().unwrap().get(&run_id).cloned() {
                token.store(true, Ordering::SeqCst);
            }
            app.publish(&event);
            // `cancelled` keeps the legacy shape; `status` names the outcome the
            // client should now expect (a terminal `run.cancelled` event).
            Ok(json!({"cancelled": run_id, "status": "cancelling"}))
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
                    &json!({"method": m, "provider": detail.get("provider"), "model": detail.get("model")}),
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
            let preflight = p
                .get("preflight")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            // One snapshot for the expectation check and the call it guards.
            let registry = app.registry();
            let (outcome, classifier) = if preflight {
                registry.preflight(&meta)
            } else {
                let prompt = p_str(p, "prompt").unwrap_or_default();
                if let Some(expected) = p.get("expected_classifier") {
                    let now = registry.preflight(&meta).1;
                    if !same_classifier(expected, now.as_ref()) {
                        bail!(
                            "roteamento mudou desde a simulação; simule novamente antes de enviar"
                        );
                    }
                }
                (registry.route_turn(&meta, &prompt), None)
            };
            let classifier = classifier.map(|t| json!({"provider": t.provider, "model": t.model}));
            Ok(json!({
                "preflight": preflight,
                "route": outcome.route,
                "source": outcome.source,
                "confidence": outcome.confidence,
                "effort": outcome.effort,
                "chain": to_value(&outcome.chain),
                "classifier": classifier,
                "reason": routed_reason(&outcome),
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
        methods::PROVIDER_MODELS => settings::provider_models(app, p),
        methods::FILES_SEARCH => crate::files::search(app, p),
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
        methods::SETUP_CHAT => crate::setup::chat(app, p),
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

fn parse_attachments(p: &Value, workspace: &Path) -> Result<Vec<Block>> {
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
                    let confined = kai_tools::confine(path, workspace)?;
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
                let confined = kai_tools::confine(path, workspace)?;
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

fn routed_reason(outcome: &kai_providers::RouteOutcome) -> String {
    outcome
        .detail
        .get("reason")
        .and_then(|r| r.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if outcome.chain.is_empty() {
                "nenhuma rota compatível".into()
            } else {
                outcome.source.clone()
            }
        })
}

fn same_classifier(expected: &Value, now: Option<&kai_providers::RouteTarget>) -> bool {
    match (expected, now) {
        (Value::Null, None) => true,
        (Value::Object(obj), Some(target)) => {
            obj.get("provider").and_then(|v| v.as_str()) == Some(target.provider.as_str())
                && obj.get("model").and_then(|v| v.as_str()) == Some(target.model.as_str())
        }
        _ => false,
    }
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
            Some("running") | Some("cancelling") => {
                std::thread::sleep(std::time::Duration::from_millis(150))
            }
            Some("completed") => {
                return app.store.lock().unwrap().run_text(run_id);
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
    use crate::config::{Config, ProjectCfg};
    use std::path::Path;

    fn app() -> Arc<App> {
        app_with(true)
    }

    fn app_with(local_route: bool) -> Arc<App> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let base = std::env::temp_dir().join(format!(
            "kai-daemon-tests-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let mut cfg = Config::default();
        cfg.daemon.notify = false;
        cfg.workspace = Some(base.join("ws").display().to_string());
        cfg.routing.decision = Some(kai_providers::DecisionRouter {
            enabled: true,
            provider: "mock".into(),
            model: "dec-mock".into(),
            cache_secs: 0,
            routes: vec![
                kai_providers::DecisionRoute {
                    name: "coding".into(),
                    description: "código e testes".into(),
                    chain: vec![kai_providers::RouteTarget {
                        provider: "mock".into(),
                        model: "mock".into(),
                    }],
                    ..Default::default()
                },
                kai_providers::DecisionRoute {
                    name: "chat".into(),
                    description: "conversa".into(),
                    chain: vec![kai_providers::RouteTarget {
                        provider: "mock".into(),
                        model: "mock".into(),
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        if local_route {
            cfg.routing.local_only = vec![kai_providers::RouteTarget {
                provider: "mock".into(),
                model: "mock".into(),
            }];
        }
        App::new(cfg, base.join("kai.sock"), base.join("kai.db")).unwrap()
    }

    fn call(app: &Arc<App>, method: &str, params: Value) -> Result<Value> {
        handle(app, method, &params, 1)
    }

    fn session(app: &Arc<App>) -> String {
        call(app, methods::SESSION_CREATE, json!({"title": "t"})).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// Cadastra `dir` como projeto no `live` da fixture; devolve o canônico.
    fn com_projeto(app: &Arc<App>, nome: &str, dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let mut cfg = (*app.cfg()).clone();
        cfg.projects.push(ProjectCfg {
            name: nome.to_string(),
            path: dir.display().to_string(),
        });
        let mut warnings = Vec::new();
        app.apply_live(crate::app::Live::build(cfg, &mut warnings), warnings);
        dir.canonicalize().unwrap()
    }

    fn wait_finished(app: &Arc<App>, run: &str) -> Value {
        for _ in 0..200 {
            let info = call(app, methods::RUN_GET, json!({"run_id": run})).unwrap();
            let status = info["status"].as_str().unwrap_or("").to_string();
            if status != "running" && status != "cancelling" {
                return info;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("run {run} did not finish");
    }

    fn app_sem_provedor() -> Arc<App> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEQ: AtomicU32 = AtomicU32::new(10_000);
        let base = std::env::temp_dir().join(format!(
            "kai-daemon-setup-sem-prov-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let mut cfg = Config::default();
        cfg.daemon.notify = false;
        cfg.workspace = Some(base.join("ws").display().to_string());
        cfg.providers = vec![];
        cfg.routing = Default::default();
        App::new(cfg, base.join("kai.sock"), base.join("kai.db")).unwrap()
    }

    #[test]
    fn setup_chat_devolve_proposta_de_limites_e_de_provedor() {
        let app = app();
        let out = call(
            &app,
            methods::SETUP_CHAT,
            json!({"messages": [{"role": "user", "content": "quero configurar limites"}], "locale": "pt-BR"}),
        )
        .unwrap();
        assert!(
            out["reply"].as_str().is_some_and(|s| !s.is_empty()),
            "{out}"
        );
        assert_eq!(out["model"], json!("mock/mock"));
        let proposals = out["proposals"].as_array().unwrap();
        assert_eq!(proposals.len(), 1, "{out}");
        assert_eq!(proposals[0]["kind"], json!("section"));
        assert_eq!(proposals[0]["section"], json!("limits"));
        assert_eq!(proposals[0]["value"]["max_steps"], 64);
        assert_eq!(proposals[0]["value"]["budget_tokens"], 4000000);

        let out = call(
            &app,
            methods::SETUP_CHAT,
            json!({"messages": [{"role": "user", "content": "configure um provedor"}]}),
        )
        .unwrap();
        let proposals = out["proposals"].as_array().unwrap();
        assert_eq!(proposals.len(), 1, "{out}");
        assert_eq!(proposals[0]["kind"], json!("provider"));
        assert_eq!(proposals[0]["provider"]["name"], json!("mock"));
        assert_eq!(proposals[0]["provider"]["kind"], json!("mock"));
        assert_eq!(proposals[0]["provider"]["model"], json!("mock"));
        assert!(out["warnings"].as_array().unwrap().is_empty(), "{out}");
    }

    #[test]
    fn setup_chat_sem_provedor_falha_com_mensagem_clara() {
        let app = app_sem_provedor();
        let err = call(
            &app,
            methods::SETUP_CHAT,
            json!({"messages": [{"role": "user", "content": "quero configurar limites"}]}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("nenhum provedor configurado; abra Provedores ou o onboarding"),
            "{err}"
        );
    }

    #[test]
    fn status_advertises_the_enforced_capabilities() {
        let app = app();
        let status = call(&app, methods::STATUS, json!({})).unwrap();
        assert_eq!(status["capabilities"]["local_only"], json!(true));
        assert_eq!(status["capabilities"]["run_replay"], json!(true));
        assert!(status["providers"].is_array(), "existing fields stay");
    }

    #[test]
    fn provider_models_devolve_catalogo_do_mock_e_erra_sem_provedor() {
        let app = app();
        let out = call(&app, methods::PROVIDER_MODELS, json!({"name": "mock"})).unwrap();
        assert_eq!(out["provider"], json!("mock"));
        assert_eq!(out["kind"], json!("mock"));
        let source = out["source"].as_str().unwrap();
        assert!(["api", "config", "none"].contains(&source), "{out}");
        let ids: Vec<&str> = out["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap_or(""))
            .collect();
        if source == "api" {
            assert_eq!(out["warning"], Value::Null, "{out}");
            assert!(ids.contains(&"mock"), "{out}");
        } else {
            // O mock desta fixture lista via API; config/none só valem com o
            // shape completo (warning em texto), nunca com erro.
            assert!(out["warning"].is_string(), "{out}");
        }
        let err = call(
            &app,
            methods::PROVIDER_MODELS,
            json!({"name": "nao-existe"}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("não configurado"), "{err}");
        let err = call(&app, methods::PROVIDER_MODELS, json!({}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("'name'"), "{err}");
    }

    #[test]
    fn files_search_lista_o_workspace_sem_escapar_por_symlink() {
        let app = app();
        let ws = app.workspace();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(ws.join("src/app.css"), "css").unwrap();
        std::fs::write(ws.join("README.md"), "oi").unwrap();
        // Alvo fora do workspace, ligado por um symlink dentro dele.
        let outside = ws
            .parent()
            .unwrap()
            .join(format!("fora-{}", std::process::id()));
        std::fs::write(&outside, "fora do workspace").unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("link-fora.txt")).unwrap();

        let out = call(&app, methods::FILES_SEARCH, json!({"query": "app"})).unwrap();
        let paths: Vec<&str> = out["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, vec!["src/app.css"], "{out}");
        assert_eq!(out["truncated"], json!(false));
        assert!(out["root"].as_str().unwrap().contains("ws"), "{out}");

        // A query é substring do caminho relativo, nunca um caminho: "../"
        // não encontra nada e nenhum symlink para fora é listado.
        let escape = call(&app, methods::FILES_SEARCH, json!({"query": "../"})).unwrap();
        assert_eq!(escape["files"].as_array().unwrap().len(), 0, "{escape}");
        let tudo = call(&app, methods::FILES_SEARCH, json!({})).unwrap();
        let texto = tudo.to_string();
        assert!(!texto.contains("link-fora"), "{tudo}");
        assert!(!texto.contains("fora-"), "{tudo}");
        let _ = std::fs::remove_file(&outside);
    }

    #[test]
    fn local_only_is_carried_and_refused_without_a_local_route() {
        let app = app();
        let sid = session(&app);
        let ack = call(
            &app,
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": "oi", "local_only": true}),
        )
        .unwrap();
        assert_eq!(ack["local_only"], json!(true));
        let run = ack["run_id"].as_str().unwrap();
        assert_eq!(wait_finished(&app, run)["status"], "completed");
        // A classifier is configured, yet a local-only turn is decided by rules
        // over the local chain, never by the classifier or its cache.
        let snapshot = call(&app, methods::SESSION_GET, json!({"session_id": sid})).unwrap();
        let routed = snapshot["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == "routing.decided")
            .expect("routing event");
        assert_eq!(routed["payload"]["source"], "rules");
        assert_eq!(routed["payload"]["chain"], json!("mock:mock"));

        // With no local chain the promise cannot be met: refuse, persist nothing.
        let offline = app_with(false);
        let osid = session(&offline);
        let err = call(
            &offline,
            methods::SESSION_SEND,
            json!({"session_id": osid, "prompt": "oi", "local_only": true}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("somente local"), "{err}");
        let after = call(&offline, methods::SESSION_GET, json!({"session_id": osid})).unwrap();
        assert!(after["turns"].as_array().unwrap().is_empty());
        assert_eq!(after["run"], Value::Null);
    }

    #[test]
    fn request_id_correlates_without_being_idempotent() {
        let app = app();
        let sid = session(&app);
        let ack = call(
            &app,
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": "oi", "request_id": "req-42"}),
        )
        .unwrap();
        assert_eq!(ack["request_id"], json!("req-42"));
        wait_finished(&app, ack["run_id"].as_str().unwrap());
        let snapshot = call(&app, methods::SESSION_GET, json!({"session_id": sid})).unwrap();
        assert_eq!(snapshot["run"]["request_id"], json!("req-42"));
        let err = call(
            &app,
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": "oi", "request_id": "req-42"}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("request_id"), "{err}");
    }

    #[test]
    fn session_get_replays_only_events_after_the_cursor() {
        let app = app();
        let sid = session(&app);
        let ack = call(
            &app,
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": "oi"}),
        )
        .unwrap();
        let run = ack["run_id"].as_str().unwrap();
        let info = wait_finished(&app, run);
        assert_eq!(info["status"], "completed");
        let snapshot = call(&app, methods::SESSION_GET, json!({"session_id": sid})).unwrap();
        let cursor = snapshot["event_cursor"].as_i64().unwrap();
        let events = snapshot["events"].as_array().unwrap();
        assert!(events.iter().any(|e| e["kind"] == "run.started"));
        assert!(events.iter().any(|e| e["kind"] == "run.finished"));
        let first = events.first().unwrap()["seq"].as_i64().unwrap();
        let replay = call(
            &app,
            methods::SESSION_GET,
            json!({"session_id": sid, "after_event": first}),
        )
        .unwrap();
        let replayed = replay["events"].as_array().unwrap();
        assert!(!replayed.iter().any(|e| e["seq"] == first), "no duplicates");
        assert_eq!(replay["event_cursor"].as_i64().unwrap(), cursor);
    }

    #[test]
    fn cancel_during_a_run_ends_in_the_terminal_cancelled_event() {
        let app = app();
        let sid = session(&app);
        let run = call(
            &app,
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": "SHELL: true"}),
        )
        .unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        // Keep the run alive behind an approval, then cancel it.
        for _ in 0..200 {
            let pending = call(&app, methods::APPROVAL_LIST, json!({"session_id": sid})).unwrap();
            if !pending.as_array().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let ack = call(
            &app,
            methods::SESSION_CANCEL,
            json!({"session_id": sid, "run_id": run}),
        )
        .unwrap();
        assert_eq!(ack["cancelled"], json!(run));
        assert_eq!(ack["status"], json!("cancelling"));
        // Asking again is the same request, not an error.
        let again = call(
            &app,
            methods::SESSION_CANCEL,
            json!({"session_id": sid, "run_id": run}),
        )
        .unwrap();
        assert_eq!(again["status"], json!("cancelling"));

        let info = wait_finished(&app, &run);
        assert_eq!(info["status"], "cancelled");
        assert_eq!(info["error"], json!(""), "cancelling is not a failure");
        let snapshot = call(&app, methods::SESSION_GET, json!({"session_id": sid})).unwrap();
        let kinds: Vec<&str> = snapshot["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["kind"].as_str())
            .collect();
        assert!(kinds.contains(&"run.cancelling"));
        assert!(kinds.contains(&"run.cancelled"));
        assert!(!kinds.contains(&"run.error"));
    }

    #[test]
    fn cancel_after_the_end_is_reported_not_marked() {
        let app = app();
        let sid = session(&app);
        let run = call(
            &app,
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": "oi"}),
        )
        .unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        wait_finished(&app, &run);
        let err = call(
            &app,
            methods::SESSION_CANCEL,
            json!({"session_id": sid, "run_id": run}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("já terminou"), "{err}");
        assert_eq!(
            call(&app, methods::RUN_GET, json!({"run_id": run})).unwrap()["status"],
            "completed"
        );
    }

    #[test]
    fn routing_explain_names_the_classifier_and_refuses_a_stale_expectation() {
        let app = app();
        let pre = call(&app, methods::ROUTING_EXPLAIN, json!({"preflight": true})).unwrap();
        assert_eq!(pre["preflight"], json!(true));
        assert_eq!(pre["classifier"]["provider"], "mock");
        assert_eq!(pre["classifier"]["model"], "dec-mock");
        let good = call(
            &app,
            methods::ROUTING_EXPLAIN,
            json!({"prompt": "oi", "expected_classifier": {"provider": "mock", "model": "dec-mock"}}),
        )
        .unwrap();
        assert_eq!(good["preflight"], json!(false));
        let stale = call(
            &app,
            methods::ROUTING_EXPLAIN,
            json!({"prompt": "oi", "expected_classifier": {"provider": "mock", "model": "outro"}}),
        )
        .unwrap_err()
        .to_string();
        assert!(stale.contains("mudou"), "{stale}");
        let none = call(
            &app,
            methods::ROUTING_EXPLAIN,
            json!({"prompt": "oi", "expected_classifier": null}),
        )
        .unwrap_err()
        .to_string();
        assert!(none.contains("mudou"), "{none}");
    }

    #[test]
    fn action_that_cannot_be_audited_never_runs() {
        let app = app();
        let sid = session(&app);
        app.store
            .lock()
            .unwrap()
            .simulate_action_persistence_fault();
        let run = call(
            &app,
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": "WRITE: auditado.txt::conteudo"}),
        )
        .unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        let info = wait_finished(&app, &run);
        assert_eq!(info["status"], "failed");
        assert!(
            info["error"]
                .as_str()
                .unwrap()
                .contains("auditoria indisponível"),
            "{}",
            info["error"]
        );
        let counts = call(&app, methods::STATUS, json!({})).unwrap()["counts"].clone();
        assert_eq!(
            counts["actions"],
            json!(0),
            "nothing was recorded as an action"
        );
        assert!(
            !app.workspace().join("auditado.txt").exists(),
            "nothing ran"
        );
        let snapshot = call(&app, methods::SESSION_GET, json!({"session_id": sid})).unwrap();
        assert!(snapshot["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "run.error"
                && e["payload"]["error"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("auditoria indisponível")));
    }

    #[test]
    fn routing_explain_preflight_never_needs_a_prompt() {
        let app = app();
        let out = call(
            &app,
            methods::ROUTING_EXPLAIN,
            json!({"preflight": true, "local_only": true}),
        )
        .unwrap();
        assert_eq!(out["preflight"], json!(true));
        assert_eq!(out["classifier"], Value::Null);
        assert_eq!(out["chain"][0]["provider"], "mock");
        assert!(out["reason"].as_str().unwrap().contains("somente local"));

        let out = call(
            &app,
            methods::ROUTING_EXPLAIN,
            json!({"preflight": true, "local_only": true, "expected_classifier": null}),
        )
        .unwrap();
        assert_eq!(out["preflight"], json!(true));
    }

    #[test]
    fn job_list_reports_attempt_state_without_breaking_fields() {
        let app = app();
        let sid = session(&app);
        call(
            &app,
            methods::JOB_ADD,
            json!({"name": "nightly", "prompt": "p", "session_id": sid, "interval_secs": 60}),
        )
        .unwrap();
        let jobs = call(&app, methods::JOB_LIST, json!({})).unwrap();
        let job = &jobs[0];
        for key in [
            "id",
            "name",
            "session_id",
            "interval_secs",
            "prompt",
            "profile",
            "next_run_at",
            "enabled",
            "last_run",
            "last_attempt_at",
            "last_attempt_status",
            "last_attempt_error",
        ] {
            assert!(job.get(key).is_some(), "missing {key}");
        }
    }

    #[test]
    fn session_create_com_projeto_valido_grava_o_cwd_do_projeto() {
        let app = app();
        let proj = app.workspace().parent().unwrap().join("proj-b");
        let canon = com_projeto(&app, "proj-b", &proj);
        let criada = call(
            &app,
            methods::SESSION_CREATE,
            json!({"title": "t", "project": "proj-b"}),
        )
        .unwrap();
        assert_eq!(criada["cwd"], json!(canon.display().to_string()));
        // Projeto desconhecido é erro nomeando o que está cadastrado.
        let err = call(&app, methods::SESSION_CREATE, json!({"project": "zzz"}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("projeto desconhecido"), "{err}");
        assert!(err.contains("proj-b"), "{err}");
    }

    #[test]
    fn session_create_rejeita_cwd_fora_e_aceita_o_workspace() {
        let app = app();
        let ws = app.workspace();
        let canon_ws = ws.canonicalize().unwrap();
        // O workspace efetivo é aceito e gravado já canonicalizado.
        let ok = call(
            &app,
            methods::SESSION_CREATE,
            json!({"cwd": ws.display().to_string()}),
        )
        .unwrap();
        assert_eq!(ok["cwd"], json!(canon_ws.display().to_string()));
        // Fora do workspace e dos projetos: erro, e nenhuma sessão é criada.
        let fora = ws.parent().unwrap().join("fora");
        std::fs::create_dir_all(&fora).unwrap();
        let antes = call(&app, methods::SESSION_LIST, json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .len();
        let err = call(
            &app,
            methods::SESSION_CREATE,
            json!({"cwd": fora.display().to_string()}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("cwd fora do workspace/projetos cadastrados"),
            "{err}"
        );
        let depois = call(&app, methods::SESSION_LIST, json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .len();
        assert_eq!(depois, antes, "cwd recusado não cria sessão");
        // Inexistente ou arquivo também são erro.
        let err = call(
            &app,
            methods::SESSION_CREATE,
            json!({"cwd": ws.join("nao-existe").display().to_string()}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("cwd não encontrado"), "{err}");
        let arquivo = ws.join("arq.txt");
        std::fs::write(&arquivo, "x").unwrap();
        let err = call(
            &app,
            methods::SESSION_CREATE,
            json!({"cwd": arquivo.display().to_string()}),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("precisa ser uma pasta"), "{err}");
    }

    #[test]
    fn session_send_expande_arroba_no_diretorio_da_sessao() {
        let app = app();
        let ws = app.workspace();
        let proj = ws.parent().unwrap().join("proj-b");
        let canon = com_projeto(&app, "proj-b", &proj);
        std::fs::write(ws.join("arquivo.txt"), "conteúdo do workspace global").unwrap();
        std::fs::write(proj.join("arquivo.txt"), "conteúdo do projeto B").unwrap();
        let criada = call(
            &app,
            methods::SESSION_CREATE,
            json!({"title": "t", "project": "proj-b"}),
        )
        .unwrap();
        assert_eq!(criada["cwd"], json!(canon.display().to_string()));
        let sid = criada["id"].as_str().unwrap().to_string();
        // `@./arquivo.txt`: o `./` é o que a gramática do compose exige
        // (referência com `/`); o arquivo resolvido é o da sessão.
        let ack = call(
            &app,
            methods::SESSION_SEND,
            json!({"session_id": sid, "prompt": "leia @./arquivo.txt"}),
        )
        .unwrap();
        let run = ack["run_id"].as_str().unwrap().to_string();
        assert_eq!(wait_finished(&app, &run)["status"], "completed");
        let snapshot = call(&app, methods::SESSION_GET, json!({"session_id": sid})).unwrap();
        assert_eq!(
            snapshot["session"]["cwd"],
            json!(canon.display().to_string())
        );
        let turno = snapshot["turns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["role"] == "user")
            .expect("turno user persistido")
            .clone();
        assert!(
            turno["content"]
                .as_str()
                .unwrap()
                .contains("conteúdo do projeto B"),
            "{turno}"
        );
        assert!(
            !turno["content"]
                .as_str()
                .unwrap()
                .contains("workspace global"),
            "{turno}"
        );
    }

    #[test]
    fn broadcast_com_canal_cheio_nao_bloqueia_e_remove_a_conexao() {
        let app = app();
        let (tx, rx) = sync_channel::<Frame>(2);
        let frame = Frame::notification("event", json!({"seq": 1}));
        // Canal cheio de propósito: ninguém lê do rx.
        tx.try_send(frame.clone()).unwrap();
        tx.try_send(frame.clone()).unwrap();
        app.register_connection(42, tx);
        let inicio = std::time::Instant::now();
        app.broadcast(frame.clone());
        assert!(
            inicio.elapsed() < Duration::from_secs(2),
            "broadcast bloqueou num canal cheio"
        );
        assert!(
            app.broadcaster.lock().unwrap().is_empty(),
            "cliente lento deve ser removido"
        );
        // Os frames já enfileirados continuam lá; o do broadcast cheio não entrou.
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn broadcast_com_espaco_entrega_o_frame_e_mantem_a_conexao() {
        let app = app();
        let (tx, rx) = sync_channel::<Frame>(256);
        app.register_connection(7, tx);
        app.broadcast(Frame::notification(
            "event",
            json!({"seq": 9, "kind": "text.delta"}),
        ));
        assert_eq!(app.broadcaster.lock().unwrap().len(), 1);
        let Frame::Notification(n) = rx.recv_timeout(Duration::from_secs(2)).unwrap() else {
            panic!("frame inesperado");
        };
        assert_eq!(n.method, "event");
        assert_eq!(n.params, json!({"seq": 9, "kind": "text.delta"}));
    }

    #[test]
    fn broadcast_sem_receiver_remove_a_conexao() {
        let app = app();
        let (tx, rx) = sync_channel::<Frame>(256);
        drop(rx);
        app.register_connection(8, tx);
        app.broadcast(Frame::notification("event", json!({"seq": 1})));
        assert!(app.broadcaster.lock().unwrap().is_empty());
    }

    #[test]
    fn cliente_real_que_para_de_ler_eh_removido_e_handle_connection_retorna_sem_join() {
        let app = app();
        let (server_stream, client) = UnixStream::pair().unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let app_thread = app.clone();
        std::thread::spawn(move || {
            handle_connection(app_thread, server_stream);
            let _ = done_tx.send(());
        });
        // Espera a conexão ser registrada de verdade na thread da conexão.
        for _ in 0..500 {
            if !app.broadcaster.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !app.broadcaster.lock().unwrap().is_empty(),
            "conexão nunca foi registrada"
        );

        // Frames grandes: poucos enchem o buffer do socket (~208 KiB) e o
        // writer trava no write; os próximos enchem o canal (256) até o
        // try_send estourar e remover a conexão — sem bloquear quem publica.
        // O harness e2e usa kai_client::Client, que lê em thread própria e
        // não simula parada de leitura; por isso o par UnixStream direto aqui.
        let frame = Frame::notification("event", json!({"blob": "x".repeat(64 * 1024)}));
        let inicio = std::time::Instant::now();
        let mut removida = false;
        for _ in 0..600 {
            app.broadcast(frame.clone());
            if app.broadcaster.lock().unwrap().is_empty() {
                removida = true;
                break;
            }
        }
        assert!(
            inicio.elapsed() < Duration::from_secs(10),
            "broadcast bloqueou floodando um cliente que parou de ler"
        );
        assert!(removida, "cliente que parou de ler não foi removido");

        // EOF no lado de leitura do cliente (ele continua sem ler): o loop de
        // leitura termina e handle_connection retorna na hora, mesmo com o
        // writer bloqueado em write_frame — sem join pendurado. Com o join
        // antigo, isto só voltaria no write-timeout (ou nunca).
        client.shutdown(std::net::Shutdown::Write).unwrap();
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("handle_connection não retornou sem join");
        // Fechar o par desbloqueia a escrita do writer destacado (EPIPE).
        drop(client);
    }
}

//! Conversa: histórico, streaming de eventos, compositor com anexos, widgets
//! do modelo (spec 5.4) e controle da sessão.

use super::Reply;
use crate::backend::{request_id, uncertain_delivery};
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{Attachment, ChatState, Msg, Seg, TableRow};
use crate::{with, Ctx};
use kai_protocol::{methods, EventEnvelope, SessionInfo, TurnInfo};
use kai_widgets::{Segment, SvgStyle, Widget};
use serde_json::{json, Value};
use slint::{ComponentHandle, Image, Model as _, ModelRc, SharedString, VecModel};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMsg {
    pub role: String,
    pub text: String,
    pub time: String,
    pub streaming: bool,
}

impl ChatMsg {
    fn new(role: &str, text: impl Into<String>, time: &str) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
            time: fmt::hhmm(time),
            streaming: false,
        }
    }
}

#[derive(Default)]
pub struct Model {
    pub sessions: Vec<SessionInfo>,
    pub session: Option<SessionInfo>,
    pub msgs: Vec<ChatMsg>,
    pub run_id: Option<String>,
    pub busy: bool,
    pub tokens_in: u64,
    pub tokens_out: u64,
    /// (caminho, "image" | "audio")
    pub attachments: Vec<(String, String)>,
    /// Mensagens cujos widgets já foram respondidos.
    pub answered: HashSet<usize>,
    rows: Rc<VecModel<Msg>>,
    charts: HashMap<(usize, usize, bool), Image>,
    compositions: HashMap<Option<String>, Composition>,
    target: Option<String>,
    loading: bool,
    creating: bool,
    generation: u64,
    list_generation: u64,
    pending: Option<Submission>,
    cursor: i64,
    buffered: Vec<EventEnvelope>,
    terminal_runs: HashSet<String>,
    cancelling: bool,
    run_status: String,
    model_label: String,
    route_label: String,
    rejected_choice: Option<(usize, usize, usize)>,
}

#[derive(Default)]
struct Composition {
    draft: SharedString,
    attachments: Vec<(String, String)>,
    scroll_y: f32,
    following: bool,
}

struct Submission {
    id: String,
    prompt: String,
    draft: SharedString,
    attachments: Vec<(String, String)>,
    choice: Option<(usize, usize, usize)>,
    uncertain: bool,
}

impl Model {
    fn session_id(&self) -> Option<String> {
        self.session.as_ref().map(|s| s.id.clone())
    }

    fn blocked(&self) -> bool {
        self.loading || self.creating || self.pending.is_some()
    }
}

// ------------------------------------------------------------------- wiring --

pub fn wire(ctx: &Rc<Ctx>) {
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    st.set_messages(ModelRc::from(ctx.chat.borrow().rows.clone()));

    let w = ctx.weak();
    st.on_send(move |text| with(&w, |c| send(c, text.as_str())));
    let w = ctx.weak();
    st.on_cancel(move || with(&w, cancel));
    let w = ctx.weak();
    st.on_new_session(move || with(&w, |c| create_session(c, "nova conversa")));
    let w = ctx.weak();
    st.on_pick_session(move |i| {
        with(&w, |c| {
            let id = c
                .chat
                .borrow()
                .sessions
                .get(i as usize)
                .map(|s| s.id.clone());
            if let Some(id) = id {
                open_session(c, &id);
            }
        })
    });
    let w = ctx.weak();
    st.on_take_control(move || {
        with(&w, |c| {
            let m = c.chat.borrow();
            if let Some(id) = m.session_id().filter(|_| !m.blocked()) {
                let tag = format!("chat:control:{}", m.generation);
                drop(m);
                c.call(
                    &tag,
                    methods::SESSION_TAKE_CONTROL,
                    json!({"session_id": id}),
                );
            }
        })
    });
    let w = ctx.weak();
    st.on_attach(move || {
        with(&w, |c| {
            let m = c.chat.borrow();
            if m.blocked() || m.attachments.len() >= 4 {
                return;
            }
            let tag = format!("chat:attached:{}", m.generation);
            drop(m);
            let dir = c.workspace.borrow().clone();
            c.call(
                &tag,
                "local.pick_file",
                json!({"start_dir": dir, "kinds": ["image", "audio"]}),
            );
        })
    });
    let w = ctx.weak();
    st.on_remove_attachment(move |i| {
        with(&w, |c| {
            let mut m = c.chat.borrow_mut();
            if m.blocked() {
                return;
            }
            if (i as usize) < m.attachments.len() {
                m.attachments.remove(i as usize);
            }
            drop(m);
            sync_attachments(c);
        })
    });
    let w = ctx.weak();
    st.on_choose(move |mi, si, oi| with(&w, |c| choose(c, mi as usize, si as usize, oi as usize)));
    let w = ctx.weak();
    st.on_open_approvals(move || with(&w, |c| c.navigate("approvals")));
    let w = ctx.weak();
    st.on_review_uncertain(move || with(&w, review_uncertain));
}

/// Abre uma sessão pelo id (usado também pela tela de Sessões).
pub fn open_session(ctx: &Ctx, id: &str) {
    let m = ctx.chat.borrow();
    if m.creating || m.pending.is_some() {
        return;
    }
    drop(m);
    load_session(ctx, id);
}

fn load_session(ctx: &Ctx, id: &str) {
    let (generation, cursor) = {
        let mut m = ctx.chat.borrow_mut();
        if m.target.as_deref() != Some(id) {
            m.buffered.clear();
        }
        m.generation = m.generation.wrapping_add(1);
        m.target = Some(id.into());
        m.loading = true;
        (
            m.generation,
            if m.session_id().as_deref() == Some(id) {
                m.cursor
            } else {
                0
            },
        )
    };
    sync_header(ctx);
    ctx.call(
        &format!("chat:loaded:{generation}"),
        methods::SESSION_GET,
        json!({"session_id": id, "after_event": cursor}),
    );
}

pub fn on_connected(ctx: &Ctx) {
    let current = {
        let m = ctx.chat.borrow();
        m.target.clone().or_else(|| m.session_id())
    };
    if let Some(id) = current {
        load_session(ctx, &id);
    }
    list_sessions(ctx, "sessions");
}

pub fn on_disconnected(ctx: &Ctx) {
    let mut m = ctx.chat.borrow_mut();
    m.loading = false;
    if !m.creating {
        if let Some(pending) = &mut m.pending {
            pending.uncertain = true;
        }
    }
    drop(m);
    sync_header(ctx);
}

/// Recarrega a lista de sessões (após criar/renomear em outra tela).
pub fn reload_sessions(ctx: &Ctx) {
    list_sessions(ctx, "sessions_only");
}

fn list_sessions(ctx: &Ctx, action: &str) {
    let mut m = ctx.chat.borrow_mut();
    m.list_generation = m.list_generation.wrapping_add(1);
    let tag = format!("chat:{action}:{}", m.list_generation);
    drop(m);
    ctx.call(&tag, methods::SESSION_LIST, json!({}));
}

// ------------------------------------------------------------------ actions --

pub fn send(ctx: &Ctx, text: &str) {
    prepare_submission(ctx, text, None);
}

fn prepare_submission(ctx: &Ctx, text: &str, choice: Option<(usize, usize, usize)>) {
    let mut m = ctx.chat.borrow_mut();
    let prompt = text.trim();
    if prompt.is_empty() || m.busy || m.blocked() {
        return;
    }
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    let sid = m.session_id();
    m.rejected_choice = None;
    m.pending = Some(Submission {
        id: request_id(),
        prompt: prompt.into(),
        draft: st.get_draft(),
        attachments: if choice.is_none() {
            m.attachments.clone()
        } else {
            vec![]
        },
        choice,
        uncertain: false,
    });
    drop(m);
    st.set_error("".into());
    if let Some(sid) = sid {
        submit(ctx, &sid);
    } else {
        create_session(ctx, &fmt::short(prompt, 48));
    }
}

fn create_session(ctx: &Ctx, title: &str) {
    let mut m = ctx.chat.borrow_mut();
    if m.creating || m.loading || (m.pending.is_some() && m.session.is_some()) {
        return;
    }
    m.generation = m.generation.wrapping_add(1);
    m.creating = true;
    let tag = format!("chat:created:{}", m.generation);
    drop(m);
    ctx.ui().global::<ChatState>().set_error("".into());
    sync_header(ctx);
    ctx.call(&tag, methods::SESSION_CREATE, json!({"title": title}));
}

fn submit(ctx: &Ctx, sid: &str) {
    let m = ctx.chat.borrow();
    let Some(pending) = &m.pending else { return };
    let attachments: Vec<Value> = pending
        .attachments
        .iter()
        .map(|(p, k)| json!({"kind": k, "path": p}))
        .collect();
    let mut params = json!({"session_id": sid, "prompt": pending.prompt, "request_id": pending.id});
    if !attachments.is_empty() {
        params["attachments"] = Value::Array(attachments);
    }
    let tag = format!("chat:sent:{}", pending.id);
    drop(m);
    ctx.play(Sfx::Send);
    sync_header(ctx);
    sync_all(ctx);
    ctx.call(&tag, methods::SESSION_SEND, params);
}

fn cancel(ctx: &Ctx) {
    let mut m = ctx.chat.borrow_mut();
    if m.loading || m.creating || m.cancelling || !ctx.connected.get() {
        return;
    }
    let (Some(sid), Some(run)) = (m.session_id(), m.run_id.clone()) else {
        return;
    };
    m.cancelling = true;
    m.run_status = "Cancelamento solicitado…".into();
    let tag = format!("chat:cancelled:{}:{run}", m.generation);
    drop(m);
    sync_header(ctx);
    ctx.call(
        &tag,
        methods::SESSION_CANCEL,
        json!({"session_id": sid, "run_id": run}),
    );
}

/// Clique num widget interativo: vira mensagem do usuário e trava o widget.
fn choose(ctx: &Ctx, mi: usize, si: usize, oi: usize) {
    let reply = {
        let m = ctx.chat.borrow();
        if m.blocked() || is_locked(&m, mi) {
            return;
        }
        let Some(msg) = m.msgs.get(mi) else { return };
        let widgets: Vec<Widget> = segments_of(msg)
            .into_iter()
            .filter_map(|s| match s {
                Segment::Widget(w) => Some(w),
                Segment::Text(_) => None,
            })
            .collect();
        // `si` indexa os segmentos renderizados; achamos o widget correspondente.
        let rendered = render_segments(msg, mi, false, &mut HashMap::new());
        let widget_ordinal = rendered[..si.min(rendered.len())]
            .iter()
            .filter(|s| s.kind != "text" && s.kind != "code")
            .count();
        let Some(w) = widgets.get(widget_ordinal) else {
            return;
        };
        if !w.is_interactive() {
            return;
        }
        w.reply_for(oi)
    };
    let Some(reply) = reply else { return };
    prepare_submission(ctx, &reply, Some((mi, si, oi)));
}

// ---------------------------------------------------------------- replies --

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let Some((action, scope)) = action.split_once(':') else {
        return;
    };
    let local = ctx.chat.borrow();
    let applies = match action {
        "sessions" | "sessions_only" => scope.parse().ok() == Some(local.list_generation),
        "sent" => local.pending.as_ref().is_some_and(|p| p.id == scope),
        "cancelled" => scope.split_once(':').is_some_and(|(generation, run)| {
            generation.parse().ok() == Some(local.generation)
                && local.run_id.as_deref() == Some(run)
        }),
        _ => scope.parse().ok() == Some(local.generation),
    };
    drop(local);
    if !applies {
        return;
    }

    match (action, result) {
        ("sessions", Ok(v)) | ("sessions_only", Ok(v)) => {
            let list: Vec<SessionInfo> = serde_json::from_value(v).unwrap_or_default();
            let first = list.first().map(|s| s.id.clone());
            let mut m = ctx.chat.borrow_mut();
            let auto_open =
                action == "sessions" && m.session.is_none() && m.target.is_none() && !m.blocked();
            m.sessions = list;
            drop(m);
            sync_header(ctx);
            if auto_open {
                if let Some(id) = first {
                    open_session(ctx, &id);
                }
            }
        }
        ("loaded", Ok(v)) => {
            if let Err(e) = apply_snapshot(ctx, &v) {
                load_failed(ctx, &e);
            }
        }
        ("loaded", Err(e)) => load_failed(ctx, &e),
        ("created", Ok(v)) => {
            let Ok(session) = serde_json::from_value::<SessionInfo>(v) else {
                reject_submission(ctx, "created", "resposta inválida do daemon");
                return;
            };
            let pending = ctx.chat.borrow().pending.is_some();
            switch_context(ctx, session.clone(), pending);
            ctx.chat.borrow_mut().creating = false;
            sync_header(ctx);
            sync_all(ctx);
            if pending {
                submit(ctx, &session.id);
            }
        }
        ("sent", Ok(v)) => {
            if let Some(r) = v["run_id"].as_str() {
                let mut m = ctx.chat.borrow_mut();
                if !m.terminal_runs.contains(r) {
                    m.run_id = Some(r.into());
                    m.busy = true;
                    m.run_status.clear();
                }
                drop(m);
                confirm_submission(ctx);
            } else {
                mark_uncertain(ctx);
            }
        }
        ("sent", Err(e)) if uncertain_delivery(&e) => mark_uncertain(ctx),
        ("sent" | "created", Err(e)) => reject_submission(ctx, action, &e),
        ("control", Ok(v)) => {
            ctx.toast("success", "Você assumiu o controle desta sessão.");
            if let Some(s) = ctx.chat.borrow_mut().session.as_mut() {
                s.controller = v["controller"].as_str().unwrap_or("").to_string();
            }
            sync_header(ctx);
        }
        ("attached", Ok(v)) => {
            let Some(path) = v["path"].as_str() else {
                return;
            };
            let Some(kind) = attachment_kind(path) else {
                ctx.toast("error", "Anexe uma imagem (png, jpg, webp, gif) ou áudio (mp3, wav, ogg, flac, m4a, webm).");
                return;
            };
            let mut m = ctx.chat.borrow_mut();
            if m.attachments.len() < 4 && !m.attachments.iter().any(|(p, _)| p == path) {
                m.attachments.push((path.to_string(), kind.to_string()));
            }
            drop(m);
            sync_attachments(ctx);
        }
        ("attached", Err(e)) => {
            if e != "cancelado" {
                ctx.toast("error", format!("Não foi possível escolher o arquivo: {e}"));
            }
        }
        ("cancelled", Ok(_)) => {}
        ("cancelled", Err(e)) => {
            ctx.chat.borrow_mut().cancelling = false;
            if e.contains("não está ativa") || uncertain_delivery(&e) {
                ctx.chat.borrow_mut().run_status = "Verificando o desfecho da execução…".into();
                let sid = ctx.chat.borrow().session_id();
                if let Some(sid) = sid {
                    load_session(ctx, &sid);
                }
            } else {
                ctx.chat.borrow_mut().run_status.clear();
                ctx.ui()
                    .global::<ChatState>()
                    .set_error(error_text(action, &e).into());
            }
            sync_header(ctx);
        }
        (_, Err(e)) => {
            ctx.ui()
                .global::<ChatState>()
                .set_error(error_text(action, &e).into());
            ctx.play(Sfx::Error);
            sync_header(ctx);
        }
        _ => {}
    }
}

fn switch_context(ctx: &Ctx, session: SessionInfo, carry_first_prompt: bool) {
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    let mut m = ctx.chat.borrow_mut();
    let previous = m.session_id();
    if previous.as_deref() != Some(session.id.as_str()) {
        if !carry_first_prompt {
            let composition = Composition {
                draft: st.get_draft(),
                attachments: std::mem::take(&mut m.attachments),
                scroll_y: st.get_scroll_y(),
                following: st.get_following(),
            };
            m.compositions.insert(previous, composition);
            let restored = m.compositions.remove(&Some(session.id.clone()));
            let following = restored.as_ref().is_none_or(|c| c.following);
            let composition = restored.unwrap_or_default();
            m.attachments = composition.attachments;
            st.set_draft(composition.draft);
            st.set_restored_y(composition.scroll_y);
            st.set_restored_following(following);
            st.set_context_token(st.get_context_token().wrapping_add(1));
        }
        m.msgs.clear();
        m.answered.clear();
        m.terminal_runs.clear();
        m.rejected_choice = None;
        m.model_label.clear();
        m.route_label.clear();
        m.run_status.clear();
        m.tokens_in = 0;
        m.tokens_out = 0;
        m.run_id = None;
        m.cursor = 0;
        m.busy = false;
        m.cancelling = false;
    }
    if let Some(listed) = m.sessions.iter_mut().find(|s| s.id == session.id) {
        *listed = session.clone();
    } else {
        m.sessions.insert(0, session.clone());
    }
    m.session = Some(session);
    m.target = None;
    m.loading = false;
    drop(m);
    sync_attachments(ctx);
}

fn apply_snapshot(ctx: &Ctx, v: &Value) -> Result<(), String> {
    let session: SessionInfo =
        serde_json::from_value(v["session"].clone()).map_err(|e| e.to_string())?;
    if ctx.chat.borrow().target.as_deref() != Some(session.id.as_str()) {
        return Err("o daemon retornou outra sessão".into());
    }
    let turns: Vec<TurnInfo> =
        serde_json::from_value(v["turns"].clone()).map_err(|e| e.to_string())?;
    let mut events: Vec<EventEnvelope> =
        serde_json::from_value(v["events"].clone()).unwrap_or_default();
    events.sort_by_key(|e| e.seq);
    let previous_run = ctx.chat.borrow().run_id.clone();
    switch_context(ctx, session, false);
    let run = &v["run"];
    let status = run["status"].as_str().unwrap_or("");
    let active = matches!(status, "running" | "cancelling");
    let run_id = run["run_id"].as_str();
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    {
        let mut m = ctx.chat.borrow_mut();
        let partial = if active && previous_run.as_deref() == run_id {
            m.msgs.iter().rev().find(|msg| msg.streaming).cloned()
        } else {
            None
        };
        m.msgs = turns
            .iter()
            .map(|t| ChatMsg::new(&t.role, &t.content, &t.created_at))
            .collect();
        m.charts.clear();
        if v.get("event_cursor").is_some() {
            m.busy = active;
            m.cancelling = status == "cancelling";
            m.run_id = run_id.filter(|_| active).map(str::to_owned);
            m.run_status = status_label(status).into();
            if let Some(run_id) = run_id.filter(|_| !active) {
                m.terminal_runs.insert(run_id.into());
            }
        }
        if let Some(partial) = partial {
            m.msgs.push(partial);
        }
        if let Some(approvals) = v["pending_approvals"].as_array() {
            for a in approvals {
                m.msgs.push(ChatMsg::new(
                    "approval",
                    format!(
                        "Aprovação necessária — {}: {}",
                        a["tool"].as_str().unwrap_or(""),
                        a["summary"].as_str().unwrap_or(""),
                    ),
                    a["created_at"].as_str().unwrap_or(""),
                ));
            }
        }
    }
    st.set_error("".into());
    for event in &events {
        project_replay(ctx, event, active, run_id);
    }
    let buffered = {
        let mut m = ctx.chat.borrow_mut();
        if let Some(cursor) = v["event_cursor"].as_i64() {
            m.cursor = m.cursor.max(cursor);
        }
        let mut queued = std::mem::take(&mut m.buffered);
        queued.sort_by_key(|e| e.seq);
        queued
    };
    if submission_matches(ctx, run) {
        confirm_submission(ctx);
    }
    for event in &buffered {
        on_event(ctx, event);
    }
    sync_header(ctx);
    sync_all(ctx);
    Ok(())
}

fn project_replay(ctx: &Ctx, event: &EventEnvelope, active: bool, run_id: Option<&str>) {
    let p = &event.payload;
    let mut m = ctx.chat.borrow_mut();
    if m.session_id().as_deref() != Some(event.session_id.as_str()) || event.seq <= m.cursor {
        return;
    }
    m.cursor = event.seq;
    match event.kind.as_str() {
        "usage" => {
            m.tokens_in += p["input"].as_u64().unwrap_or(0);
            m.tokens_out += p["output"].as_u64().unwrap_or(0);
        }
        "provider.started" => m.model_label = provider_label(p),
        "routing.decided" => m.route_label = route_label(p),
        "text.delta" if active && p["run_id"].as_str().is_none_or(|id| Some(id) == run_id) => {
            append_delta(&mut m, p["text"].as_str().unwrap_or(""), &event.ts);
        }
        "run.cancelling" => {
            m.cancelling = true;
            m.run_status = "Cancelamento solicitado…".into();
        }
        // Desfecho já refletido no histórico: só acerta o estado, sem repetir texto.
        terminal @ ("run.finished" | "run.cancelled" | "run.error") => {
            m.busy = false;
            m.cancelling = false;
            m.run_id = None;
            m.terminal_runs
                .insert(p["run_id"].as_str().unwrap_or("").into());
            if let Some(last) = m.msgs.last_mut() {
                last.streaming = false;
            }
            let status = match terminal {
                "run.cancelled" => "Cancelado".to_string(),
                "run.error" => {
                    m.msgs.push(ChatMsg::new(
                        "error",
                        format!("Erro: {}", p["error"].as_str().unwrap_or("")),
                        &event.ts,
                    ));
                    String::new()
                }
                _ => String::new(),
            };
            m.run_status = status;
        }
        _ => {}
    }
    drop(m);
    if event.kind == "run.started" && submission_matches(ctx, p) {
        confirm_submission(ctx);
    }
}

fn load_failed(ctx: &Ctx, error: &str) {
    let mut m = ctx.chat.borrow_mut();
    m.loading = false;
    m.target = None;
    let buffered = std::mem::take(&mut m.buffered);
    drop(m);
    for event in &buffered {
        on_event(ctx, event);
    }
    ctx.ui()
        .global::<ChatState>()
        .set_error(error_text("loaded", error).into());
    sync_header(ctx);
}

fn submission_matches(ctx: &Ctx, value: &Value) -> bool {
    ctx.chat
        .borrow()
        .pending
        .as_ref()
        .is_some_and(|p| value["request_id"].as_str() == Some(p.id.as_str()))
}

fn confirm_submission(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    let mut m = ctx.chat.borrow_mut();
    let Some(pending) = m.pending.take() else {
        return;
    };
    if let Some((message, _, _)) = pending.choice {
        m.answered.insert(message);
    } else {
        if st.get_draft() == pending.draft {
            st.set_draft("".into());
        }
        m.attachments.retain(|a| !pending.attachments.contains(a));
    }
    drop(m);
    sync_attachments(ctx);
    sync_header(ctx);
    sync_all(ctx);
}

fn reject_submission(ctx: &Ctx, action: &str, error: &str) {
    let mut m = ctx.chat.borrow_mut();
    m.creating = false;
    m.rejected_choice = m.pending.take().and_then(|p| p.choice);
    drop(m);
    ctx.ui()
        .global::<ChatState>()
        .set_error(error_text(action, error).into());
    ctx.play(Sfx::Error);
    sync_header(ctx);
    sync_all(ctx);
    let focus = ctx.chat.borrow().rejected_choice;
    if let Some((mi, si, _)) = focus {
        let ui = ctx.ui();
        let st = ui.global::<ChatState>();
        st.set_focus_message(mi as i32);
        st.set_focus_segment(si as i32);
        st.set_focus_token(st.get_focus_token().wrapping_add(1));
    }
}

fn mark_uncertain(ctx: &Ctx) {
    let mut m = ctx.chat.borrow_mut();
    if let Some(p) = &mut m.pending {
        p.uncertain = true;
    }
    let sid = m.session_id();
    drop(m);
    if let Some(sid) = sid.filter(|_| ctx.connected.get()) {
        load_session(ctx, &sid);
    }
    sync_header(ctx);
}

fn review_uncertain(ctx: &Ctx) {
    let mut m = ctx.chat.borrow_mut();
    if m.loading || !m.pending.as_ref().is_some_and(|p| p.uncertain) {
        return;
    }
    m.pending = None;
    drop(m);
    sync_header(ctx);
    sync_all(ctx);
}

fn error_text(action: &str, e: &str) -> String {
    let what = match action {
        "sent" => "enviar a mensagem",
        "created" => "criar a sessão",
        "loaded" => "abrir a sessão",
        "sessions" | "sessions_only" => "listar as sessões",
        "cancelled" => "cancelar",
        "control" => "assumir o controle",
        _ => "concluir a ação",
    };
    format!("Não foi possível {what}: {e}")
}

pub fn attachment_kind(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => Some("image"),
        "mp3" | "wav" | "ogg" | "flac" | "webm" | "m4a" => Some("audio"),
        _ => None,
    }
}

// ----------------------------------------------------------------- events --

pub fn on_event(ctx: &Ctx, ev: &EventEnvelope) {
    let mut m = ctx.chat.borrow_mut();
    if m.loading {
        // O snapshot em andamento já cobre o backlog: só o que é posterior ao
        // cursor de envio fica para depois da resposta.
        if m.target.is_some() {
            if m.buffered.len() < 256 && !m.buffered.iter().any(|b| b.seq == ev.seq) {
                m.buffered.push(ev.clone());
            }
            return;
        }
    }
    if m.session_id().as_deref() != Some(ev.session_id.as_str()) || ev.seq <= m.cursor {
        return;
    }
    m.cursor = ev.seq;
    let active_run = m.run_id.clone();
    let seen_terminal = m
        .terminal_runs
        .contains(ev.payload["run_id"].as_str().unwrap_or_default());
    drop(m);
    let matched = submission_matches(ctx, &ev.payload);
    let p = &ev.payload;
    let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
    match ev.kind.as_str() {
        "run.started" => {
            {
                let mut m = ctx.chat.borrow_mut();
                // Evento atrasado de run já encerrada (replay/duplicata): não reabre.
                if seen_terminal {
                    return;
                }
                m.busy = true;
                m.run_id = Some(s("run_id"));
                m.run_status.clear();
                m.cancelling = false;
                let prompt = s("prompt");
                let last_user = m.msgs.last().is_some_and(|x| x.role == "user");
                if !prompt.is_empty() && !last_user && !matched {
                    m.msgs.push(ChatMsg::new("user", prompt, &ev.ts));
                }
            }
            if matched {
                confirm_submission(ctx);
            }
            sync_all(ctx);
            sync_header(ctx);
        }
        "text.delta" => {
            if active_run.as_deref().is_some_and(|id| id != s("run_id")) {
                return;
            }
            let appended = {
                let mut m = ctx.chat.borrow_mut();
                m.busy = true;
                append_delta(&mut m, &s("text"), &ev.ts)
            };
            if appended {
                sync_last(ctx);
            } else {
                sync_all(ctx);
            }
        }
        "tool.proposed" => push(
            ctx,
            "action",
            format!("{} — {}", s("tool"), s("summary")),
            &ev.ts,
        ),
        "tool.result" => {
            let out = fmt::short(&s("output"), 1200);
            let err = p["is_error"].as_bool().unwrap_or(false);
            push(ctx, if err { "error" } else { "result" }, out, &ev.ts);
        }
        "approval.requested" => {
            push(
                ctx,
                "approval",
                format!("Aprovação necessária — {}: {}", s("tool"), s("summary")),
                &ev.ts,
            );
        }
        "notice" => {
            let role = if s("level") == "error" {
                "error"
            } else {
                "notice"
            };
            push(ctx, role, s("message"), &ev.ts);
        }
        "provider.fallback" => push(
            ctx,
            "notice",
            format!("Trocando de {} para {}: {}", s("from"), s("to"), s("error")),
            &ev.ts,
        ),
        "provider.started" => {
            ctx.chat.borrow_mut().model_label = provider_label(p);
            sync_header(ctx);
        }
        "routing.decided" => {
            ctx.chat.borrow_mut().route_label = route_label(p);
            sync_header(ctx);
        }
        "usage" => {
            {
                let mut m = ctx.chat.borrow_mut();
                m.tokens_in += p["input"].as_u64().unwrap_or(0);
                m.tokens_out += p["output"].as_u64().unwrap_or(0);
            }
            sync_header(ctx);
        }
        "run.cancelling" => {
            {
                let mut m = ctx.chat.borrow_mut();
                if m.run_id.as_deref() == Some(s("run_id").as_str()) {
                    m.cancelling = true;
                    m.run_status = "Cancelamento solicitado…".into();
                }
            }
            push(ctx, "notice", "Cancelando a execução…".to_string(), &ev.ts);
            sync_header(ctx);
        }
        "run.cancelled" => {
            let applies = {
                let mut m = ctx.chat.borrow_mut();
                let applies = m.run_id.as_deref() == Some(s("run_id").as_str()) || matched;
                if applies {
                    m.busy = false;
                    m.cancelling = false;
                    m.run_id = None;
                    m.run_status = "Cancelado".into();
                    m.terminal_runs.insert(s("run_id"));
                    if let Some(last) = m.msgs.last_mut() {
                        last.streaming = false;
                    }
                }
                applies
            };
            if applies {
                if matched {
                    confirm_submission(ctx);
                }
                ctx.ui().global::<ChatState>().set_error("".into());
                sync_all(ctx);
                sync_header(ctx);
            }
        }
        "run.finished" => {
            let cancelled = s("status") == "cancelled";
            {
                let mut m = ctx.chat.borrow_mut();
                if m.run_id.is_some() && m.run_id.as_deref() != Some(s("run_id").as_str()) {
                    return;
                }
                if m.run_id.is_none() && seen_terminal {
                    return;
                }
                m.busy = false;
                m.cancelling = false;
                m.run_id = None;
                m.run_status = if cancelled {
                    "Cancelado".into()
                } else {
                    String::new()
                };
                m.terminal_runs.insert(s("run_id"));
                let text = s("text");
                match m.msgs.last_mut() {
                    Some(last) if last.role == "assistant" && last.streaming => {
                        last.streaming = false;
                        if !text.is_empty() {
                            last.text = text;
                        }
                    }
                    _ if !text.is_empty() && !cancelled => {
                        m.msgs.push(ChatMsg::new("assistant", text, &ev.ts))
                    }
                    _ => {}
                }
            }
            if matched {
                confirm_submission(ctx);
            }
            if !cancelled {
                ctx.play(Sfx::Done);
            }
            sync_all(ctx);
            sync_header(ctx);
        }
        "run.error" => {
            {
                let mut m = ctx.chat.borrow_mut();
                if m.run_id.is_some() && m.run_id.as_deref() != Some(s("run_id").as_str()) {
                    return;
                }
                m.busy = false;
                m.cancelling = false;
                m.run_id = None;
                m.run_status.clear();
                m.terminal_runs.insert(s("run_id"));
                if let Some(last) = m.msgs.last_mut() {
                    last.streaming = false;
                }
                m.msgs.push(ChatMsg::new(
                    "error",
                    format!("Erro: {}", s("error")),
                    &ev.ts,
                ));
            }
            if matched {
                confirm_submission(ctx);
            }
            ctx.play(Sfx::Error);
            sync_all(ctx);
            sync_header(ctx);
        }
        "control.taken" => {
            if let Some(sess) = ctx.chat.borrow_mut().session.as_mut() {
                sess.controller = s("controller");
            }
            sync_header(ctx);
        }
        _ => {}
    }
}

fn push(ctx: &Ctx, role: &str, text: String, ts: &str) {
    ctx.chat
        .borrow_mut()
        .msgs
        .push(ChatMsg::new(role, text, ts));
    sync_all(ctx);
}

fn append_delta(m: &mut Model, text: &str, ts: &str) -> bool {
    match m.msgs.last_mut() {
        Some(last) if last.role == "assistant" && last.streaming => {
            last.text.push_str(text);
            true
        }
        _ => {
            let mut msg = ChatMsg::new("assistant", text, ts);
            msg.streaming = true;
            m.msgs.push(msg);
            false
        }
    }
}

fn provider_label(p: &Value) -> String {
    format!(
        "{} · {}",
        p["provider"].as_str().unwrap_or(""),
        p["model"].as_str().unwrap_or("")
    )
}

fn route_label(p: &Value) -> String {
    format!("rota: {}", p["route"].as_str().unwrap_or(""))
}

fn status_label(status: &str) -> &'static str {
    match status {
        "running" => "Executando…",
        "cancelling" => "Cancelamento solicitado…",
        "cancelled" => "Cancelado",
        _ => "",
    }
}

// -------------------------------------------------------------- rendering --

fn who(role: &str) -> &'static str {
    match role {
        "user" => "Você",
        "assistant" => "kAI",
        "action" => "Ação proposta",
        "result" => "Resultado",
        "error" => "Erro",
        "approval" => "Aprovação",
        "tool" => "Ferramenta",
        _ => "Aviso",
    }
}

fn segments_of(msg: &ChatMsg) -> Vec<Segment> {
    if msg.role == "assistant" && !msg.streaming {
        kai_widgets::split(&msg.text)
    } else {
        vec![Segment::Text(msg.text.clone())]
    }
}

/// Um widget interativo trava quando foi respondido ou a conversa seguiu.
fn is_locked(m: &Model, mi: usize) -> bool {
    m.answered.contains(&mi) || m.busy || m.msgs.iter().skip(mi + 1).any(|x| x.role == "user")
}

fn text_segs(text: &str) -> Vec<Seg> {
    // Separa blocos de código cercados (``` … ```) para fonte monoespaçada.
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut code: Option<String> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        match &mut code {
            None if trimmed.starts_with("```") => {
                if !buf.trim().is_empty() {
                    out.push(seg("text", buf.trim_end()));
                }
                buf.clear();
                code = Some(String::new());
            }
            Some(c) if trimmed.starts_with("```") => {
                out.push(seg("code", c.trim_end()));
                code = None;
            }
            Some(c) => c.push_str(line),
            None => buf.push_str(line),
        }
    }
    if let Some(c) = code {
        // Cerca não fechada (ainda chegando): mostra como código mesmo assim.
        out.push(seg("code", c.trim_end()));
    }
    if !buf.trim().is_empty() || out.is_empty() {
        out.push(seg("text", buf.trim_end()));
    }
    out
}

fn seg(kind: &str, text: &str) -> Seg {
    Seg {
        kind: kind.into(),
        text: text.into(),
        ..Default::default()
    }
}

fn strings(v: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        v.into_iter().map(SharedString::from).collect::<Vec<_>>(),
    ))
}

fn widget_seg(
    w: &Widget,
    key: (usize, usize, bool),
    charts: &mut HashMap<(usize, usize, bool), Image>,
) -> Seg {
    let mut s = Seg {
        kind: w.kind().into(),
        title: w.title().unwrap_or("").into(),
        text: w.fallback_text().into(),
        ..Default::default()
    };
    match w {
        Widget::LineChart(_) | Widget::BarChart(_) | Widget::PieChart(_) => {
            let style = SvgStyle {
                dark: key.2,
                width: 640,
                height: 360,
            };
            let img = charts.entry(key).or_insert_with(|| {
                kai_widgets::chart_svg(w, &style)
                    .and_then(|svg| Image::load_from_svg_data(svg.as_bytes()).ok())
                    .unwrap_or_default()
            });
            s.kind = "chart".into();
            s.chart = img.clone();
            s.chart_ratio = 360.0 / 640.0;
        }
        Widget::Table(t) => {
            s.columns = strings(t.columns.clone());
            let rows: Vec<TableRow> = t
                .rows
                .iter()
                .map(|r| TableRow {
                    cells: strings(r.iter().map(|c| c.to_string()).collect()),
                })
                .collect();
            s.rows = ModelRc::new(VecModel::from(rows));
        }
        Widget::Metric(m) => {
            s.text = m.label.clone().into();
            s.value = m.value_text().into();
            s.delta = m.delta.clone().unwrap_or_default().into();
            s.trend = m.trend_str().into();
        }
        Widget::Choices(c) => {
            s.text = c.prompt.clone().unwrap_or_default().into();
            s.options = strings(w.options());
        }
        Widget::Buttons(_) => {
            s.text = "".into();
            s.options = strings(w.options());
        }
    }
    s
}

fn render_segments(
    msg: &ChatMsg,
    mi: usize,
    dark: bool,
    charts: &mut HashMap<(usize, usize, bool), Image>,
) -> Vec<Seg> {
    let mut out = Vec::new();
    for (wi, segment) in segments_of(msg).into_iter().enumerate() {
        match segment {
            Segment::Text(t) => out.extend(text_segs(&t)),
            Segment::Widget(w) => out.push(widget_seg(&w, (mi, wi, dark), charts)),
        }
    }
    out
}

fn lock_note(m: &Model, mi: usize) -> &'static str {
    if m.answered.contains(&mi) {
        "Escolha registrada."
    } else if m.busy {
        "Aguarde a execução atual antes de responder."
    } else if m.msgs.iter().skip(mi + 1).any(|x| x.role == "user") {
        "Opção de um turno anterior."
    } else {
        ""
    }
}

fn row(m: &mut Model, mi: usize, dark: bool) -> Msg {
    let note = lock_note(m, mi);
    let msg = m.msgs[mi].clone();
    let segs = render_segments(&msg, mi, dark, &mut m.charts);
    Msg {
        role: msg.role.clone().into(),
        who: who(&msg.role).into(),
        time: msg.time.clone().into(),
        segs: ModelRc::new(VecModel::from(segs)),
        streaming: msg.streaming,
        locked: !note.is_empty(),
        lock_note: note.into(),
    }
}

/// Reconstrói todas as linhas (mudanças estruturais).
pub fn sync_all(ctx: &Ctx) {
    let dark = ctx.prefs.borrow().dark();
    let mut m = ctx.chat.borrow_mut();
    let rows: Vec<Msg> = (0..m.msgs.len()).map(|i| row(&mut m, i, dark)).collect();
    m.rows.set_vec(rows);
    drop(m);
    bump_scroll(ctx);
}

/// Atualiza só a última linha (streaming).
fn sync_last(ctx: &Ctx) {
    let dark = ctx.prefs.borrow().dark();
    let mut m = ctx.chat.borrow_mut();
    let n = m.msgs.len();
    if n == 0 {
        return;
    }
    let r = row(&mut m, n - 1, dark);
    if m.rows.row_count() == n {
        m.rows.set_row_data(n - 1, r);
    } else {
        drop(m);
        sync_all(ctx);
        return;
    }
    drop(m);
    bump_scroll(ctx);
}

fn bump_scroll(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    st.set_scroll_token(st.get_scroll_token().wrapping_add(1));
}

fn head(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    let m = ctx.chat.borrow();
    st.set_busy(m.busy);
    st.set_model_label(m.model_label.clone().into());
    st.set_route_label(m.route_label.clone().into());
    st.set_run_status(m.run_status.clone().into());
    st.set_can_cancel(!m.cancelling && m.run_id.is_some());
    st.set_loading(m.loading || m.creating);
    st.set_creating(m.creating);
    st.set_blocked(m.blocked());
    st.set_pending_note(match &m.pending {
        Some(p) if p.uncertain => PENDING_UNCERTAIN.into(),
        Some(p) if m.creating => PENDING_CREATING.into(),
        Some(_) => PENDING_SENDING.into(),
        None => "".into(),
    });
}

fn sync_header(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    head(ctx);
    let m = ctx.chat.borrow();
    let titles: Vec<String> = m
        .sessions
        .iter()
        .map(|s| {
            if s.title.is_empty() {
                fmt::short(&s.id, 12)
            } else {
                s.title.clone()
            }
        })
        .collect();
    st.set_session_titles(strings(titles));
    match &m.session {
        Some(s) => {
            st.set_session_id(s.id.clone().into());
            st.set_session_title(s.title.clone().into());
            st.set_session_index(
                m.sessions
                    .iter()
                    .position(|x| x.id == s.id)
                    .map(|i| i as i32)
                    .unwrap_or(-1),
            );
            st.set_controller_note(if s.controller.is_empty() {
                "".into()
            } else {
                format!("Controle: {}", s.controller).into()
            });
        }
        None => {
            st.set_session_id("".into());
            st.set_session_title(if m.target.is_some() || m.loading {
                "Abrindo conversa…".into()
            } else {
                "Nova conversa".into()
            });
            st.set_session_index(-1);
            st.set_controller_note("".into());
        }
    }
    st.set_usage_label(if m.tokens_in + m.tokens_out > 0 {
        format!(
            "↑{} ↓{} tokens ({} no total)",
            fmt::count(m.tokens_in),
            fmt::count(m.tokens_out),
            m.tokens_in + m.tokens_out
        )
        .into()
    } else {
        "".into()
    });
}

const PENDING_CREATING: &str = "Criando a conversa antes de enviar…";
const PENDING_SENDING: &str = "Enviando…";
const PENDING_UNCERTAIN: &str =
    "Entrega incerta: a conexão caiu antes da confirmação. Verifique a conversa antes de reenviar.";

fn sync_attachments(ctx: &Ctx) {
    let ui = ctx.ui();
    let items: Vec<Attachment> = ctx
        .chat
        .borrow()
        .attachments
        .iter()
        .map(|(p, k)| Attachment {
            path: std::path::Path::new(p)
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_else(|| p.clone())
                .into(),
            kind: k.clone().into(),
        })
        .collect();
    ui.global::<ChatState>()
        .set_attachments(ModelRc::new(VecModel::from(items)));
}

/// Re-renderiza (ex.: troca de tema muda a paleta dos gráficos).
pub fn rerender(ctx: &Ctx) {
    sync_all(ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_fences_become_code_segments() {
        let segs = text_segs("antes\n```rust\nfn a() {}\n```\ndepois");
        let kinds: Vec<_> = segs.iter().map(|s| s.kind.to_string()).collect();
        assert_eq!(kinds, vec!["text", "code", "text"]);
        assert_eq!(segs[1].text, "fn a() {}");
    }

    #[test]
    fn attachment_kinds() {
        assert_eq!(attachment_kind("a.PNG"), Some("image"));
        assert_eq!(attachment_kind("a.m4a"), Some("audio"));
        assert_eq!(attachment_kind("a.txt"), None);
    }
}

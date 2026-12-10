//! Conversa: histórico, streaming de eventos, compositor com anexos, widgets
//! do modelo (spec 5.4) e controle da sessão.

use super::Reply;
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{AppState, Attachment, ChatState, Msg, Seg, TableRow};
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
    /// Prompt aguardando a criação da sessão.
    pub pending_prompt: Option<String>,
    /// (caminho, "image" | "audio")
    pub attachments: Vec<(String, String)>,
    /// Mensagens cujos widgets já foram respondidos.
    pub answered: HashSet<usize>,
    /// Valores dos modelos escolhíveis (paralelo aos rótulos da tela).
    /// Índice 0 = roteamento padrão (""), útil quando o daemon aceitar
    /// modelo por turno; hoje `session.send` não tem esse campo.
    pub model_values: Vec<String>,
    /// Seleção do compositor guardada nesta janela. Só o perfil é enviado
    /// (o daemon aceita `profile`); modelo/esforço não são inventados no fio.
    pub picked_model: usize,
    pub picked_effort: usize,
    pub picked_profile: usize,
    /// Nomes das skills conhecidas (para o seletor `@skill:` do compositor).
    pub skill_names: Vec<String>,
    rows: Rc<VecModel<Msg>>,
    charts: HashMap<(usize, usize, bool), Image>,
}

impl Model {
    fn session_id(&self) -> Option<String> {
        self.session.as_ref().map(|s| s.id.clone())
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
    st.on_new_session(move || {
        with(&w, |c| {
            c.call(
                "chat:created",
                methods::SESSION_CREATE,
                json!({"title": "nova conversa"}),
            )
        })
    });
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
            if let Some(id) = c.chat.borrow().session_id() {
                c.call(
                    "chat:control",
                    methods::SESSION_TAKE_CONTROL,
                    json!({"session_id": id}),
                );
            }
        })
    });
    let w = ctx.weak();
    st.on_attach(move || {
        with(&w, |c| {
            if c.chat.borrow().attachments.len() >= 4 {
                return;
            }
            let dir = c.workspace.borrow().clone();
            c.call(
                "chat:attached",
                "local.pick_file",
                json!({"start_dir": dir, "kinds": ["image", "audio"]}),
            );
        })
    });
    let w = ctx.weak();
    st.on_remove_attachment(move |i| {
        with(&w, |c| {
            let mut m = c.chat.borrow_mut();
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
    st.on_model_picked(move |i| {
        with(&w, |c| {
            c.chat.borrow_mut().picked_model = i.max(0) as usize;
            sync_selection_note(c);
        })
    });
    let w = ctx.weak();
    st.on_effort_picked(move |i| {
        with(&w, |c| {
            c.chat.borrow_mut().picked_effort = i.max(0) as usize;
            sync_selection_note(c);
        })
    });
    let w = ctx.weak();
    st.on_profile_picked(move |i| {
        with(&w, |c| {
            c.chat.borrow_mut().picked_profile = i.max(0) as usize;
            sync_selection_note(c);
        })
    });
    let w = ctx.weak();
    st.on_skill_picked(move |i| {
        with(&w, |c| {
            // Insere "@skill:<nome> " no começo do rascunho e volta ao início
            // da lista (a expansão acontece no daemon, como na CLI).
            let name = c
                .chat
                .borrow()
                .skill_names
                .get((i.max(0) as usize).saturating_sub(1))
                .cloned();
            let ui = c.ui();
            let st = ui.global::<ChatState>();
            st.set_skill_index(0);
            if let Some(name) = name {
                let draft = st.get_draft().to_string();
                let merged = if draft.trim().is_empty() {
                    format!("@skill:{name} ")
                } else {
                    format!("@skill:{name} {draft}")
                };
                st.set_draft(merged.into());
            }
        })
    });
}

/// Método de listagem de skills. Ainda não há constante em `kai-protocol`
/// nem handler no daemon neste base (existe no binário mais novo, onde a CLI
/// o usa); por isso a string literal e o erro degradam para um aviso na
/// conversa em vez de quebrar o envio.
const SKILLS_LIST: &str = "skills.list";

/// Nomes (e descrições) de uma resposta de `skills.list`, em qualquer um dos
/// formatos plausíveis: lista de objetos {name|id, description|task}, lista
/// de strings, ou objeto {"skills": [...]}.
fn skills_from(v: &Value) -> Vec<(String, String)> {
    let list: Option<&Vec<Value>> = match v {
        Value::Array(a) => Some(a),
        _ => v["skills"].as_array(),
    };
    let Some(list) = list else { return Vec::new() };
    list.iter()
        .filter_map(|item| {
            if let Some(name) = item.as_str() {
                let name = name.trim();
                return (!name.is_empty()).then(|| (name.to_string(), String::new()));
            }
            let name = item["name"]
                .as_str()
                .or_else(|| item["id"].as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if name.is_empty() {
                return None;
            }
            let desc = item["description"]
                .as_str()
                .or_else(|| item["task"].as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            Some((name, desc))
        })
        .collect()
}

/// Guarda os nomes para o seletor e mostra a lista na conversa (quando
/// `visible`, isto é, pedida pelo usuário com `/skills`).
fn show_skills(ctx: &Ctx, v: &Value, visible: bool) {
    let skills = skills_from(v);
    {
        let names: Vec<String> = skills.iter().map(|(n, _)| n.clone()).collect();
        ctx.chat.borrow_mut().skill_names = names;
    }
    let mut labels = vec!["(nenhuma skill listada)".to_string()];
    if !skills.is_empty() {
        labels = std::iter::once("(inserir skill…)".to_string())
            .chain(skills.iter().map(|(n, _)| n.clone()))
            .collect();
    }
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    st.set_skill_names(strings(labels));
    st.set_skill_index(0);
    if visible {
        let text = if skills.is_empty() {
            "Nenhuma skill cadastrada no daemon.".to_string()
        } else {
            let mut lines = vec![format!("{} skill(s) disponíveis:", skills.len())];
            for (name, desc) in &skills {
                lines.push(if desc.is_empty() {
                    format!("- {name}")
                } else {
                    format!("- {name} — {desc}")
                });
            }
            lines.join("\n")
        };
        let ts = String::new();
        ctx.chat
            .borrow_mut()
            .msgs
            .push(ChatMsg::new("notice", text, &ts));
        sync_all(ctx);
    }
}

/// Aviso visível quando modelo/esforço fogem do padrão: ficam só na
/// interface, porque `session.send` hoje aceita apenas `profile`
/// (ver `submit`). Não fingimos que o daemon recebeu a escolha.
fn sync_selection_note(ctx: &Ctx) {
    let m = ctx.chat.borrow();
    let note = if m.picked_model > 0 || m.picked_effort > 0 {
        "Modelo/esforço escolhidos ficam guardados nesta janela: o daemon ainda não aceita esses campos por turno (session.send só aceita o perfil)."
    } else {
        ""
    };
    ctx.ui()
        .global::<ChatState>()
        .set_selection_note(note.into());
}

/// Abre uma sessão pelo id (usado também pela tela de Sessões).
pub fn open_session(ctx: &Ctx, id: &str) {
    ctx.call(
        "chat:loaded",
        methods::SESSION_GET,
        json!({"session_id": id}),
    );
}

pub fn on_connected(ctx: &Ctx) {
    ctx.call("chat:sessions", methods::SESSION_LIST, json!({}));
    // Modelos configurados dos provedores, para o seletor do compositor.
    ctx.call("chat:providers", methods::PROVIDER_LIST, json!({}));
    // Skills conhecidas, para o seletor "@skill:" (falha silenciosa: o
    // daemon deste base ainda não expõe skills.list).
    ctx.call("chat:skills_prefetch", SKILLS_LIST, json!({}));
}

/// Recarrega a lista de sessões (após criar/renomear em outra tela).
pub fn reload_sessions(ctx: &Ctx) {
    ctx.call("chat:sessions_only", methods::SESSION_LIST, json!({}));
}

// ------------------------------------------------------------------ actions --

pub fn send(ctx: &Ctx, text: &str) {
    let prompt = text.trim().to_string();
    if prompt.is_empty() || ctx.chat.borrow().busy {
        return;
    }
    // "/skills" é comando local da janela (como na CLI): lista as skills do
    // daemon na própria conversa, sem gastar um turno do modelo.
    if prompt.eq_ignore_ascii_case("/skills") {
        ctx.call("chat:skills", SKILLS_LIST, json!({}));
        ctx.ui().global::<ChatState>().set_draft("".into());
        return;
    }
    let sid = ctx.chat.borrow().session_id();
    match sid {
        Some(sid) => submit(ctx, &sid, &prompt),
        None => {
            ctx.chat.borrow_mut().pending_prompt = Some(prompt.clone());
            ctx.call(
                "chat:created",
                methods::SESSION_CREATE,
                json!({"title": fmt::short(&prompt, 48)}),
            );
        }
    }
    let ui = ctx.ui();
    ui.global::<ChatState>().set_draft("".into());
}

fn submit(ctx: &Ctx, sid: &str, prompt: &str) {
    let attachments: Vec<Value> = ctx
        .chat
        .borrow()
        .attachments
        .iter()
        .map(|(p, k)| json!({"kind": k, "path": p}))
        .collect();
    let mut params = json!({"session_id": sid, "prompt": prompt});
    if !attachments.is_empty() {
        params["attachments"] = Value::Array(attachments);
    }
    // O perfil é o único dos três seletores que o daemon aceita hoje
    // (session.send lê "profile": job|mcp|interactive). Modelo e esforço
    // continuam só guardados na janela (picked_model/picked_effort).
    match ctx.chat.borrow().picked_profile {
        1 => params["profile"] = json!("job"),
        2 => params["profile"] = json!("mcp"),
        _ => {}
    }
    {
        let mut m = ctx.chat.borrow_mut();
        m.busy = true;
        m.attachments.clear();
    }
    ctx.call("chat:sent", methods::SESSION_SEND, params);
    ctx.play(Sfx::Send);
    sync_attachments(ctx);
    sync_header(ctx);
}

fn cancel(ctx: &Ctx) {
    let (sid, run) = {
        let m = ctx.chat.borrow();
        (m.session_id(), m.run_id.clone())
    };
    let Some(sid) = sid else { return };
    let mut params = json!({"session_id": sid});
    if let Some(r) = run {
        params["run_id"] = json!(r);
    }
    ctx.call("chat:cancelled", methods::SESSION_CANCEL, params);
}

/// Clique num widget interativo: vira mensagem do usuário e trava o widget.
fn choose(ctx: &Ctx, mi: usize, si: usize, oi: usize) {
    let reply = {
        let m = ctx.chat.borrow();
        if m.busy || is_locked(&m, mi) {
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
    ctx.chat.borrow_mut().answered.insert(mi);
    sync_all(ctx);
    send(ctx, &reply);
}

// ---------------------------------------------------------------- replies --

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    match (action, result) {
        ("sessions", Ok(v)) | ("sessions_only", Ok(v)) => {
            let list: Vec<SessionInfo> = serde_json::from_value(v).unwrap_or_default();
            let first = list.first().map(|s| s.id.clone());
            let current = ctx.chat.borrow().session_id();
            ctx.chat.borrow_mut().sessions = list;
            sync_header(ctx);
            if action == "sessions" && current.is_none() {
                if let Some(id) = first {
                    open_session(ctx, &id);
                }
            }
        }
        ("loaded", Ok(v)) => {
            let Ok(session) = serde_json::from_value::<SessionInfo>(v["session"].clone()) else {
                return;
            };
            let turns: Vec<TurnInfo> =
                serde_json::from_value(v["turns"].clone()).unwrap_or_default();
            {
                let mut m = ctx.chat.borrow_mut();
                m.msgs = turns
                    .iter()
                    .map(|t| ChatMsg::new(&t.role, t.content.clone(), &t.created_at))
                    .collect();
                // Histórico: widgets seguidos de mais conversa já foram respondidos.
                m.answered.clear();
                m.charts.clear();
                m.busy = false;
                m.run_id = None;
                m.tokens_in = 0;
                m.tokens_out = 0;
                if !m.sessions.iter().any(|s| s.id == session.id) {
                    m.sessions.insert(0, session.clone());
                }
                m.session = Some(session);
            }
            ctx.ui().global::<ChatState>().set_error("".into());
            sync_header(ctx);
            sync_all(ctx);
        }
        ("created", Ok(v)) => {
            let Ok(session) = serde_json::from_value::<SessionInfo>(v) else {
                return;
            };
            let pending = {
                let mut m = ctx.chat.borrow_mut();
                m.sessions.insert(0, session.clone());
                m.session = Some(session.clone());
                m.msgs.clear();
                m.answered.clear();
                m.charts.clear();
                m.busy = false;
                m.run_id = None;
                m.pending_prompt.take()
            };
            sync_header(ctx);
            sync_all(ctx);
            if let Some(p) = pending {
                submit(ctx, &session.id, &p);
            }
        }
        ("providers", Ok(v)) => {
            // provider.list: [{name, model (configurado), ..}]. Sem modelo
            // configurado, o provedor não entra: não há o que escolher.
            let mut labels = vec!["Padrão (roteamento)".to_string()];
            let mut values = vec![String::new()];
            if let Some(items) = v.as_array() {
                for item in items {
                    let model = item["model"].as_str().unwrap_or("").trim();
                    if model.is_empty() {
                        continue;
                    }
                    let name = item["name"].as_str().unwrap_or("").trim();
                    labels.push(if name.is_empty() {
                        model.to_string()
                    } else {
                        format!("{name} · {model}")
                    });
                    values.push(model.to_string());
                }
            }
            let mut m = ctx.chat.borrow_mut();
            if m.picked_model >= labels.len() {
                m.picked_model = 0;
            }
            m.model_values = values;
            drop(m);
            let ui = ctx.ui();
            let st = ui.global::<ChatState>();
            st.set_model_options(strings(labels));
            st.set_model_index(ctx.chat.borrow().picked_model as i32);
            sync_selection_note(ctx);
        }
        ("skills", Ok(v)) => show_skills(ctx, &v, true),
        ("skills_prefetch", Ok(v)) => show_skills(ctx, &v, false),
        ("skills", Err(e)) => {
            // Daemon sem o método (este base): aviso visível, sem turno gasto.
            ctx.chat.borrow_mut().msgs.push(ChatMsg::new(
                "notice",
                format!("Não foi possível listar as skills: {e}"),
                "",
            ));
            sync_all(ctx);
        }
        ("skills_prefetch", Err(_)) => {}
        ("sent", Ok(v)) => {
            if let Some(r) = v["run_id"].as_str() {
                ctx.chat.borrow_mut().run_id = Some(r.to_string());
            }
        }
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
        (_, Err(e)) => {
            if action == "sent" || action == "created" {
                let mut m = ctx.chat.borrow_mut();
                m.busy = false;
                m.pending_prompt = None;
            }
            ctx.ui()
                .global::<ChatState>()
                .set_error(error_text(action, &e).into());
            ctx.play(Sfx::Error);
            sync_header(ctx);
        }
        _ => {}
    }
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
    let current = ctx.chat.borrow().session_id();
    if current.as_deref() != Some(ev.session_id.as_str()) {
        return;
    }
    let p = &ev.payload;
    let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
    match ev.kind.as_str() {
        "run.started" => {
            {
                let mut m = ctx.chat.borrow_mut();
                m.busy = true;
                m.run_id = Some(s("run_id"));
                let prompt = s("prompt");
                if !prompt.is_empty() {
                    m.msgs.push(ChatMsg::new("user", prompt, &ev.ts));
                }
            }
            sync_all(ctx);
            sync_header(ctx);
        }
        "text.delta" => {
            let appended = {
                let mut m = ctx.chat.borrow_mut();
                m.busy = true;
                match m.msgs.last_mut() {
                    Some(last) if last.role == "assistant" && last.streaming => {
                        last.text.push_str(&s("text"));
                        true
                    }
                    _ => {
                        let mut msg = ChatMsg::new("assistant", s("text"), &ev.ts);
                        msg.streaming = true;
                        m.msgs.push(msg);
                        false
                    }
                }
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
            ctx.ui()
                .global::<AppState>()
                .set_model_label(format!("{} · {}", s("provider"), s("model")).into());
        }
        "routing.decided" => {
            ctx.ui()
                .global::<ChatState>()
                .set_route_label(format!("rota: {}", s("route")).into());
        }
        "usage" => {
            {
                let mut m = ctx.chat.borrow_mut();
                m.tokens_in += p["input"].as_u64().unwrap_or(0);
                m.tokens_out += p["output"].as_u64().unwrap_or(0);
            }
            sync_header(ctx);
        }
        "run.cancelling" => push(ctx, "notice", "Cancelando a execução…".to_string(), &ev.ts),
        "run.finished" => {
            {
                let mut m = ctx.chat.borrow_mut();
                m.busy = false;
                m.run_id = None;
                let text = s("text");
                match m.msgs.last_mut() {
                    Some(last) if last.role == "assistant" && last.streaming => {
                        last.streaming = false;
                        if !text.is_empty() {
                            last.text = text;
                        }
                    }
                    _ if !text.is_empty() => m.msgs.push(ChatMsg::new("assistant", text, &ev.ts)),
                    _ => {}
                }
            }
            ctx.play(Sfx::Done);
            sync_all(ctx);
            sync_header(ctx);
        }
        "run.error" => {
            {
                let mut m = ctx.chat.borrow_mut();
                m.busy = false;
                m.run_id = None;
                if let Some(last) = m.msgs.last_mut() {
                    last.streaming = false;
                }
                m.msgs.push(ChatMsg::new(
                    "error",
                    format!("Erro: {}", s("error")),
                    &ev.ts,
                ));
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

fn row(m: &mut Model, mi: usize, dark: bool) -> Msg {
    let locked = is_locked(m, mi);
    let msg = m.msgs[mi].clone();
    let segs = render_segments(&msg, mi, dark, &mut m.charts);
    Msg {
        role: msg.role.clone().into(),
        who: who(&msg.role).into(),
        time: msg.time.clone().into(),
        segs: ModelRc::new(VecModel::from(segs)),
        streaming: msg.streaming,
        locked,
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

fn sync_header(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ChatState>();
    let m = ctx.chat.borrow();
    st.set_busy(m.busy);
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
            st.set_session_title("Nova conversa".into());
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

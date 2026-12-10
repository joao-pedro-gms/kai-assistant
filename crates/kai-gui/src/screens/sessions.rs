//! Sessões: lista com filtro local (session.list), detalhes (session.get),
//! renomear (session.rename), criar (session.create) e abrir na Conversa.
//! O protocolo não tem exclusão de sessão nem listagem de runs; a tela não
//! inventa esses métodos.

use super::Reply;
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{SessionActionRow, SessionApprovalRow, SessionRow, SessionTurnRow, SessionsState};
use crate::{with, Ctx};
use kai_protocol::{methods, ActionInfo, ApprovalInfo, SessionInfo, TurnInfo};
use serde_json::json;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local! {
    // Lista completa vinda do daemon; o filtro trabalha sobre ela sem rede.
    static ALL: RefCell<Vec<SessionInfo>> = const { RefCell::new(Vec::new()) };
    static DETAIL_REQUEST: Cell<u64> = const { Cell::new(0) };
    static LIST_REQUEST: Cell<u64> = const { Cell::new(0) };
    // Linha que abriu os detalhes, para o foco voltar a ela ao fechar.
    static DETAIL_ROW: Cell<i32> = const { Cell::new(-1) };
}

fn advance(request: &Cell<u64>) -> u64 {
    let generation = request.get().wrapping_add(1);
    request.set(generation);
    generation
}

pub fn wire(ctx: &Rc<Ctx>) {
    ALL.with(|all| all.borrow_mut().clear());
    let ui = ctx.ui();
    let st = ui.global::<SessionsState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, refresh));
    let w = ctx.weak();
    st.on_search(move |_| with(&w, apply_filter));
    let w = ctx.weak();
    st.on_open(move |id| with(&w, |c| open_in_chat(c, id.as_str())));
    let w = ctx.weak();
    st.on_details(move |id| with(&w, |c| details(c, id.as_str())));
    let w = ctx.weak();
    st.on_close_details(move || with(&w, close_details));
    let w = ctx.weak();
    st.on_rename(move || with(&w, rename));
    let w = ctx.weak();
    st.on_create(move || with(&w, create));
    let w = ctx.weak();
    st.on_open_approvals(move || with(&w, |c| c.navigate("approvals")));
}

pub fn on_enter(ctx: &Ctx) {
    refresh(ctx);
    let id = ctx.ui().global::<SessionsState>().get_selected_id();
    if !id.is_empty() {
        load_details(ctx, id.as_str());
    }
}

fn refresh(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<SessionsState>();
    st.set_loading(true);
    st.set_error("".into());
    let request = LIST_REQUEST.with(advance);
    ctx.call(
        &format!("sessions:list:{request}"),
        methods::SESSION_LIST,
        json!({}),
    );
}

fn open_in_chat(ctx: &Ctx, id: &str) {
    if id.is_empty() {
        return;
    }
    super::chat::open_session(ctx, id);
    ctx.navigate("chat");
}

fn details(ctx: &Ctx, id: &str) {
    let ui = ctx.ui();
    let st = ui.global::<SessionsState>();
    if st.get_selected_id() != id {
        // Limpa o painel antes de chegar a resposta (não mostra dados de outra sessão).
        clear_details(&st);
        st.set_rename_text("".into());
    }
    st.set_error("".into());
    let row = st
        .get_items()
        .iter()
        .position(|row| row.id == id)
        .map(|i| i as i32)
        .unwrap_or(-1);
    DETAIL_ROW.with(|cell| cell.set(row));
    st.set_selected_id(id.into());
    load_details(ctx, id);
}

fn load_details(ctx: &Ctx, id: &str) {
    ctx.ui().global::<SessionsState>().set_detail_loading(true);
    let request = DETAIL_REQUEST.with(advance);
    ctx.call(
        &format!("sessions:detail:{request}"),
        methods::SESSION_GET,
        json!({"session_id": id}),
    );
}

fn close_details(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<SessionsState>();
    DETAIL_REQUEST.with(advance);
    st.set_selected_id("".into());
    st.set_rename_text("".into());
    st.set_detail_loading(false);
    st.set_error("".into());
    clear_details(&st);
    let row = DETAIL_ROW.with(Cell::get);
    if row >= 0 {
        st.set_focus_row(row);
        st.set_focus_token(st.get_focus_token().wrapping_add(1));
    }
}

fn clear_details(st: &SessionsState) {
    st.set_detail_title("".into());
    st.set_detail_cwd("".into());
    st.set_detail_profile("".into());
    st.set_detail_controller("".into());
    st.set_detail_created("".into());
    st.set_detail_updated("".into());
    st.set_turns(ModelRc::default());
    st.set_approvals(ModelRc::default());
    st.set_actions(ModelRc::default());
}

fn rename(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<SessionsState>();
    let id = st.get_selected_id().to_string();
    let title = st.get_rename_text().trim().to_string();
    if id.is_empty() {
        return;
    }
    if title.is_empty() {
        st.set_error("Digite o novo título antes de renomear.".into());
        return;
    }
    st.set_error("".into());
    let request = DETAIL_REQUEST.with(Cell::get);
    ctx.call(
        &format!("sessions:renamed:{request}"),
        methods::SESSION_RENAME,
        json!({"session_id": id, "title": title}),
    );
}

fn create(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<SessionsState>();
    let title = st.get_new_title().trim().to_string();
    st.set_error("".into());
    // Sem título, o daemon usa o padrão dele ("nova sessão").
    let params = if title.is_empty() {
        json!({})
    } else {
        json!({"title": title})
    };
    ctx.call("sessions:created", methods::SESSION_CREATE, params);
}

/// Aplica o filtro local à lista guardada (título, pasta ou id).
fn apply_filter(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<SessionsState>();
    let q = st.get_query().trim().to_lowercase();
    let rows: Vec<SessionRow> = ALL.with(|all| {
        let all = all.borrow();
        st.set_total(all.len() as i32);
        all.iter()
            .filter(|s| {
                q.is_empty()
                    || s.title.to_lowercase().contains(&q)
                    || s.cwd.to_lowercase().contains(&q)
                    || s.id.to_lowercase().contains(&q)
            })
            .map(session_row)
            .collect()
    });
    st.set_items(ModelRc::new(VecModel::from(rows)));
}

fn session_row(s: &SessionInfo) -> SessionRow {
    let turns = match s.turn_count {
        1 => "1 turno".to_string(),
        n => format!("{n} turnos"),
    };
    let when = if s.updated_at.is_empty() {
        String::new()
    } else {
        format!(" · atualizada {}", fmt::day_time(&s.updated_at))
    };
    SessionRow {
        id: s.id.clone().into(),
        title: s.title.clone().into(),
        meta: format!("{turns}{when}").into(),
        cwd: s.cwd.clone().into(),
        profile: s.profile.clone().into(),
    }
}

fn who(role: &str) -> String {
    match role {
        "user" => "Você".into(),
        "assistant" => "kAI".into(),
        other => other.to_string(),
    }
}

fn show_details(st: &SessionsState, v: &serde_json::Value) {
    let Ok(s) = serde_json::from_value::<SessionInfo>(v["session"].clone()) else {
        return;
    };
    // Resposta atrasada de outra sessão: ignora.
    if st.get_selected_id() != s.id.as_str() {
        return;
    }
    st.set_detail_title(s.title.clone().into());
    st.set_detail_cwd(s.cwd.into());
    st.set_detail_profile(s.profile.into());
    st.set_detail_controller(s.controller.into());
    st.set_detail_created(fmt::day_time(&s.created_at).into());
    st.set_detail_updated(fmt::day_time(&s.updated_at).into());

    let turns: Vec<TurnInfo> = serde_json::from_value(v["turns"].clone()).unwrap_or_default();
    let turns: Vec<SessionTurnRow> = turns
        .iter()
        .map(|t| SessionTurnRow {
            who: who(&t.role).into(),
            time: fmt::day_time(&t.created_at).into(),
            text: fmt::short(&t.content, 600).into(),
            mine: t.role == "user",
        })
        .collect();
    st.set_turns(ModelRc::new(VecModel::from(turns)));

    let approvals: Vec<ApprovalInfo> =
        serde_json::from_value(v["pending_approvals"].clone()).unwrap_or_default();
    let approvals: Vec<SessionApprovalRow> = approvals
        .iter()
        .filter(|a| a.state.is_empty() || a.state == "pending")
        .map(|a| SessionApprovalRow {
            tool: a.tool.clone().into(),
            summary: a.summary.clone().into(),
            time: fmt::day_time(&a.created_at).into(),
        })
        .collect();
    st.set_approvals(ModelRc::new(VecModel::from(approvals)));

    let actions: Vec<ActionInfo> =
        serde_json::from_value(v["recent_actions"].clone()).unwrap_or_default();
    let actions: Vec<SessionActionRow> = actions
        .iter()
        .map(|a| {
            let mut meta = vec![];
            if !a.decision.is_empty() {
                meta.push(a.decision.clone());
            }
            if !a.status.is_empty() {
                meta.push(a.status.clone());
            }
            if !a.run_id.is_empty() {
                meta.push(format!("run {}", fmt::short(&a.run_id, 12)));
            }
            meta.push(fmt::day_time(&a.created_at));
            SessionActionRow {
                tool: a.tool.clone().into(),
                summary: a.summary.clone().into(),
                meta: meta.join(" · ").into(),
                allowed: !matches!(a.decision.as_str(), "deny" | "denied" | "block" | "blocked"),
            }
        })
        .collect();
    st.set_actions(ModelRc::new(VecModel::from(actions)));
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<SessionsState>();
    let (action, generation) = action
        .split_once(':')
        .map_or((action, None), |(action, generation)| {
            (action, generation.parse::<u64>().ok())
        });
    let current_detail = generation == Some(DETAIL_REQUEST.with(Cell::get));
    match action {
        "list" if generation != Some(LIST_REQUEST.with(Cell::get)) => return,
        "detail" if !current_detail => return,
        "renamed" if !current_detail => {
            if result.is_ok() {
                refresh(ctx);
                super::chat::reload_sessions(ctx);
            }
            return;
        }
        _ => {}
    }
    match (action, result) {
        ("list", Ok(v)) => {
            st.set_loading(false);
            let list: Vec<SessionInfo> = serde_json::from_value(v).unwrap_or_default();
            ALL.with(|all| *all.borrow_mut() = list);
            apply_filter(ctx);
        }
        ("detail", Ok(v)) => {
            st.set_detail_loading(false);
            show_details(&st, &v);
        }
        ("renamed", Ok(_)) => {
            st.set_rename_text("".into());
            ctx.toast("success", "Sessão renomeada.");
            refresh(ctx);
            let id = st.get_selected_id();
            if !id.is_empty() {
                load_details(ctx, id.as_str());
            }
            super::chat::reload_sessions(ctx);
        }
        ("created", Ok(v)) => {
            st.set_new_title("".into());
            ctx.toast("success", "Sessão criada.");
            refresh(ctx);
            super::chat::reload_sessions(ctx);
            if let Some(id) = v["id"].as_str() {
                details(ctx, id);
            }
        }
        (_, Err(e)) => {
            if action == "list" {
                st.set_loading(false);
            }
            if action == "detail" {
                st.set_detail_loading(false);
            }
            let what = match action {
                "list" => "listar as sessões",
                "detail" => "carregar os detalhes",
                "renamed" => "renomear a sessão",
                "created" => "criar a sessão",
                _ => "concluir",
            };
            st.set_error(format!("Não foi possível {what}: {e}").into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}

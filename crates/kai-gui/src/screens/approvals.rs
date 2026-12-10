//! Aprovações: o único lugar da GUI que decide uma Ação (spec 5.4). Widgets do
//! modelo nunca chegam aqui.

use super::Reply;
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{AppState, ApprovalRow, ApprovalsState};
use crate::{with, Ctx};
use kai_protocol::{methods, ApprovalInfo, EventEnvelope};
use serde_json::json;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local! {
    static REFRESH_QUEUED: Cell<bool> = const { Cell::new(false) };
    // Pedidos cujo ACK de decisão já chegou: a lista não deve reabilitá-los por uma leitura atrasada.
    static ACKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn wire(ctx: &Rc<Ctx>) {
    REFRESH_QUEUED.set(false);
    ACKED.with(|a| a.borrow_mut().clear());
    let ui = ctx.ui();
    let st = ui.global::<ApprovalsState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, refresh));
    let w = ctx.weak();
    st.on_decide(move |id, decision, scope| {
        with(&w, |c| {
            decide(c, id.as_str(), decision.as_str(), scope.as_str())
        })
    });
}

pub fn refresh(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ApprovalsState>();
    if st.get_loading() {
        REFRESH_QUEUED.set(true);
        return;
    }
    st.set_loading(true);
    st.set_list_error("".into());
    ctx.call("approvals:list", methods::APPROVAL_LIST, json!({}));
}

fn decide(ctx: &Ctx, id: &str, decision: &str, scope: &str) {
    if !matches!(
        (decision, scope),
        ("approve", "once" | "session") | ("deny", "once")
    ) {
        return;
    }
    let ui = ctx.ui();
    let st = ui.global::<ApprovalsState>();
    let items = st.get_items();
    let Some((index, mut row)) = items
        .iter()
        .enumerate()
        .find(|(_, row)| row.id.as_str() == id)
    else {
        return;
    };
    if row.sending {
        return;
    }
    row.sending = true;
    items.set_row_data(index, row);
    st.set_error("".into());
    ctx.call(
        &format!("approvals:decided:{id}"),
        methods::APPROVAL_DECIDE,
        json!({"approval_id": id, "decision": decision, "scope": scope}),
    );
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<ApprovalsState>();
    if let Some(id) = action.strip_prefix("decided:") {
        let items = st.get_items();
        match result {
            Ok(_) => {
                ACKED.with(|a| a.borrow_mut().push(id.to_string()));
                st.set_error("".into());
                let rows: Vec<ApprovalRow> =
                    items.iter().filter(|row| row.id.as_str() != id).collect();
                ui.global::<AppState>()
                    .set_pending_approvals(rows.len() as i32);
                st.set_items(ModelRc::new(VecModel::from(rows)));
            }
            Err(e) => {
                if let Some((index, mut row)) = items
                    .iter()
                    .enumerate()
                    .find(|(_, row)| row.id.as_str() == id)
                {
                    row.sending = false;
                    items.set_row_data(index, row);
                }
                st.set_error(format!("Decisão {id} não confirmada: {e}. A lista será atualizada para verificar se o pedido continua pendente.").into());
                ctx.play(Sfx::Error);
            }
        }
        refresh(ctx);
        return;
    }
    if action != "list" {
        return;
    }
    st.set_loading(false);
    if REFRESH_QUEUED.replace(false) {
        // Um evento ou decisão posterior invalidou a fotografia em trânsito.
        refresh(ctx);
        return;
    }
    match result
        .and_then(|v| serde_json::from_value::<Vec<ApprovalInfo>>(v).map_err(|e| e.to_string()))
    {
        Ok(list) => {
            let pending: Vec<ApprovalInfo> = list
                .into_iter()
                .filter(|a| {
                    a.state == "pending"
                        && !ACKED.with(|acked| acked.borrow().iter().any(|id| id == &a.id))
                })
                .collect();
            ui.global::<AppState>()
                .set_pending_approvals(pending.len() as i32);
            let previous = st.get_items();
            let mut rows: Vec<ApprovalRow> = pending
                .iter()
                .map(|a| ApprovalRow {
                    id: a.id.clone().into(),
                    tool: a.tool.clone().into(),
                    summary: a.summary.clone().into(),
                    session: fmt::short(&a.session_id, 18).into(),
                    created: fmt::day_time(&a.created_at).into(),
                    sending: previous
                        .iter()
                        .any(|row| row.id.as_str() == a.id.as_str() && row.sending),
                })
                .collect();
            // Uma atualização pode chegar antes do ACK da decisão.
            rows.extend(previous.iter().filter(|row| {
                row.sending && !pending.iter().any(|a| row.id.as_str() == a.id.as_str())
            }));
            st.set_items(ModelRc::new(VecModel::from(rows)));
        }
        Err(e) => {
            st.set_list_error(
                format!("Não foi possível buscar aprovações: {e}. Tente atualizar.").into(),
            );
            ctx.play(Sfx::Error);
        }
    }
}

pub fn on_event(ctx: &Ctx, ev: &EventEnvelope) {
    match ev.kind.as_str() {
        "approval.requested" => {
            ctx.play(Sfx::Approval);
            refresh(ctx);
        }
        "tool.decision" | "run.finished" | "run.error"
            if ctx.ui().global::<AppState>().get_pending_approvals() > 0 =>
        {
            refresh(ctx);
        }
        _ => {}
    }
}

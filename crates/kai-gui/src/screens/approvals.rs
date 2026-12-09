//! Aprovações: o único lugar da GUI que decide uma Ação (spec 5.4). Widgets do
//! modelo nunca chegam aqui.

use super::Reply;
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{AppState, ApprovalRow, ApprovalsState};
use crate::{with, Ctx};
use kai_protocol::{methods, ApprovalInfo, EventEnvelope};
use serde_json::json;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;

pub fn wire(ctx: &Rc<Ctx>) {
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
    ctx.ui().global::<ApprovalsState>().set_loading(true);
    ctx.call("approvals:list", methods::APPROVAL_LIST, json!({}));
}

fn decide(ctx: &Ctx, id: &str, decision: &str, scope: &str) {
    // Valores fechados: qualquer outra coisa vira "negar uma vez" (falha fechada).
    let decision = if decision == "approve" {
        "approve"
    } else {
        "deny"
    };
    let scope = match scope {
        "session" | "always" => scope,
        _ => "once",
    };
    ctx.ui().global::<ApprovalsState>().set_error("".into());
    ctx.call(
        "approvals:decided",
        methods::APPROVAL_DECIDE,
        json!({"approval_id": id, "decision": decision, "scope": scope}),
    );
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<ApprovalsState>();
    match (action, result) {
        ("list", Ok(v)) => {
            st.set_loading(false);
            let list: Vec<ApprovalInfo> = serde_json::from_value(v).unwrap_or_default();
            let pending: Vec<ApprovalInfo> =
                list.into_iter().filter(|a| a.state == "pending").collect();
            ui.global::<AppState>()
                .set_pending_approvals(pending.len() as i32);
            let rows: Vec<ApprovalRow> = pending
                .iter()
                .map(|a| ApprovalRow {
                    id: a.id.clone().into(),
                    tool: a.tool.clone().into(),
                    summary: a.summary.clone().into(),
                    session: fmt::short(&a.session_id, 12).into(),
                    created: fmt::day_time(&a.created_at).into(),
                })
                .collect();
            st.set_items(ModelRc::new(VecModel::from(rows)));
        }
        ("decided", Ok(_)) => {
            st.set_error("".into());
            refresh(ctx);
        }
        (_, Err(e)) => {
            st.set_loading(false);
            st.set_error(format!("Não foi possível concluir: {e}").into());
            ctx.play(Sfx::Error);
            if action == "decided" {
                refresh(ctx);
            }
        }
        _ => {}
    }
}

pub fn on_event(ctx: &Ctx, ev: &EventEnvelope) {
    match ev.kind.as_str() {
        "approval.requested" => {
            ctx.play(Sfx::Approval);
            refresh(ctx);
        }
        "tool.decision" | "run.finished" | "run.error" => {
            if ctx.ui().global::<AppState>().get_pending_approvals() > 0 {
                refresh(ctx);
            }
        }
        _ => {}
    }
}

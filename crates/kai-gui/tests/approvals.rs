//! Aprovações: decidir chama approval.decide com o escopo certo e atualiza a lista.

mod common;
use common::{daemon_with_session, press, H};
use kai_gui::ui::{AppState, ApprovalsState};
use serde_json::json;
use slint::{ComponentHandle, Model};
use std::cell::Cell;
use std::rc::Rc;

fn pending_daemon(
    decided: Rc<Cell<bool>>,
) -> impl Fn(&kai_gui::backend::Call) -> Result<serde_json::Value, String> {
    move |c| {
        Ok(match c.method.as_str() {
            "approval.list" if !decided.get() => json!([{"id": "a1", "action_id": "x",
                "session_id": "s1", "tool": "shell.exec", "summary": "git push origin main",
                "state": "pending", "created_at": "2026-12-09T10:00:00Z"}]),
            "approval.list" => json!([]),
            "approval.decide" => {
                decided.set(true);
                json!({"ok": true})
            }
            _ => daemon_with_session()(c)?,
        })
    }
}

#[test]
fn each_decision_button_sends_its_scope() {
    for (label, decision, scope) in [
        ("Permitir uma vez", "approve", "once"),
        ("Permitir nesta sessão", "approve", "session"),
        ("Negar", "deny", "once"),
    ] {
        let h = H::new();
        h.fake
            .respond_with(pending_daemon(Rc::new(Cell::new(false))));
        h.connect();
        h.ui.global::<AppState>().set_screen("approvals".into());
        let items = h.ui.global::<ApprovalsState>().get_items();
        assert_eq!(items.row_count(), 1);
        assert_eq!(items.row_data(0).unwrap().summary, "git push origin main");
        press(&h.ui, label);
        h.settle();
        let call = h.fake.last("approval.decide").expect(label);
        assert_eq!(call.params["approval_id"], "a1");
        assert_eq!(call.params["decision"], decision, "{label}");
        assert_eq!(call.params["scope"], scope, "{label}");
        assert_eq!(h.ui.global::<ApprovalsState>().get_items().row_count(), 0);
        assert_eq!(h.ui.global::<AppState>().get_pending_approvals(), 0);
    }
}

/// O daemon só lembra regras de permissão: um "Negar sempre" prometeria o que não faz.
#[test]
fn no_button_promises_a_permanent_denial() {
    let h = H::new();
    h.fake
        .respond_with(pending_daemon(Rc::new(Cell::new(false))));
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    assert!(!common::exists(&h.ui, "Negar sempre"));
}

#[test]
fn refresh_button_lists_again() {
    let h = H::new();
    h.fake
        .respond_with(pending_daemon(Rc::new(Cell::new(false))));
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(h.fake.methods(), vec!["approval.list"]);
}

#[test]
fn decide_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "approval.decide" => Err("aprovação expirou".into()),
        "approval.list" => Ok(json!([{"id": "a1", "action_id": "x", "session_id": "s1",
            "tool": "fs.write", "summary": "escrever a.txt", "state": "pending", "created_at": ""}])),
        _ => daemon_with_session()(c),
    });
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    press(&h.ui, "Permitir uma vez");
    h.settle();
    assert!(h
        .ui
        .global::<ApprovalsState>()
        .get_error()
        .contains("expirou"));
}

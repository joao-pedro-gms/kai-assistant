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
        ("Permitir uma vez o pedido a1", "approve", "once"),
        ("Permitir nesta sessão o pedido a1", "approve", "session"),
        ("Negar o pedido a1", "deny", "once"),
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
    press(&h.ui, "Permitir uma vez o pedido a1");
    h.settle();
    assert!(h
        .ui
        .global::<ApprovalsState>()
        .get_error()
        .contains("expirou"));
}

#[test]
fn pending_state_is_not_reported_as_no_approvals() {
    let h = H::new();
    h.fake
        .respond_with(pending_daemon(Rc::new(Cell::new(false))));
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    h.settle();
    h.ui.global::<ApprovalsState>().invoke_refresh();
    assert!(h.ui.global::<ApprovalsState>().get_loading());
    assert!(!common::exists(&h.ui, "Nenhuma aprovação pendente"));
    h.settle();
    assert!(!h.ui.global::<ApprovalsState>().get_loading());
}

#[test]
fn a_pending_decision_blocks_a_second_one_until_its_ack() {
    let h = H::new();
    h.fake
        .respond_with(pending_daemon(Rc::new(Cell::new(false))));
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    let st = h.ui.global::<ApprovalsState>();
    st.invoke_decide("a1".into(), "approve".into(), "once".into());
    st.invoke_decide("a1".into(), "approve".into(), "once".into());
    assert!(st.get_items().row_data(0).unwrap().sending);
    h.settle();
    assert_eq!(
        h.fake
            .methods()
            .iter()
            .filter(|m| *m == "approval.decide")
            .count(),
        1
    );
    assert_eq!(st.get_items().row_count(), 0);
}

#[test]
fn refused_decision_restores_the_item_for_another_try() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "approval.decide" => Err("sessão ocupada".into()),
        _ => pending_daemon(Rc::new(Cell::new(false)))(c),
    });
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    let st = h.ui.global::<ApprovalsState>();
    st.invoke_decide("a1".into(), "approve".into(), "once".into());
    h.settle();
    assert!(st.get_error().contains("sessão ocupada"));
    let item = st.get_items().row_data(0).unwrap();
    assert!(!item.sending, "a opção volta a aceitar uma decisão");
    assert!(h.played().contains(&kai_gui::sound::Sfx::Error));
}

#[test]
fn unknown_scope_never_reaches_the_daemon() {
    let h = H::new();
    h.fake
        .respond_with(pending_daemon(Rc::new(Cell::new(false))));
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    h.fake.clear();
    let st = h.ui.global::<ApprovalsState>();
    st.invoke_decide("a1".into(), "approve".into(), "forever".into());
    h.settle();
    assert!(h.fake.last("approval.decide").is_none());
}

#[test]
fn list_error_is_distinct_from_an_empty_list() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "approval.list" => Err("socket caiu".into()),
        _ => daemon_with_session()(c),
    });
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    h.settle();
    let st = h.ui.global::<ApprovalsState>();
    assert!(st.get_list_error().contains("socket caiu"));
    assert!(!common::exists(&h.ui, "Nenhuma aprovação pendente"));
}

#[test]
fn two_pending_requests_are_distinguishable_by_target_and_session() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "approval.list" => Ok(json!([
            {"id": "a1", "action_id": "x1", "session_id": "sessao-alfa", "tool": "shell.exec",
             "summary": "ls /tmp/a", "state": "pending", "created_at": "2026-12-09T10:00:00Z"},
            {"id": "a2", "action_id": "x2", "session_id": "sessao-beta", "tool": "shell.exec",
             "summary": "ls /tmp/b", "state": "pending", "created_at": "2026-12-09T10:01:00Z"}
        ])),
        _ => daemon_with_session()(c),
    });
    h.connect();
    h.ui.global::<AppState>().set_screen("approvals".into());
    h.settle();
    assert!(common::exists(
        &h.ui,
        "Aprovação: shell.exec, sessão sessao-alfa, pedido a1: ls /tmp/a"
    ));
    assert!(common::exists(
        &h.ui,
        "Aprovação: shell.exec, sessão sessao-beta, pedido a2: ls /tmp/b"
    ));
    assert!(common::exists(&h.ui, "Negar o pedido a1"));
    assert!(common::exists(&h.ui, "Permitir uma vez o pedido a2"));
}

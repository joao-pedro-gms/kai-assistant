//! Sessões: listar, filtrar localmente, abrir na Conversa, ver detalhes,
//! renomear e criar — cada controle chama o método certo do daemon.

mod common;
use common::{daemon_with_session, exists, press, type_into, H};
use kai_gui::backend::Call;
use kai_gui::ui::{AppState, SessionsState};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};

fn daemon(c: &Call) -> Result<Value, String> {
    Ok(match c.method.as_str() {
        "session.list" => json!([
            {"id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
             "created_at": "2026-12-09T09:00:00Z", "updated_at": "2026-12-09T09:30:00Z", "turn_count": 4},
            {"id": "s2", "title": "Relatório mensal", "cwd": "/w/rel", "profile": "job",
             "created_at": "2026-12-08T09:00:00Z", "updated_at": "2026-12-08T10:00:00Z", "turn_count": 0}
        ]),
        "session.get" => json!({
            "session": {"id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
                        "controller": "conn:9", "created_at": "2026-12-09T09:00:00Z",
                        "updated_at": "2026-12-09T09:30:00Z", "turn_count": 2},
            "turns": [{"role": "user", "content": "oi", "created_at": "2026-12-09T09:00:00Z"},
                      {"role": "assistant", "content": "olá!", "created_at": "2026-12-09T09:00:01Z"}],
            "pending_approvals": [{"id": "a1", "action_id": "x", "session_id": "s1", "tool": "shell.exec",
                                   "summary": "git push", "state": "pending", "created_at": "2026-12-09T09:10:00Z"}],
            "recent_actions": [{"id": "x", "run_id": "r1", "session_id": "s1", "tool": "fs.read",
                                "summary": "ler a.txt", "decision": "allow", "status": "done",
                                "created_at": "2026-12-09T09:05:00Z"}]
        }),
        "session.create" => {
            json!({"id": "s3", "title": "Pesquisa", "cwd": "/w", "profile": "interactive",
                                   "created_at": "", "updated_at": ""})
        }
        _ => daemon_with_session()(c)?,
    })
}

fn open() -> H {
    let h = H::new();
    h.fake.respond_with(daemon);
    h.connect();
    h.fake.clear();
    h.ctx.navigate("sessions");
    h.settle();
    h
}

fn titles(h: &H) -> Vec<String> {
    let items = h.ui.global::<SessionsState>().get_items();
    (0..items.row_count())
        .map(|i| items.row_data(i).unwrap().title.to_string())
        .collect()
}

#[test]
fn entering_lists_sessions() {
    let h = open();
    assert_eq!(h.fake.methods(), vec!["session.list"]);
    assert_eq!(titles(&h), vec!["Planejamento", "Relatório mensal"]);
    let first =
        h.ui.global::<SessionsState>()
            .get_items()
            .row_data(0)
            .unwrap();
    assert_eq!(first.id, "s1");
    assert!(first.meta.contains("4"), "{}", first.meta);
}

#[test]
fn filter_is_local_and_matches_title_or_cwd() {
    let h = open();
    h.fake.clear();
    type_into(&h.ui, "Filtrar sessões", "relat");
    assert_eq!(titles(&h), vec!["Relatório mensal"]);
    type_into(&h.ui, "Filtrar sessões", "/w/rel");
    assert_eq!(titles(&h), vec!["Relatório mensal"]);
    type_into(&h.ui, "Filtrar sessões", "nada disso");
    assert!(titles(&h).is_empty());
    assert!(exists(&h.ui, "Nenhuma sessão encontrada"));
    type_into(&h.ui, "Filtrar sessões", "");
    assert_eq!(titles(&h).len(), 2);
    assert!(
        h.fake.methods().is_empty(),
        "filtro não deve chamar o daemon"
    );
}

#[test]
fn refresh_lists_again() {
    let h = open();
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(h.fake.methods(), vec!["session.list"]);
}

#[test]
fn open_goes_to_chat_with_that_session() {
    let h = open();
    h.fake.clear();
    press(&h.ui, "Abrir conversa Relatório mensal");
    h.settle();
    let call = h.fake.last("session.get").unwrap();
    assert_eq!(call.params["session_id"], "s2");
    assert!(call.tag.starts_with("chat:loaded:"), "{}", call.tag);
    assert_eq!(h.ui.global::<AppState>().get_screen(), "chat");
}

#[test]
fn details_show_turns_approvals_and_actions() {
    let h = open();
    h.fake.clear();
    press(&h.ui, "Detalhes de Planejamento");
    h.settle();
    let call = h.fake.last("session.get").unwrap();
    assert_eq!(call.params["session_id"], "s1");
    let st = h.ui.global::<SessionsState>();
    assert_eq!(st.get_selected_id(), "s1");
    assert_eq!(st.get_detail_title(), "Planejamento");
    assert_eq!(st.get_turns().row_count(), 2);
    assert_eq!(st.get_turns().row_data(1).unwrap().text, "olá!");
    assert_eq!(st.get_approvals().row_count(), 1);
    assert_eq!(st.get_approvals().row_data(0).unwrap().tool, "shell.exec");
    assert_eq!(st.get_actions().row_count(), 1);
    assert!(st.get_actions().row_data(0).unwrap().meta.contains("r1"));
    assert!(exists(&h.ui, "Fechar detalhes"));
    press(&h.ui, "Fechar detalhes");
    assert_eq!(h.ui.global::<SessionsState>().get_selected_id(), "");
}

#[test]
fn details_open_in_chat_button() {
    let h = open();
    press(&h.ui, "Detalhes de Planejamento");
    h.settle();
    h.fake.clear();
    press(&h.ui, "Abrir na Conversa");
    h.settle();
    assert_eq!(
        h.fake.last("session.get").unwrap().params["session_id"],
        "s1"
    );
    assert_eq!(h.ui.global::<AppState>().get_screen(), "chat");
}

#[test]
fn details_pending_approvals_link_to_approvals() {
    let h = open();
    press(&h.ui, "Detalhes de Planejamento");
    h.settle();
    press(&h.ui, "Ver aprovações pendentes");
    h.settle();
    assert_eq!(h.ui.global::<AppState>().get_screen(), "approvals");
}

#[test]
fn rename_sends_title_and_reloads() {
    let h = open();
    press(&h.ui, "Detalhes de Planejamento");
    h.settle();
    h.fake.clear();
    type_into(&h.ui, "Novo título", "  Plano 2027 ");
    press(&h.ui, "Renomear");
    h.settle();
    let call = h.fake.last("session.rename").unwrap();
    assert_eq!(
        call.params,
        json!({"session_id": "s1", "title": "Plano 2027"})
    );
    let m = h.fake.methods();
    assert!(
        m.iter().filter(|x| *x == "session.list").count() >= 1,
        "{m:?}"
    );
    assert!(
        m.contains(&"session.get".to_string()),
        "detalhes recarregados: {m:?}"
    );
    assert_eq!(h.ui.global::<SessionsState>().get_rename_text(), "");
}

#[test]
fn rename_empty_is_refused_locally() {
    let h = open();
    press(&h.ui, "Detalhes de Planejamento");
    h.settle();
    h.fake.clear();
    type_into(&h.ui, "Novo título", "   ");
    press(&h.ui, "Renomear");
    h.settle();
    assert!(h.fake.last("session.rename").is_none());
    assert!(!h.ui.global::<SessionsState>().get_error().is_empty());
}

#[test]
fn rename_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "session.rename" => Err("sessão não encontrada".into()),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("sessions");
    h.settle();
    press(&h.ui, "Detalhes de Planejamento");
    h.settle();
    type_into(&h.ui, "Novo título", "X");
    press(&h.ui, "Renomear");
    h.settle();
    assert!(h
        .ui
        .global::<SessionsState>()
        .get_error()
        .contains("não encontrada"));
    assert!(h.played().contains(&kai_gui::sound::Sfx::Error));
}

#[test]
fn create_sends_title_and_selects_new_session() {
    let h = open();
    h.fake.clear();
    type_into(&h.ui, "Título da nova sessão", "Pesquisa");
    press(&h.ui, "Criar sessão");
    h.settle();
    let call = h.fake.last("session.create").unwrap();
    assert_eq!(call.params["title"], "Pesquisa");
    assert!(h.fake.methods().contains(&"session.list".to_string()));
    let st = h.ui.global::<SessionsState>();
    assert_eq!(st.get_new_title(), "");
    assert_eq!(st.get_selected_id(), "s3");
}

#[test]
fn create_without_title_uses_daemon_default() {
    let h = open();
    h.fake.clear();
    press(&h.ui, "Criar sessão");
    h.settle();
    let call = h.fake.last("session.create").unwrap();
    assert_eq!(call.params, json!({}));
}

#[test]
fn list_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "session.list" => Err("banco travado".into()),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("sessions");
    h.settle();
    assert!(h
        .ui
        .global::<SessionsState>()
        .get_error()
        .contains("banco travado"));
}

#[test]
fn narrow_window_details_replace_list() {
    let h = open();
    common::sized(&h.ui, 600.0);
    press(&h.ui, "Detalhes de Planejamento");
    h.settle();
    assert!(!exists(&h.ui, "Abrir conversa Relatório mensal"));
    press(&h.ui, "Fechar detalhes");
    assert!(exists(&h.ui, "Abrir conversa Relatório mensal"));
}

// --------------------------------------------------- UX04 (latência) / UX05 --

fn by_id(c: &Call) -> Result<Value, String> {
    Ok(match c.method.as_str() {
        "session.get" => {
            let id = c.params["session_id"].as_str().unwrap_or("s1");
            let title = if id == "s2" {
                "Relatório mensal"
            } else {
                "Planejamento"
            };
            json!({
                "session": {"id": id, "title": title, "cwd": "/w", "profile": "interactive",
                            "created_at": "", "updated_at": ""},
                "turns": [{"role": "user", "content": format!("turno de {id}"), "created_at": ""}],
                "pending_approvals": [], "recent_actions": []
            })
        }
        _ => daemon(c)?,
    })
}

#[test]
fn late_detail_reply_does_not_replace_the_current_selection() {
    let h = H::new();
    h.fake.respond_with(by_id);
    h.connect();
    h.ctx.navigate("sessions");
    h.settle();
    // A→B imediato: as duas respostas chegam em ordem, mas só B vale.
    press(&h.ui, "Detalhes de Planejamento");
    press(&h.ui, "Detalhes de Relatório mensal");
    h.settle();
    let st = h.ui.global::<SessionsState>();
    assert_eq!(st.get_selected_id(), "s2");
    assert_eq!(st.get_detail_title(), "Relatório mensal");
    assert_eq!(st.get_turns().row_count(), 1);
    assert!(st.get_turns().row_data(0).unwrap().text.contains("s2"));
}

#[test]
fn closing_details_invalidates_the_request_and_returns_focus_to_the_row() {
    let h = H::new();
    h.fake.respond_with(by_id);
    h.connect();
    h.ctx.navigate("sessions");
    h.settle();
    press(&h.ui, "Detalhes de Planejamento");
    h.settle();
    h.fake.clear();
    press(&h.ui, "Fechar detalhes");
    let st = h.ui.global::<SessionsState>();
    assert_eq!(st.get_selected_id(), "");
    assert_eq!(st.get_focus_row(), 0);
    assert_eq!(st.get_focus_token(), 1);
    // Resposta que chegou depois do fecho não reabre o painel.
    h.reply(
        "sessions:detail:1",
        Ok(json!({
            "session": {"id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
                        "created_at": "", "updated_at": ""},
            "turns": [], "pending_approvals": [], "recent_actions": []
        })),
    );
    let st = h.ui.global::<SessionsState>();
    assert_eq!(st.get_detail_title(), "");
    assert!(!st.get_detail_loading());
}

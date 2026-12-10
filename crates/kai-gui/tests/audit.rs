//! Auditoria: audit.list com limite, filtro por texto e tipo, paginação e
//! detalhe do registro.

mod common;
use common::{daemon_with_session, exists, press, type_into, H};
use kai_gui::sound::Sfx;
use kai_gui::ui::AuditState;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};

/// `n` registros alternando tipos; o 0 é um secret.set (sem valor, como o daemon grava).
fn records(n: usize) -> Value {
    let kinds = ["config.reload", "approve", "secret.set"];
    Value::Array(
        (0..n)
            .map(|i| {
                let kind = kinds[i % 3];
                let detail = if kind == "secret.set" {
                    json!({"name": format!("chave{i}")})
                } else {
                    json!({"path": format!("/c/{i}.yaml")})
                };
                json!({"ts": format!("2026-12-09T10:{:02}:00Z", i % 60), "actor": format!("client:{i}"),
                       "action_id": if kind == "approve" { format!("act{i}") } else { String::new() },
                       "decision": kind, "detail": detail})
            })
            .collect(),
    )
}

fn daemon(n: usize) -> impl Fn(&kai_gui::backend::Call) -> Result<Value, String> {
    move |c| match c.method.as_str() {
        "audit.list" => Ok(records(n)),
        _ => daemon_with_session()(c),
    }
}

fn open(h: &H) {
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 6000.0));
    h.ctx.navigate("audit");
    h.settle();
}

fn st(h: &H) -> AuditState<'_> {
    h.ui.global::<AuditState>()
}

#[test]
fn entering_lists_with_default_limit() {
    let h = H::new();
    h.fake.respond_with(daemon(5));
    h.connect();
    h.fake.clear();
    open(&h);
    assert_eq!(h.fake.methods(), vec!["audit.list"]);
    assert_eq!(
        h.fake.last("audit.list").unwrap().params,
        json!({"limit": 200})
    );
    let rows = st(&h).get_rows();
    assert_eq!(rows.row_count(), 5);
    let r0 = rows.row_data(0).unwrap();
    assert_eq!(r0.kind, "config.reload");
    assert_eq!(r0.actor, "client:0");
    assert_eq!(r0.ts, "09/12 10:00");
    assert!(r0.summary.contains("/c/0.yaml"));
    assert_eq!(
        st(&h).get_summary(),
        "5 registro(s) carregados (limite 200)"
    );
    let kinds: Vec<String> = st(&h).get_kinds().iter().map(|s| s.to_string()).collect();
    assert_eq!(
        kinds,
        vec!["Todos os tipos", "approve", "config.reload", "secret.set"]
    );
}

#[test]
fn refresh_uses_the_limit_field() {
    let h = H::new();
    h.fake.respond_with(daemon(3));
    h.connect();
    open(&h);
    type_into(&h.ui, "Limite (1–1000)", "50");
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(
        h.fake.last("audit.list").unwrap().params,
        json!({"limit": 50})
    );
}

#[test]
fn invalid_limit_blocks_the_call() {
    let h = H::new();
    h.fake.respond_with(daemon(3));
    h.connect();
    open(&h);
    st(&h).set_limit("5000".into());
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert!(h.fake.methods().is_empty());
    assert!(st(&h).get_error().contains("1 a 1000"));
    assert!(h.played().contains(&Sfx::Error));
}

#[test]
fn text_filter_narrows_the_list() {
    let h = H::new();
    h.fake.respond_with(daemon(6));
    h.connect();
    open(&h);
    type_into(&h.ui, "Filtrar por texto", "CLIENT:4");
    let rows = st(&h).get_rows();
    assert_eq!(rows.row_count(), 1, "filtro sem diferenciar maiúsculas");
    assert_eq!(rows.row_data(0).unwrap().actor, "client:4");
    assert_eq!(
        st(&h).get_summary(),
        "1 de 6 registro(s) carregados (limite 200)"
    );
    // Filtra também o detalhe.
    type_into(&h.ui, "Filtrar por texto", "chave5");
    assert_eq!(st(&h).get_rows().row_count(), 1);
    type_into(&h.ui, "Filtrar por texto", "nada disso");
    assert_eq!(st(&h).get_rows().row_count(), 0);
    assert!(exists(&h.ui, "Nada corresponde ao filtro."));
}

#[test]
fn kind_filter_keeps_only_that_decision() {
    let h = H::new();
    h.fake.respond_with(daemon(9));
    h.connect();
    open(&h);
    st(&h).set_kind("secret.set".into());
    st(&h).invoke_filter();
    let rows = st(&h).get_rows();
    assert_eq!(rows.row_count(), 3);
    assert!(rows.iter().all(|r| r.kind == "secret.set"));
    // Atualizar mantém o tipo escolhido.
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(st(&h).get_kind(), "secret.set");
    assert_eq!(st(&h).get_rows().row_count(), 3);
}

#[test]
fn pagination_moves_between_pages() {
    let h = H::new();
    h.fake.respond_with(daemon(120));
    h.connect();
    open(&h);
    assert_eq!(st(&h).get_pages(), 3);
    assert_eq!(st(&h).get_page(), 0);
    assert_eq!(st(&h).get_rows().row_count(), 50);
    press(&h.ui, "Próxima página");
    assert_eq!(st(&h).get_page(), 1);
    assert_eq!(st(&h).get_rows().row_data(0).unwrap().index, 50);
    press(&h.ui, "Próxima página");
    assert_eq!(st(&h).get_rows().row_count(), 20);
    // Na última página, "Próxima" fica desabilitado.
    press(&h.ui, "Próxima página");
    assert_eq!(st(&h).get_page(), 2);
    press(&h.ui, "Página anterior");
    assert_eq!(st(&h).get_page(), 1);
    // Filtrar volta para a primeira página.
    type_into(&h.ui, "Filtrar por texto", "client");
    assert_eq!(st(&h).get_page(), 0);
}

#[test]
fn selecting_a_record_shows_its_detail() {
    let h = H::new();
    h.fake.respond_with(daemon(3));
    h.connect();
    open(&h);
    assert!(!exists(&h.ui, "Detalhe em JSON"));
    press(
        &h.ui,
        "Abrir registro 3, tipo secret.set, 09/12 10:02: {\"name\":\"chave2\"}",
    );
    assert_eq!(st(&h).get_selected(), 2);
    let d = st(&h).get_detail();
    assert!(d.contains("\"decision\": \"secret.set\""));
    assert!(d.contains("\"name\": \"chave2\""));
    assert!(exists(&h.ui, "Detalhe em JSON"));
    press(&h.ui, "Fechar detalhe (Esc)");
    assert_eq!(st(&h).get_selected(), -1);
    assert_eq!(st(&h).get_detail(), "");
}

#[test]
fn list_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "audit.list" => Err("banco travado".into()),
        _ => daemon_with_session()(c),
    });
    h.connect();
    open(&h);
    assert!(st(&h).get_error().contains("banco travado"));
    assert!(!st(&h).get_loading());
    assert!(h.played().contains(&Sfx::Error));
}

#[test]
fn selected_record_is_announced_to_accessibility() {
    let h = H::new();
    h.fake.respond_with(daemon(3));
    h.connect();
    open(&h);
    press(
        &h.ui,
        "Abrir registro 3, tipo secret.set, 09/12 10:02: {\"name\":\"chave2\"}",
    );
    assert_eq!(st(&h).get_selected(), 2);
    assert!(exists(&h.ui, "Detalhe em JSON"));
    let label =
        "Selecionado. Abrir registro 3, tipo secret.set, 09/12 10:02: {\"name\":\"chave2\"}";
    let item = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&h.ui, label)
        .next()
        .unwrap_or_else(|| panic!("rótulo anuncia seleção: {label}"));
    assert_eq!(item.accessible_item_selected(), Some(true));
    press(&h.ui, "Fechar detalhe (Esc)");
    assert_eq!(st(&h).get_selected(), -1);
}

#[test]
fn summary_states_the_loaded_recap() {
    let h = H::new();
    h.fake.respond_with(daemon(120));
    h.connect();
    open(&h);
    assert!(
        st(&h).get_summary().contains("limite 200"),
        "{}",
        st(&h).get_summary()
    );
    type_into(&h.ui, "Filtrar por texto", "client:4");
    assert!(st(&h).get_summary().contains("de 120"));
}

#[test]
fn a_read_failure_does_not_look_like_an_empty_audit() {
    let h = H::new();
    h.fake.respond_with(daemon(3));
    h.connect();
    open(&h);
    h.fake.respond_with(|c| match c.method.as_str() {
        "audit.list" => Err("disco indisponível".into()),
        _ => daemon(3)(c),
    });
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(st(&h).get_rows().row_count(), 0);
    assert!(st(&h).get_error().contains("disco indisponível"));
    assert!(!exists(&h.ui, "Nenhum registro"));
}

//! Memória: buscar (memory.search), reindexar (memory.index) e abrir o
//! arquivo de origem de um resultado.

mod common;
use common::{daemon_with_session, exists, press, type_into, H};
use kai_gui::backend::Call;
use kai_gui::ui::MemoryState;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};

fn daemon(c: &Call) -> Result<Value, String> {
    Ok(match c.method.as_str() {
        "memory.search" => json!([
            {"path": "/m/notas.md", "heading": "Backup", "snippet": "rodar o [backup] às 3h",
             "via": "fts5"},
            {"path": "/m/projeto.md", "heading": "", "snippet": "plano de [backup]",
             "score": 0.8123, "via": "embedding+fts"}
        ]),
        "memory.index" => json!({"chunks": 42, "files": 7}),
        _ => daemon_with_session()(c)?,
    })
}

fn open() -> H {
    let h = H::new();
    h.fake.respond_with(daemon);
    h.connect();
    h.fake.clear();
    h.ctx.navigate("memory");
    h.settle();
    h
}

#[test]
fn entering_does_not_search() {
    let h = open();
    assert!(h.fake.last("memory.search").is_none());
    assert!(exists(&h.ui, "Busque na memória"));
}

#[test]
fn search_sends_query_and_limit_and_shows_origin() {
    let h = open();
    type_into(&h.ui, "Buscar na memória", "  backup ");
    press(&h.ui, "Buscar");
    h.settle();
    let call = h.fake.last("memory.search").unwrap();
    assert_eq!(call.params, json!({"query": "backup", "limit": 10}));
    let st = h.ui.global::<MemoryState>();
    let hits = st.get_hits();
    assert_eq!(hits.row_count(), 2);
    let a = hits.row_data(0).unwrap();
    assert_eq!(a.origin, "/m/notas.md › Backup");
    assert_eq!(a.snippet, "rodar o [backup] às 3h");
    assert_eq!(a.via, "texto");
    let b = hits.row_data(1).unwrap();
    assert_eq!(b.origin, "/m/projeto.md");
    assert_eq!(b.via, "semântica · 0,81");
    assert!(st.get_summary().contains("2"));
}

#[test]
fn limit_choice_is_sent() {
    let h = open();
    h.ui.global::<MemoryState>().set_limit_index(2); // 20
    type_into(&h.ui, "Buscar na memória", "x");
    press(&h.ui, "Buscar");
    h.settle();
    assert_eq!(h.fake.last("memory.search").unwrap().params["limit"], 20);
}

#[test]
fn empty_query_does_not_call() {
    let h = open();
    type_into(&h.ui, "Buscar na memória", "   ");
    press(&h.ui, "Buscar");
    h.settle();
    assert!(h.fake.last("memory.search").is_none());
}

#[test]
fn no_results_shows_empty_state() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "memory.search" => Ok(json!([])),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("memory");
    h.settle();
    type_into(&h.ui, "Buscar na memória", "zzz");
    press(&h.ui, "Buscar");
    h.settle();
    assert!(exists(&h.ui, "Nada encontrado"));
}

#[test]
fn search_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "memory.search" => Err("índice corrompido".into()),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("memory");
    h.settle();
    type_into(&h.ui, "Buscar na memória", "x");
    press(&h.ui, "Buscar");
    h.settle();
    assert!(h
        .ui
        .global::<MemoryState>()
        .get_search_error()
        .contains("corrompido"));
    assert!(h.played().contains(&kai_gui::sound::Sfx::Error));
}

#[test]
fn reindex_calls_memory_index_and_reports() {
    let h = open();
    press(&h.ui, "Reindexar memória");
    h.settle();
    assert_eq!(h.fake.last("memory.index").unwrap().params, json!({}));
    let note = h.ui.global::<MemoryState>().get_index_note();
    assert!(note.contains("42") && note.contains("7"), "{note}");
}

#[test]
fn reindex_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "memory.index" => Err("sem permissão".into()),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("memory");
    h.settle();
    press(&h.ui, "Reindexar memória");
    h.settle();
    assert!(h
        .ui
        .global::<MemoryState>()
        .get_index_error()
        .contains("sem permissão"));
}

#[test]
fn one_operation_failure_preserves_the_other_operation_state() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "memory.search" => Err("índice indisponível".into()),
        "memory.index" => Ok(json!({"chunks": 4, "files": 2})),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("memory");
    h.settle();
    let st = h.ui.global::<MemoryState>();
    st.set_query("backup antigo".into());
    st.invoke_search();
    st.invoke_reindex();
    h.settle();
    assert!(!st.get_loading());
    assert!(!st.get_indexing());
    assert_eq!(st.get_result_query(), "");
    assert_eq!(st.get_pending_query(), "backup antigo");
    assert!(st.get_search_error().contains("backup antigo"));
    assert!(st.get_index_note().contains("4"));
    assert_eq!(st.get_index_error(), "");
    assert!(!st.get_searched());
}

#[test]
fn opening_a_result_shows_its_own_progress_and_error() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "local.open_path" => Err("sem aplicativo padrão".into()),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("memory");
    h.settle();
    type_into(&h.ui, "Buscar na memória", "backup");
    press(&h.ui, "Buscar");
    h.settle();
    press(&h.ui, "Abrir arquivo do resultado 2");
    h.settle();
    let st = h.ui.global::<MemoryState>();
    assert_eq!(st.get_search_error(), "");
    assert_eq!(st.get_index_error(), "");
    assert!(st.get_open_error().contains("/m/projeto.md"));
    assert!(st.get_open_error().contains("sem aplicativo padrão"));
    assert_eq!(st.get_opening_path(), "");
    assert!(!st.get_loading());
}

#[test]
fn open_source_file_calls_local_open_path() {
    let h = open();
    type_into(&h.ui, "Buscar na memória", "backup");
    press(&h.ui, "Buscar");
    h.settle();
    press(&h.ui, "Abrir arquivo do resultado 2");
    h.settle();
    assert_eq!(
        h.fake.last("local.open_path").unwrap().params,
        json!({"path": "/m/projeto.md"})
    );
}

//! Memória: busca (memory.search), reindexação (memory.index) e abrir o
//! arquivo de origem de um resultado (ação local). As notas são arquivos
//! Markdown; o protocolo não tem métodos para criar ou remover notas, e os
//! resultados não trazem data — só origem (arquivo › seção) e o tipo de busca.

use super::Reply;
use crate::sound::Sfx;
use crate::ui::{MemoryHit, MemoryState};
use crate::{with, Ctx};
use kai_protocol::methods;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::rc::Rc;

const LIMITS: [u64; 3] = [5, 10, 20];

pub fn wire(ctx: &Rc<Ctx>) {
    let ui = ctx.ui();
    let st = ui.global::<MemoryState>();
    let w = ctx.weak();
    st.on_search(move || with(&w, search));
    let w = ctx.weak();
    st.on_reindex(move || with(&w, reindex));
    let w = ctx.weak();
    st.on_open_file(move |i| with(&w, |c| open_file(c, i)));
}

/// Nada a carregar ao entrar: a busca só roda quando o usuário pede.
pub fn on_enter(_ctx: &Ctx) {}

fn search(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<MemoryState>();
    let query = st.get_query().trim().to_string();
    if query.is_empty() || st.get_loading() {
        return;
    }
    let limit = LIMITS
        .get(st.get_limit_index().max(0) as usize)
        .copied()
        .unwrap_or(10);
    st.set_search_error("".into());
    st.set_pending_query(query.as_str().into());
    st.set_loading(true);
    ctx.call(
        "memory:search",
        methods::MEMORY_SEARCH,
        json!({"query": query, "limit": limit}),
    );
}

fn reindex(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<MemoryState>();
    if st.get_indexing() {
        return;
    }
    st.set_index_error("".into());
    st.set_index_note("".into());
    st.set_indexing(true);
    ctx.call("memory:indexed", methods::MEMORY_INDEX, json!({}));
}

fn open_file(ctx: &Ctx, i: i32) {
    let ui = ctx.ui();
    let st = ui.global::<MemoryState>();
    if !st.get_opening_path().is_empty() {
        return;
    }
    let hits = st.get_hits();
    if let Some(h) = (i >= 0).then(|| hits.row_data(i as usize)).flatten() {
        if !h.path.is_empty() {
            st.set_open_error("".into());
            st.set_opening_path(h.path.clone());
            ctx.call(
                "memory:opened",
                "local.open_path",
                json!({"path": h.path.as_str()}),
            );
        }
    }
}

/// "embedding+fts" com nota 0,8123 → "semântica · 0,81".
pub fn via_label(hit: &Value) -> String {
    let base = match hit["via"].as_str().unwrap_or("") {
        "fts5" | "" => "texto".to_string(),
        "embedding+fts" => "semântica".to_string(),
        "rerank" => "reordenada".to_string(),
        other => other.to_string(),
    };
    match hit["score"].as_f64() {
        Some(s) => format!("{base} · {}", format!("{s:.2}").replace('.', ",")),
        None => base,
    }
}

fn hit_row(v: &Value) -> MemoryHit {
    let path = v["path"].as_str().unwrap_or("").to_string();
    let heading = v["heading"].as_str().unwrap_or("");
    let origin = if heading.is_empty() {
        path.clone()
    } else {
        format!("{path} › {heading}")
    };
    MemoryHit {
        path: path.into(),
        origin: origin.into(),
        snippet: v["snippet"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string()
            .into(),
        via: via_label(v).into(),
    }
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<MemoryState>();
    match (action, result) {
        ("search", Ok(v)) => {
            st.set_loading(false);
            st.set_result_query(st.get_pending_query());
            st.set_searched(true);
            let rows: Vec<MemoryHit> = v
                .as_array()
                .map(|a| a.iter().map(hit_row).collect())
                .unwrap_or_default();
            st.set_summary(
                match rows.len() {
                    0 => "Nenhum resultado.".to_string(),
                    1 => "1 resultado.".to_string(),
                    n => format!("{n} resultados."),
                }
                .into(),
            );
            st.set_hits(ModelRc::new(VecModel::from(rows)));
        }
        ("indexed", Ok(v)) => {
            st.set_indexing(false);
            let chunks = v["chunks"].as_u64().unwrap_or(0);
            let files = v["files"].as_u64().unwrap_or(0);
            st.set_index_note(
                format!("Memória reindexada: {chunks} trechos de {files} arquivos.").into(),
            );
        }
        ("opened", Ok(_)) => st.set_opening_path("".into()),
        ("search", Err(e)) => {
            st.set_loading(false);
            st.set_search_error(
                format!("Não foi possível buscar “{}”: {e}", st.get_pending_query()).into(),
            );
            ctx.play(Sfx::Error);
        }
        ("indexed", Err(e)) => {
            st.set_indexing(false);
            st.set_index_error(format!("Não foi possível reindexar a memória: {e}").into());
            ctx.play(Sfx::Error);
        }
        ("opened", Err(e)) => {
            st.set_open_error(
                format!("Não foi possível abrir {}: {e}", st.get_opening_path()).into(),
            );
            st.set_opening_path("".into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::via_label;
    use serde_json::json;

    #[test]
    fn via_labels() {
        assert_eq!(via_label(&json!({"via": "fts5"})), "texto");
        assert_eq!(
            via_label(&json!({"via": "embedding+fts", "score": 0.8123})),
            "semântica · 0,81"
        );
        assert_eq!(via_label(&json!({"via": "rerank"})), "reordenada");
    }
}

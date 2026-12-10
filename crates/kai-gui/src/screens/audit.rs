//! Auditoria: audit.list (o daemon aceita só `limit`). Filtro por texto e
//! por tipo (`decision`) e paginação acontecem aqui sobre o que veio. A tela
//! mostra exatamente o que o daemon devolveu — ele nunca grava segredos.

use super::Reply;
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{AuditRow, AuditState};
use crate::{with, Ctx};
use kai_protocol::methods;
use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

pub const PAGE: usize = 50;
const ALL_KINDS: &str = "Todos os tipos";

#[derive(Default)]
struct Data {
    /// Registros como vieram do daemon (mais recente primeiro).
    all: Vec<Value>,
    /// Índices de `all` que passam no filtro.
    filtered: Vec<usize>,
    page: usize,
    selected: Option<usize>,
    loaded_limit: u64,
}

thread_local! {
    static DATA: RefCell<Data> = RefCell::new(Data::default());
}

pub fn wire(ctx: &Rc<Ctx>) {
    DATA.with(|d| *d.borrow_mut() = Data::default());
    let ui = ctx.ui();
    let st = ui.global::<AuditState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, refresh));
    let w = ctx.weak();
    st.on_filter(move || {
        with(&w, |c| {
            DATA.with(|d| {
                let mut d = d.borrow_mut();
                d.page = 0;
                d.selected = None;
            });
            apply(c);
        })
    });
    let w = ctx.weak();
    st.on_prev_page(move || with(&w, |c| turn(c, -1)));
    let w = ctx.weak();
    st.on_next_page(move || with(&w, |c| turn(c, 1)));
    let w = ctx.weak();
    st.on_select(move |i| {
        with(&w, |c| {
            DATA.with(|d| {
                let mut d = d.borrow_mut();
                d.selected = usize::try_from(i).ok().filter(|i| *i < d.filtered.len());
            });
            show_detail(c);
        })
    });
}

pub fn on_enter(ctx: &Ctx) {
    refresh(ctx);
}

fn refresh(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<AuditState>();
    let raw = st.get_limit();
    let limit = if raw.trim().is_empty() {
        200
    } else {
        match raw.trim().parse::<u64>() {
            Ok(n) if (1..=1000).contains(&n) => n,
            _ => {
                st.set_error("O limite deve ser um número de 1 a 1000.".into());
                ctx.play(Sfx::Error);
                return;
            }
        }
    };
    st.set_error("".into());
    st.set_loading(true);
    DATA.with(|d| d.borrow_mut().loaded_limit = limit);
    ctx.call("audit:list", methods::AUDIT_LIST, json!({"limit": limit}));
}

fn turn(ctx: &Ctx, delta: i64) {
    DATA.with(|d| {
        let mut d = d.borrow_mut();
        let pages = pages(d.filtered.len());
        let next = (d.page as i64 + delta).clamp(0, pages as i64 - 1);
        d.page = next as usize;
    });
    apply(ctx);
}

fn pages(n: usize) -> usize {
    n.div_ceil(PAGE).max(1)
}

/// Texto pesquisável de um registro.
fn haystack(v: &Value) -> String {
    format!(
        "{} {} {} {} {}",
        fmt::text(&v["ts"]),
        fmt::text(&v["actor"]),
        fmt::text(&v["action_id"]),
        fmt::text(&v["decision"]),
        v["detail"]
    )
    .to_lowercase()
}

/// Recalcula lista filtrada, página e detalhe e publica na interface.
fn apply(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<AuditState>();
    let query = st.get_query().trim().to_lowercase();
    let kind = Some(st.get_kind().to_string()).filter(|k| !k.is_empty() && k != ALL_KINDS);
    let (rows, total, shown, page, pages, limit) = DATA.with(|d| {
        let mut d = d.borrow_mut();
        let filtered: Vec<usize> = d
            .all
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                kind.as_deref()
                    .is_none_or(|k| v["decision"].as_str() == Some(k))
                    && (query.is_empty() || haystack(v).contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        d.filtered = filtered;
        let pages = pages(d.filtered.len());
        d.page = d.page.min(pages - 1);
        if d.selected.is_some_and(|s| s >= d.filtered.len()) {
            d.selected = None;
        }
        let start = d.page * PAGE;
        let rows: Vec<AuditRow> = d
            .filtered
            .iter()
            .enumerate()
            .skip(start)
            .take(PAGE)
            .map(|(pos, &i)| {
                let v = &d.all[i];
                AuditRow {
                    index: pos as i32,
                    ts: fmt::day_time(v["ts"].as_str().unwrap_or("")).into(),
                    actor: fmt::text(&v["actor"]).into(),
                    kind: fmt::text(&v["decision"]).into(),
                    action: fmt::text(&v["action_id"]).into(),
                    summary: fmt::short(&compact(&v["detail"]), 160).into(),
                }
            })
            .collect();
        (
            rows,
            d.all.len(),
            d.filtered.len(),
            d.page,
            pages,
            d.loaded_limit,
        )
    });
    st.set_rows(ModelRc::new(VecModel::from(rows)));
    st.set_page(page as i32);
    st.set_pages(pages as i32);
    st.set_summary(
        if shown == total {
            format!("{total} registro(s) carregados (limite {limit})")
        } else {
            format!("{shown} de {total} registro(s) carregados (limite {limit})")
        }
        .into(),
    );
    show_detail(ctx);
}

fn compact(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn show_detail(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<AuditState>();
    let sel = DATA.with(|d| {
        let d = d.borrow();
        d.selected
            .and_then(|s| d.filtered.get(s).map(|&i| (s, d.all[i].clone())))
    });
    match sel {
        Some((pos, v)) => {
            st.set_selected(pos as i32);
            st.set_detail_title(
                format!(
                    "{} · {}",
                    fmt::text(&v["decision"]),
                    fmt::day_time(v["ts"].as_str().unwrap_or(""))
                )
                .to_uppercase()
                .into(),
            );
            st.set_detail(serde_json::to_string_pretty(&v).unwrap_or_default().into());
        }
        None => {
            st.set_selected(-1);
            st.set_detail("".into());
            st.set_detail_title("".into());
        }
    }
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<AuditState>();
    match (action, result) {
        ("list", Ok(v)) => {
            st.set_loading(false);
            let all: Vec<Value> = v.as_array().cloned().unwrap_or_default();
            // Tipos distintos, em ordem alfabética, depois de "Todos".
            let mut kinds: Vec<String> = all
                .iter()
                .filter_map(|r| r["decision"].as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            kinds.sort();
            kinds.dedup();
            // Mantém o tipo escolhido se ele ainda existir.
            let current = st.get_kind().to_string();
            let keep = kinds.contains(&current);
            let mut opts: Vec<SharedString> = vec![ALL_KINDS.into()];
            opts.extend(kinds.into_iter().map(SharedString::from));
            st.set_kinds(ModelRc::new(VecModel::from(opts)));
            st.set_kind(if keep {
                current.into()
            } else {
                ALL_KINDS.into()
            });
            DATA.with(|d| {
                let mut d = d.borrow_mut();
                d.all = all;
                d.page = 0;
                d.selected = None;
            });
            apply(ctx);
        }
        (_, Err(e)) => {
            st.set_loading(false);
            DATA.with(|d| {
                let mut d = d.borrow_mut();
                d.all.clear();
                d.filtered.clear();
                d.selected = None;
            });
            st.set_rows(ModelRc::new(VecModel::from(Vec::<AuditRow>::new())));
            st.set_selected(-1);
            st.set_detail("".into());
            st.set_detail_title("".into());
            st.set_summary("Não carregado".into());
            st.set_error(format!("Não foi possível ler a auditoria: {e}. A lista exibida foi esvaziada para não confundir leitura antiga com falha atual; tente atualizar.").into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}

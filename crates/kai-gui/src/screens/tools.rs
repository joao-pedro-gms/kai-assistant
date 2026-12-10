//! Ferramentas e roteamento: `tool.list` (com classe de risco), edição do
//! roteamento em seções (cadeias padrão/local, categorias próprias montadas
//! por dropdowns dos modelos configurados/buscados, modelo julgador por
//! presets) via `config.section_set` e pré-visualização com
//! `routing.explain`. A tela nunca grava o arquivo nem segredos: quem valida
//! e persiste é o daemon. `rules` e as instruções do julgador são preservados
//! como vieram do `config.get`.

use super::Reply;
use crate::sound::Sfx;
use crate::ui::{CategoryRow, ChainRow, ToolRow, ToolsState};
use crate::{with, Ctx};
use kai_protocol::{methods, ToolSpec};
use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

const FALLBACK_DEFAULT: &str = "(padrão: regras)";
const CONFIDENCE_PRESETS: [f64; 3] = [0.8, 0.55, 0.35];
const CACHE_PRESETS: [u64; 4] = [0, 60, 300, 1800];

/// Uma categoria própria (rota nomeada do modelo julgador) em edição.
#[derive(Clone, Default)]
struct Cat {
    name: String,
    description: String,
    chain: Vec<(String, String)>,
    task_type: Option<String>,
    only_local: Option<bool>,
    needs_tools: Option<bool>,
    needs_vision: Option<bool>,
    needs_audio_input: Option<bool>,
    needs_image_output: Option<bool>,
}

thread_local! {
    /// Seção `routing` como veio do último `config.get` (para preservar o que
    /// a tela não edita: regras e instruções do julgador).
    static LOADED: RefCell<Value> = const { RefCell::new(Value::Null) };
    /// Valores "provedor/modelo" dos modelos configurados (paralelo aos rótulos).
    static CHAIN_VALUES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Provedores do último `config.get` (nome, modelo padrão, modelos declarados).
    static PROVIDERS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    /// Categorias locais (ainda não salvas no daemon).
    static CATEGORIES: RefCell<Vec<Cat>> = RefCell::new(Vec::new());
    /// Índice em edição; -1 = formulário para uma nova categoria.
    static EDITING: RefCell<i32> = const { RefCell::new(-1) };
    /// Cadeia da categoria em edição, em ordem (principal → reservas).
    static EDITOR_CHAIN: RefCell<Vec<(String, String)>> = RefCell::new(Vec::new());
}

pub fn wire(ctx: &Rc<Ctx>) {
    LOADED.with(|l| *l.borrow_mut() = Value::Null);
    PROVIDERS.with(|p| p.borrow_mut().clear());
    CATEGORIES.with(|c| c.borrow_mut().clear());
    EDITING.with(|e| *e.borrow_mut() = -1);
    EDITOR_CHAIN.with(|c| c.borrow_mut().clear());
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, on_enter));
    let w = ctx.weak();
    st.on_explain(move || with(&w, explain));
    let w = ctx.weak();
    st.on_save_routing(move || with(&w, save_routing));
    let w = ctx.weak();
    st.on_revert_routing(move || with(&w, revert_routing));
    let w = ctx.weak();
    st.on_add_to_default_chain(move || with(&w, |c| add_picked_to_chain(c, false)));
    let w = ctx.weak();
    st.on_add_to_local_chain(move || with(&w, |c| add_picked_to_chain(c, true)));
    let w = ctx.weak();
    st.on_new_category(move || with(&w, |c| new_category(c)));
    let w = ctx.weak();
    st.on_save_category(move || with(&w, save_category));
    let w = ctx.weak();
    st.on_remove_category(move || with(&w, remove_category));
    let w = ctx.weak();
    st.on_edit_category(move |i| with(&w, |c| edit_category(c, i)));
    let w = ctx.weak();
    st.on_add_chain_entry(move || with(&w, add_chain_entry));
    let w = ctx.weak();
    st.on_move_chain_entry(move |i, dir| {
        with(&w, |c| move_chain_entry(c, i, dir));
    });
    let w = ctx.weak();
    st.on_remove_chain_entry(move |i| with(&w, |c| remove_chain_entry(c, i)));
    let w = ctx.weak();
    st.on_fetch_chain_models(move || with(&w, fetch_chain_models));
    let w = ctx.weak();
    st.on_fetch_decision_models(move || with(&w, fetch_decision_models));
    let w = ctx.weak();
    st.on_chain_provider_picked(move || {
        with(&w, |c| refresh_model_options(c, false));
    });
    let w = ctx.weak();
    st.on_decision_provider_picked(move || {
        with(&w, |c| refresh_model_options(c, true));
    });
}

/// Anexa o modelo escolhido ao fim da cadeia (sem duplicar a linha).
fn add_picked_to_chain(ctx: &Ctx, local: bool) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let idx = st.get_chain_pick_index().max(0) as usize;
    let Some(value) = CHAIN_VALUES.with(|v| v.borrow().get(idx).cloned()) else {
        return;
    };
    let current = if local {
        st.get_local_chain().to_string()
    } else {
        st.get_default_chain().to_string()
    };
    if current.lines().any(|l| l.trim() == value) {
        return;
    }
    let next = if current.trim().is_empty() {
        value
    } else if current.ends_with('\n') {
        format!("{current}{value}\n")
    } else {
        format!("{current}\n{value}\n")
    };
    if local {
        st.set_local_chain(next.into());
    } else {
        st.set_default_chain(next.into());
    }
}

/// Rótulos/valores do construtor de cadeia a partir dos provedores do config:
/// um por provedor com modelo configurado; quando o modelo está entre os
/// declarados do config, o rótulo ganha ctx e preço por 1M conhecidos.
fn chain_options(providers: &Value) -> (Vec<String>, Vec<String>) {
    let mut labels: Vec<String> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    let Some(list) = providers.as_array() else {
        return (labels, values);
    };
    for p in list {
        let name = p["name"].as_str().unwrap_or("").trim();
        let model = p["model"].as_str().unwrap_or("").trim();
        if name.is_empty() || model.is_empty() {
            continue;
        }
        let mut label = format!("{name} · {model}");
        if let Some(decl) = p["models"]
            .as_array()
            .and_then(|a| a.iter().find(|m| m["id"].as_str() == Some(model)))
        {
            let ctx_len = decl["context"].as_u64().unwrap_or(0);
            if ctx_len > 0 {
                label.push_str(&format!(" · ctx {ctx_len}"));
            }
            let pin = decl["price_prompt"].as_f64().filter(|v| *v > 0.0);
            let pout = decl["price_completion"].as_f64().filter(|v| *v > 0.0);
            if pin.is_some() || pout.is_some() {
                let fmt = |v: Option<f64>| match v {
                    Some(v) => format!("{:.2}", v * 1_000_000.0).replace('.', ","),
                    None => "—".to_string(),
                };
                label.push_str(&format!(" · US$ {}/{} por 1M", fmt(pin), fmt(pout)));
            }
        }
        labels.push(label);
        values.push(format!("{name}/{model}"));
    }
    if values.is_empty() {
        labels = vec!["(nenhum modelo configurado)".to_string()];
    }
    (labels, values)
}

pub fn on_enter(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    st.set_loading(true);
    st.set_error("".into());
    ctx.call("tools:list", methods::TOOL_LIST, json!({}));
    ctx.call("tools:config", methods::CONFIG_GET, json!({}));
}

/// Classe de risco pelo nome, espelhando `kai_policy::ProposedAction::from_tool`
/// (a GUI não depende de kai-policy). Só informativo: quem decide é a política.
pub fn risk_of(name: &str) -> (&'static str, &'static str) {
    match name {
        // ReadFs na política: leitura, sem escrita.
        "fs.read" | "fs.list" | "fs.search" | "fs.glob" | "skills.load" | "headroom.retrieve" => {
            ("leitura", "low")
        }
        // WriteFs na política.
        "fs.write" | "fs.edit" => ("escrita em arquivo", "medium"),
        "memory.write" => ("escrita na memória", "medium"),
        // Shell na política — agent.spawn também é classificado Shell lá.
        "shell.exec" => ("comando no shell", "high"),
        "agent.spawn" => ("subagente delegado (shell)", "high"),
        "http.get" => ("rede", "medium"),
        "media.image_generate" | "media.tts" => ("mídia paga (grava arquivo)", "medium"),
        n if n.starts_with("media.") => ("rede (provedor de mídia)", "medium"),
        n if n.starts_with("mcp:") => ("MCP externo", "high"),
        _ => ("desconhecida", "high"),
    }
}

fn chain_text(v: &Value) -> String {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|t| {
                    format!(
                        "{}/{}",
                        t["provider"].as_str().unwrap_or(""),
                        t["model"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// "provedor/modelo" por linha → `[{provider, model}]`. O modelo pode ter `/`.
pub fn parse_chain(text: &str) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line.split_once('/') {
            Some((p, m)) if !p.trim().is_empty() && !m.trim().is_empty() => {
                out.push(json!({"provider": p.trim(), "model": m.trim()}))
            }
            _ => return Err(format!("Linha inválida: \"{line}\" — use provedor/modelo.")),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- dropdowns

fn provider_names() -> Vec<String> {
    PROVIDERS.with(|ps| {
        ps.borrow()
            .iter()
            .filter_map(|p| p["name"].as_str())
            .map(str::to_string)
            .collect()
    })
}

/// Modelos declarados de um provedor no `config.get` (modelo padrão primeiro).
fn declared_models(provider: &str) -> Vec<String> {
    PROVIDERS.with(|ps| {
        let mut out: Vec<String> = Vec::new();
        let mut push = |m: &str| {
            let m = m.trim();
            if !m.is_empty() && !out.iter().any(|x| x == m) {
                out.push(m.to_string());
            }
        };
        for p in ps.borrow().iter() {
            if p["name"].as_str() == Some(provider) {
                if let Some(m) = p["model"].as_str() {
                    push(m);
                }
                if let Some(models) = p["models"].as_array() {
                    for m in models.iter().filter_map(|m| m["id"].as_str()) {
                        push(m);
                    }
                }
            }
        }
        out
    })
}

fn str_model(options: &[String]) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        options.iter().map(|s| s.as_str().into()).collect::<Vec<_>>(),
    ))
}

/// Aponta um dropdown (índice+valor) para `value` quando ele está nas opções.
fn sync_choice(index: i32, value: &str, options: &[String]) -> (i32, String) {
    match options.iter().position(|o| o == value) {
        Some(i) => (i as i32, value.to_string()),
        None => (index, value.to_string()),
    }
}

fn refresh_model_options(ctx: &Ctx, decision: bool) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    if decision {
        let provider = st.get_decision_provider_value().to_string();
        let options = declared_models(&provider);
        let current = st.get_decision_model_value().to_string();
        let keep = if options.iter().any(|o| *o == current) {
            current
        } else {
            options.first().cloned().unwrap_or_default()
        };
        let (idx, val) = sync_choice(0, &keep, &options);
        st.set_decision_model_options(str_model(&options));
        st.set_decision_model_index(idx);
        st.set_decision_model_value(val.into());
    } else {
        let provider = st.get_chain_provider_value().to_string();
        let options = declared_models(&provider);
        let current = st.get_chain_model_value().to_string();
        let keep = if options.iter().any(|o| *o == current) {
            current
        } else {
            options.first().cloned().unwrap_or_default()
        };
        let (idx, val) = sync_choice(0, &keep, &options);
        st.set_chain_model_options(str_model(&options));
        st.set_chain_model_index(idx);
        st.set_chain_model_value(val.into());
    }
}

/// Modelo efetivo de um dropdown com campo manual recolhido.
fn effective(manual_on: bool, manual: &str, dropdown: &str) -> String {
    let m = manual.trim();
    if manual_on && !m.is_empty() {
        m.to_string()
    } else {
        dropdown.trim().to_string()
    }
}

// ------------------------------------------------------------------- edição

fn guard<'a>(route: &'a Value, flat: &str) -> Option<&'a Value> {
    // config.get devolve os guardas planos; o doctor aninha em `guards`.
    route.get(flat).or_else(|| route.pointer(&format!("/guards/{flat}")))
}

fn opt_bool(v: Option<&Value>) -> Option<bool> {
    v.and_then(|x| x.as_bool())
}

fn parse_categories(routing: &Value) -> Vec<Cat> {
    let mut out = Vec::new();
    let Some(routes) = routing["decision"]["routes"].as_array() else {
        return out;
    };
    for r in routes {
        let chain = r["chain"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|t| {
                        (
                            t["provider"].as_str().unwrap_or("").to_string(),
                            t["model"].as_str().unwrap_or("").to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(Cat {
            name: r["name"].as_str().unwrap_or("").trim().to_string(),
            description: r["description"].as_str().unwrap_or("").to_string(),
            chain,
            task_type: guard(r, "task_type")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string),
            only_local: opt_bool(guard(r, "only_local")),
            needs_tools: opt_bool(guard(r, "needs_tools")),
            needs_vision: opt_bool(guard(r, "needs_vision")),
            needs_audio_input: opt_bool(guard(r, "needs_audio_input")),
            needs_image_output: opt_bool(guard(r, "needs_image_output")),
        });
    }
    out
}

fn guard_summary(c: &Cat) -> String {
    let mut parts = Vec::new();
    if let Some(t) = &c.task_type {
        parts.push(format!("tipo {t}"));
    }
    match c.needs_tools {
        Some(true) => parts.push("com ferramentas".into()),
        Some(false) => parts.push("sem ferramentas".into()),
        None => {}
    }
    if c.only_local == Some(true) {
        parts.push("somente local".into());
    }
    if c.needs_vision == Some(true) {
        parts.push("imagem de entrada".into());
    }
    if c.needs_audio_input == Some(true) {
        parts.push("áudio de entrada".into());
    }
    if c.needs_image_output == Some(true) {
        parts.push("imagem de saída".into());
    }
    parts.join(", ")
}

fn sync_categories(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let editing = EDITING.with(|e| *e.borrow());
    let rows: Vec<CategoryRow> = CATEGORIES.with(|cats| {
        cats.borrow()
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let chain = c
                    .chain
                    .iter()
                    .map(|(p, m)| format!("{p}/{m}"))
                    .collect::<Vec<_>>()
                    .join(" → ");
                let guards = guard_summary(c);
                CategoryRow {
                    name: c.name.clone().into(),
                    detail: {
                        let mut d = c.description.clone();
                        if !chain.is_empty() {
                            d.push_str(&format!(" · {chain}"));
                        }
                        if !guards.is_empty() {
                            d.push_str(&format!(" · {guards}"));
                        }
                        d.into()
                    },
                    editing: i as i32 == editing,
                }
            })
            .collect()
    });
    let names: Vec<String> = CATEGORIES.with(|cats| {
        cats.borrow().iter().map(|c| c.name.clone()).collect()
    });
    st.set_categories(ModelRc::new(VecModel::from(rows)));
    st.set_editing_index(editing);
    let mut options = vec![FALLBACK_DEFAULT.to_string()];
    options.extend(names.iter().cloned());
    let current = st.get_fallback_value().to_string();
    let (idx, val) = if options.iter().any(|o| *o == current) {
        sync_choice(0, &current, &options)
    } else {
        (0, FALLBACK_DEFAULT.to_string())
    };
    st.set_fallback_options(str_model(&options));
    st.set_fallback_index(idx);
    st.set_fallback_value(val.into());
}

fn sync_editor_chain(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let rows: Vec<ChainRow> = EDITOR_CHAIN.with(|chain| {
        chain
            .borrow()
            .iter()
            .enumerate()
            .map(|(i, (p, m))| ChainRow {
                label: format!("{p}/{m}").into(),
                role: if i == 0 {
                    "principal".into()
                } else {
                    format!("reserva {i}").into()
                },
            })
            .collect()
    });
    st.set_editor_chain(ModelRc::new(VecModel::from(rows)));
}

fn clear_editor(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    EDITING.with(|e| *e.borrow_mut() = -1);
    EDITOR_CHAIN.with(|c| c.borrow_mut().clear());
    st.set_cat_name("".into());
    st.set_cat_description("".into());
    st.set_cat_task_type("".into());
    st.set_cat_needs_tools_index(0);
    st.set_cat_needs_tools_value("Indiferente".into());
    st.set_cat_local_only(false);
    st.set_cat_vision(false);
    st.set_cat_audio(false);
    st.set_cat_image_output(false);
    st.set_chain_manual(false);
    st.set_chain_model_manual("".into());
    sync_editor_chain(ctx);
    sync_categories(ctx);
}

fn new_category(ctx: &Ctx) {
    clear_editor(ctx);
    let ui = ctx.ui();
    ui.global::<ToolsState>().set_category_error("".into());
}

fn edit_category(ctx: &Ctx, i: i32) {
    let Some(cat) = CATEGORIES.with(|cats| {
        cats.borrow()
            .get(i.max(0) as usize)
            .cloned()
    }) else {
        return;
    };
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    EDITING.with(|e| *e.borrow_mut() = i.max(0));
    EDITOR_CHAIN.with(|c| *c.borrow_mut() = cat.chain.clone());
    st.set_cat_name(cat.name.clone().into());
    st.set_cat_description(cat.description.clone().into());
    st.set_cat_task_type(cat.task_type.clone().unwrap_or_default().into());
    let (idx, val) = match cat.needs_tools {
        Some(true) => (1, "Somente com ferramentas"),
        Some(false) => (2, "Somente sem ferramentas"),
        None => (0, "Indiferente"),
    };
    st.set_cat_needs_tools_index(idx);
    st.set_cat_needs_tools_value(val.into());
    st.set_cat_local_only(cat.only_local == Some(true));
    st.set_cat_vision(cat.needs_vision == Some(true));
    st.set_cat_audio(cat.needs_audio_input == Some(true));
    st.set_cat_image_output(cat.needs_image_output == Some(true));
    st.set_category_error("".into());
    sync_editor_chain(ctx);
    sync_categories(ctx);
}

fn category_error(ctx: &Ctx, msg: String) {
    let ui = ctx.ui();
    ui.global::<ToolsState>().set_category_error(msg.into());
    ctx.play(Sfx::Error);
}

fn save_category(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let name = st.get_cat_name().trim().to_string();
    let description = st.get_cat_description().trim().to_string();
    if name.is_empty() {
        return category_error(ctx, "Dê um nome à categoria (ex.: codigo).".into());
    }
    if description.is_empty() {
        return category_error(
            ctx,
            "Descreva quando esta categoria deve ser usada — o julgador lê essa descrição.".into(),
        );
    }
    let chain = EDITOR_CHAIN.with(|c| c.borrow().clone());
    if chain.is_empty() {
        return category_error(
            ctx,
            "Adicione ao menos um modelo à cadeia: escolha provedor e modelo e toque em \
             “Adicionar modelo à cadeia”."
                .into(),
        );
    }
    let editing = EDITING.with(|e| *e.borrow());
    let duplicate = CATEGORIES.with(|cats| {
        cats.borrow()
            .iter()
            .enumerate()
            .any(|(i, c)| i as i32 != editing && c.name.eq_ignore_ascii_case(&name))
    });
    if duplicate {
        return category_error(
            ctx,
            format!("Já existe uma categoria chamada “{name}” — renomeie uma delas."),
        );
    }
    let old_name = if editing >= 0 {
        CATEGORIES.with(|cats| {
            cats.borrow()
                .get(editing as usize)
                .map(|c| c.name.clone())
                .unwrap_or_default()
        })
    } else {
        String::new()
    };
    let task = st.get_cat_task_type().trim().to_string();
    let cat = Cat {
        name: name.clone(),
        description,
        chain,
        task_type: if task.is_empty() { None } else { Some(task) },
        only_local: st.get_cat_local_only().then_some(true),
        needs_tools: match st.get_cat_needs_tools_index() {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        },
        needs_vision: st.get_cat_vision().then_some(true),
        needs_audio_input: st.get_cat_audio().then_some(true),
        needs_image_output: st.get_cat_image_output().then_some(true),
    };
    CATEGORIES.with(|cats| {
        let mut cats = cats.borrow_mut();
        if editing >= 0 && (editing as usize) < cats.len() {
            cats[editing as usize] = cat;
        } else {
            cats.push(cat);
            EDITING.with(|e| *e.borrow_mut() = (cats.len() - 1) as i32);
        }
    });
    // Renomear mantém a rota de reserva apontando para a categoria.
    if !old_name.is_empty()
        && old_name != name
        && st.get_fallback_value().as_str() == old_name
    {
        st.set_fallback_value(name.clone().into());
    }
    st.set_category_error("".into());
    sync_categories(ctx);
}

fn remove_category(ctx: &Ctx) {
    let editing = EDITING.with(|e| *e.borrow());
    if editing < 0 {
        return;
    }
    let removed = CATEGORIES.with(|cats| {
        let mut cats = cats.borrow_mut();
        if (editing as usize) < cats.len() {
            Some(cats.remove(editing as usize).name)
        } else {
            None
        }
    });
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    if let Some(name) = removed {
        if st.get_fallback_value().as_str() == name {
            st.set_fallback_value(FALLBACK_DEFAULT.into());
        }
    }
    clear_editor(ctx);
}

fn add_chain_entry(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let provider = st.get_chain_provider_value().trim().to_string();
    let model = effective(
        st.get_chain_manual(),
        &st.get_chain_model_manual(),
        &st.get_chain_model_value(),
    );
    if provider.is_empty() {
        return category_error(
            ctx,
            "Escolha um provedor para a etapa (configure um provedor primeiro).".into(),
        );
    }
    if model.is_empty() {
        return category_error(
            ctx,
            "Escolha ou digite o modelo da etapa antes de adicionar.".into(),
        );
    }
    EDITOR_CHAIN.with(|c| c.borrow_mut().push((provider, model)));
    st.set_category_error("".into());
    sync_editor_chain(ctx);
}

fn move_chain_entry(ctx: &Ctx, i: i32, dir: i32) {
    if i < 0 || dir == 0 {
        return;
    }
    EDITOR_CHAIN.with(|c| {
        let mut chain = c.borrow_mut();
        let from = i as usize;
        let Some(entry) = chain.get(from).cloned() else {
            return;
        };
        let to = from as i64 + dir as i64;
        if to < 0 || to >= chain.len() as i64 {
            return;
        }
        chain.remove(from);
        chain.insert(to as usize, entry);
    });
    sync_editor_chain(ctx);
}

fn remove_chain_entry(ctx: &Ctx, i: i32) {
    if i < 0 {
        return;
    }
    EDITOR_CHAIN.with(|c| {
        let mut chain = c.borrow_mut();
        if (i as usize) < chain.len() {
            chain.remove(i as usize);
        }
    });
    sync_editor_chain(ctx);
}

fn fetch_chain_models(ctx: &Ctx) {
    let ui = ctx.ui();
    let provider = ui.global::<ToolsState>().get_chain_provider_value().to_string();
    let mut params = json!({});
    if !provider.trim().is_empty() {
        params["provider"] = json!(provider.trim());
    }
    ctx.call("tools:chain_models", methods::MEDIA_MODELS, params);
}

fn fetch_decision_models(ctx: &Ctx) {
    let ui = ctx.ui();
    let provider = ui.global::<ToolsState>().get_decision_provider_value().to_string();
    let mut params = json!({"modality": "decisions"});
    if !provider.trim().is_empty() {
        params["provider"] = json!(provider.trim());
    }
    ctx.call("tools:decision_models", methods::MEDIA_MODELS, params);
}

fn apply_fetched_models(ctx: &Ctx, decision: bool, v: &Value) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let prov = v["provider"].as_str().unwrap_or("").to_string();
    let ids: Vec<String> = v["models"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| m["id"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let hint = if prov.is_empty() {
        format!("{} modelo(s) encontrado(s).", ids.len())
    } else {
        format!("{} modelo(s) encontrado(s) via {prov}.", ids.len())
    };
    st.set_models_hint(hint.into());
    if decision {
        let current = st.get_decision_model_value().to_string();
        let keep = if ids.iter().any(|o| *o == current) {
            current
        } else {
            ids.first().cloned().unwrap_or_default()
        };
        let (idx, val) = sync_choice(0, &keep, &ids);
        st.set_decision_model_options(str_model(&ids));
        st.set_decision_model_index(idx);
        st.set_decision_model_value(val.into());
    } else {
        let current = st.get_chain_model_value().to_string();
        let keep = if ids.iter().any(|o| *o == current) {
            current
        } else {
            ids.first().cloned().unwrap_or_default()
        };
        let (idx, val) = sync_choice(0, &keep, &ids);
        st.set_chain_model_options(str_model(&ids));
        st.set_chain_model_index(idx);
        st.set_chain_model_value(val.into());
    }
}

// ------------------------------------------------------------------ carregar

fn load_routing(ctx: &Ctx, routing: &Value) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    st.set_default_chain(chain_text(&routing["default"]).into());
    st.set_local_chain(chain_text(&routing["local_only"]).into());
    let rules = routing["rules"].as_array().map(|a| a.len()).unwrap_or(0);
    let decision = &routing["decision"];
    st.set_routing_note(
        format!(
            "{rules} regra(s) por tipo de tarefa são preservadas como estão no arquivo; \
             categorias e julgador abaixo são editáveis."
        )
        .into(),
    );

    // Dropdowns de provedores a partir do config.get.
    let names = provider_names();
    st.set_provider_options(str_model(&names));
    let first = names.first().cloned().unwrap_or_default();

    // Categorias (rotas de decisão) como vieram no arquivo.
    CATEGORIES.with(|c| *c.borrow_mut() = parse_categories(routing));
    EDITING.with(|e| *e.borrow_mut() = -1);
    EDITOR_CHAIN.with(|c| c.borrow_mut().clear());

    // Julgador.
    let judge_provider = decision["provider"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| first.clone());
    st.set_decision_enabled(decision["enabled"].as_bool().unwrap_or(false));
    let (pidx, pval) = sync_choice(0, &judge_provider, &names);
    st.set_decision_provider_index(pidx);
    st.set_decision_provider_value(pval.into());
    let judge_model = decision["model"].as_str().unwrap_or("").trim().to_string();
    let judge_options = declared_models(&judge_provider);
    let (midx, mval) = sync_choice(0, &judge_model, &judge_options);
    st.set_decision_model_options(str_model(&judge_options));
    st.set_decision_model_index(midx);
    st.set_decision_model_value(mval.into());
    st.set_decision_manual(false);
    st.set_decision_model_manual("".into());

    let conf = decision["min_confidence"].as_f64().unwrap_or(0.55);
    match CONFIDENCE_PRESETS.iter().position(|p| (p - conf).abs() < 1e-9) {
        Some(i) => {
            st.set_decision_confidence_index(i as i32);
            st.set_decision_confidence_value(
                ["Alta (0,80)", "Equilibrada (0,55)", "Baixa (0,35)"][i].into(),
            );
            st.set_decision_confidence_custom("".into());
        }
        None => {
            st.set_decision_confidence_index(3);
            st.set_decision_confidence_value("Personalizada".into());
            st.set_decision_confidence_custom(format!("{conf}").into());
        }
    }
    let cache = decision["cache_secs"].as_u64().unwrap_or(300);
    match CACHE_PRESETS.iter().position(|p| *p == cache) {
        Some(i) => {
            st.set_decision_cache_index(i as i32);
            st.set_decision_cache_value(
                ["Desligado", "Curto (1 min)", "Padrão (5 min)", "Longo (30 min)"][i].into(),
            );
            st.set_decision_cache_custom("".into());
        }
        None => {
            st.set_decision_cache_index(4);
            st.set_decision_cache_value("Personalizado".into());
            st.set_decision_cache_custom(cache.to_string().into());
        }
    }
    let fallback = decision["fallback_route"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(FALLBACK_DEFAULT)
        .to_string();
    st.set_fallback_value(fallback.into());
    st.set_fallback_index(0);

    // Construtor de cadeia: primeiro provedor/modelo como ponto de partida.
    let (cidx, cval) = sync_choice(0, &first, &names);
    st.set_chain_provider_index(cidx);
    st.set_chain_provider_value(cval.into());
    let chain_options = declared_models(&first);
    let chain_first = chain_options.first().cloned().unwrap_or_default();
    let (cmidx, cmval) = sync_choice(0, &chain_first, &chain_options);
    st.set_chain_model_options(str_model(&chain_options));
    st.set_chain_model_index(cmidx);
    st.set_chain_model_value(cmval.into());
    st.set_chain_manual(false);
    st.set_chain_model_manual("".into());
    st.set_models_hint("".into());
    st.set_category_error("".into());

    // Formulário de categoria vazio (nova) + listas.
    st.set_cat_name("".into());
    st.set_cat_description("".into());
    st.set_cat_task_type("".into());
    st.set_cat_needs_tools_index(0);
    st.set_cat_needs_tools_value("Indiferente".into());
    st.set_cat_local_only(false);
    st.set_cat_vision(false);
    st.set_cat_audio(false);
    st.set_cat_image_output(false);
    sync_editor_chain(ctx);
    sync_categories(ctx);
}

fn revert_routing(ctx: &Ctx) {
    let routing = LOADED.with(|l| l.borrow().clone());
    load_routing(ctx, &routing);
    let ui = ctx.ui();
    ui.global::<ToolsState>().set_routing_error("".into());
}

fn parse_confidence(text: &str) -> Option<f64> {
    text.trim().replace(',', ".").parse::<f64>().ok()
}

fn save_routing(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let fail = |ctx: &Ctx, msg: String| {
        let ui = ctx.ui();
        ui.global::<ToolsState>().set_routing_error(msg.into());
        ctx.play(Sfx::Error);
    };
    let parsed = parse_chain(&st.get_default_chain())
        .and_then(|d| parse_chain(&st.get_local_chain()).map(|l| (d, l)));
    let (default, local) = match parsed {
        Ok(x) => x,
        Err(e) => return fail(ctx, e),
    };

    // Julgador: presets ou valores personalizados recolhidos. O índice pode
    // vir -1 se o ComboBox limpou a seleção ao trocar o modelo; nesse caso o
    // rótulo escolhido decide (com o preset equilibrado como padrão).
    let confidence = match st.get_decision_confidence_index() {
        0 => CONFIDENCE_PRESETS[0],
        1 => CONFIDENCE_PRESETS[1],
        2 => CONFIDENCE_PRESETS[2],
        3 => match parse_confidence(&st.get_decision_confidence_custom()) {
            Some(c) if (0.0..=1.0).contains(&c) => c,
            _ => {
                return fail(
                    ctx,
                    "Confiança mínima personalizada inválida: use um número entre 0 e 1 \
                     (ex.: 0,65)."
                        .into(),
                )
            }
        },
        _ => {
            let label = st.get_decision_confidence_value().to_string();
            if label.contains("Alta") {
                CONFIDENCE_PRESETS[0]
            } else if label.contains("Baixa") {
                CONFIDENCE_PRESETS[2]
            } else {
                CONFIDENCE_PRESETS[1]
            }
        }
    };
    let cache_secs = match st.get_decision_cache_index() {
        0 => CACHE_PRESETS[0],
        1 => CACHE_PRESETS[1],
        2 => CACHE_PRESETS[2],
        3 => CACHE_PRESETS[3],
        4 => match st.get_decision_cache_custom().trim().parse::<u64>() {
            Ok(c) => c,
            Err(_) => {
                return fail(
                    ctx,
                    "Cache personalizado inválido: use um número de segundos (ex.: 600).".into(),
                )
            }
        },
        _ => {
            let label = st.get_decision_cache_value().to_string();
            if label.contains("Desligado") {
                CACHE_PRESETS[0]
            } else if label.contains("Curto") {
                CACHE_PRESETS[1]
            } else if label.contains("Longo") {
                CACHE_PRESETS[3]
            } else {
                CACHE_PRESETS[2]
            }
        }
    };
    let enabled = st.get_decision_enabled();
    let judge_provider = st.get_decision_provider_value().trim().to_string();
    let judge_model = effective(
        st.get_decision_manual(),
        &st.get_decision_model_manual(),
        &st.get_decision_model_value(),
    );
    let categories = CATEGORIES.with(|c| c.borrow().clone());
    if enabled {
        if judge_provider.is_empty() || judge_model.is_empty() {
            return fail(
                ctx,
                "Para ativar o julgador, escolha o provedor e o modelo do julgador \
                 (ou digite o modelo manualmente)."
                    .into(),
            );
        }
        if categories.is_empty() {
            return fail(
                ctx,
                "Para ativar o julgador, crie ao menos uma categoria na seção 2 e toque \
                 em “Salvar categoria”."
                    .into(),
            );
        }
    }
    // Guarda local contra duplicatas (o daemon também recusa).
    let mut seen = std::collections::HashSet::new();
    for c in &categories {
        if !seen.insert(c.name.to_lowercase()) {
            return fail(
                ctx,
                format!("Categoria duplicada: “{}” aparece mais de uma vez.", c.name),
            );
        }
        if c.chain.is_empty() {
            return fail(
                ctx,
                format!(
                    "A categoria “{}” está sem modelos na cadeia.",
                    c.name
                ),
            );
        }
    }
    let fallback_value = st.get_fallback_value().to_string();
    let fallback_route = if fallback_value == FALLBACK_DEFAULT
        || !categories.iter().any(|c| c.name == fallback_value)
    {
        Value::Null
    } else {
        json!(fallback_value)
    };
    let routes: Vec<Value> = categories
        .iter()
        .map(|c| {
            let mut r = json!({
                "name": c.name,
                "description": c.description,
                "chain": c.chain.iter().map(|(p, m)| json!({"provider": p, "model": m})).collect::<Vec<_>>(),
            });
            macro_rules! opt {
                ($key:expr, $val:expr) => {
                    if let Some(v) = $val {
                        r[$key] = json!(v);
                    }
                };
            }
            opt!("task_type", &c.task_type);
            opt!("only_local", &c.only_local);
            opt!("needs_tools", &c.needs_tools);
            opt!("needs_vision", &c.needs_vision);
            opt!("needs_audio_input", &c.needs_audio_input);
            opt!("needs_image_output", &c.needs_image_output);
            r
        })
        .collect();
    let loaded = LOADED.with(|l| l.borrow().clone());
    let rules = loaded.get("rules").cloned().unwrap_or_else(|| json!([]));
    let instructions = loaded
        .pointer("/decision/instructions")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    st.set_routing_error("".into());
    st.set_routing_notice("".into());
    ctx.call(
        "tools:routing_saved",
        methods::CONFIG_SECTION_SET,
        json!({
            "section": "routing",
            "value": {
                "default": default,
                "local_only": local,
                "rules": rules,
                "decision": {
                    "enabled": enabled,
                    "provider": judge_provider,
                    "model": judge_model,
                    "instructions": instructions,
                    "min_confidence": confidence,
                    "cache_secs": cache_secs,
                    "fallback_route": fallback_route,
                    "routes": routes,
                },
            },
        }),
    );
}

fn explain(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let mut params = json!({
        "prompt": st.get_prompt().as_str(),
        "local_only": st.get_local_only(),
        "needs_tools": st.get_needs_tools(),
        "needs_vision": st.get_needs_vision(),
        "needs_audio_input": st.get_needs_audio(),
        "needs_image_output": st.get_needs_image_output(),
    });
    let task = st.get_task_type();
    if !task.trim().is_empty() {
        params["task_type"] = json!(task.trim());
    }
    st.set_explain_error("".into());
    st.set_explaining(true);
    ctx.call("tools:explain", methods::ROUTING_EXPLAIN, params);
}

/// Descrições das ferramentas nativas para a tela. O texto do daemon vai ao
/// modelo e fica em inglês; ferramentas MCP e novas usam o que o daemon mandar.
fn description_pt(name: &str) -> Option<&'static str> {
    Some(match name {
        "fs.read" => "Lê um arquivo de texto do workspace",
        "fs.list" => "Lista uma pasta do workspace",
        "fs.search" => "Procura um trecho nos arquivos de texto do workspace",
        "fs.write" => "Cria ou sobrescreve um arquivo de texto no workspace",
        "shell.exec" => "Roda um comando no shell, dentro do workspace",
        "http.get" => "Baixa uma URL e devolve o conteúdo como texto",
        "media.image_generate" => "Gera uma imagem e salva no workspace",
        "media.tts" => "Converte texto em fala e salva o áudio no workspace",
        "media.transcribe" => "Transcreve um arquivo de áudio do workspace",
        "media.describe_image" => "Descreve ou responde perguntas sobre uma imagem",
        "media.listen" => "Responde perguntas sobre um arquivo de áudio",
        "media.embed" => "Calcula embeddings de textos",
        "media.decide" => "Responde perguntas de decisão tipadas sobre um estado",
        "media.models" => "Lista os modelos de um provedor",
        "media.rerank" => "Reordena documentos pela relevância para uma consulta",
        "fs.edit" => "Substitui um trecho exato num arquivo do workspace",
        "fs.glob" => "Procura caminhos por padrão (curinga) no workspace",
        "skills.load" => "Carrega o corpo completo de uma skill pelo nome",
        "agent.spawn" => "Delega uma tarefa delimitada a um subagente (1 nível)",
        "headroom.retrieve" => "Recupera o original de uma saída comprimida",
        "memory.write" => "Acrescenta uma nota à memória de longo prazo",
        _ => return None,
    })
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    match (action, result) {
        ("list", Ok(v)) => {
            st.set_loading(false);
            let list: Vec<ToolSpec> = serde_json::from_value(v).unwrap_or_default();
            let rows: Vec<ToolRow> = list
                .iter()
                .map(|t| {
                    let (risk, level) = risk_of(&t.name);
                    ToolRow {
                        name: t.name.clone().into(),
                        description: description_pt(&t.name).unwrap_or(&t.description).into(),
                        risk: risk.into(),
                        risk_level: level.into(),
                    }
                })
                .collect();
            st.set_tools(ModelRc::new(VecModel::from(rows)));
        }
        ("config", Ok(v)) => {
            PROVIDERS.with(|ps| {
                *ps.borrow_mut() = v["providers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            });
            let routing = v["routing"].clone();
            LOADED.with(|l| *l.borrow_mut() = routing.clone());
            load_routing(ctx, &routing);
            let (labels, values) = chain_options(&v["providers"]);
            CHAIN_VALUES.with(|c| *c.borrow_mut() = values);
            let opts: Vec<slint::SharedString> =
                labels.into_iter().map(slint::SharedString::from).collect();
            st.set_chain_options(ModelRc::new(VecModel::from(opts)));
            st.set_chain_pick_index(0);
        }
        ("chain_models", Ok(v)) => apply_fetched_models(ctx, false, &v),
        ("decision_models", Ok(v)) => apply_fetched_models(ctx, true, &v),
        ("chain_models", Err(e)) => {
            st.set_models_hint(format!("Não foi possível buscar os modelos: {e}").into());
        }
        ("decision_models", Err(e)) => {
            st.set_models_hint(
                format!("Não foi possível buscar os modelos de decisão: {e}").into(),
            );
        }
        ("explain", Ok(v)) => {
            st.set_explaining(false);
            st.set_route(v["route"].as_str().unwrap_or("").into());
            st.set_source(v["source"].as_str().unwrap_or("").into());
            let conf = v["confidence"].as_f64().unwrap_or(0.0);
            st.set_confidence(format!("{:.0}%", conf * 100.0).into());
            let chain: Vec<String> = v["chain"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|t| {
                            format!(
                                "{}/{}",
                                t["provider"].as_str().unwrap_or(""),
                                t["model"].as_str().unwrap_or("")
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            st.set_chain(if chain.is_empty() {
                "(vazia)".into()
            } else {
                chain.join(" → ").into()
            });
            let detail = match &v["detail"] {
                Value::Null => String::new(),
                Value::Object(m) if m.is_empty() => String::new(),
                d => crate::fmt::short(&d.to_string(), 600),
            };
            st.set_detail(detail.into());
            st.set_explained(true);
        }
        ("explain", Err(e)) => {
            st.set_explaining(false);
            st.set_explained(false);
            st.set_explain_error(format!("Não foi possível explicar: {e}").into());
            ctx.play(Sfx::Error);
        }
        ("routing_saved", Ok(v)) => {
            let list = |k: &str| -> Vec<String> {
                v[k].as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str())
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let mut notes = vec!["Roteamento salvo e recarregado.".to_string()];
            let warnings = list("warnings");
            if !warnings.is_empty() {
                notes.push(format!("Avisos: {}", warnings.join(" · ")));
            }
            let restart = list("restart_required");
            if !restart.is_empty() {
                notes.push(format!(
                    "Exige reiniciar o daemon para valer: {}",
                    restart.join(", ")
                ));
            }
            st.set_routing_notice(notes.join(" ").into());
            ctx.call("tools:config", methods::CONFIG_GET, json!({}));
        }
        ("routing_saved", Err(e)) => {
            st.set_routing_error(format!("O daemon recusou: {e}").into());
            ctx.play(Sfx::Error);
        }
        (_, Err(e)) => {
            st.set_loading(false);
            st.set_error(format!("Não foi possível carregar: {e}").into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::risk_of;

    #[test]
    fn known_tools_have_their_policy_risk() {
        // Espelha as classes da política: leitura, escrita, shell.
        assert_eq!(risk_of("fs.glob"), ("leitura", "low"));
        assert_eq!(risk_of("skills.load"), ("leitura", "low"));
        assert_eq!(risk_of("fs.edit"), ("escrita em arquivo", "medium"));
        assert_eq!(risk_of("agent.spawn"), ("subagente delegado (shell)", "high"));
        assert_eq!(risk_of("fs.read"), ("leitura", "low"));
        assert_eq!(risk_of("qualquer.outra"), ("desconhecida", "high"));
    }
}

//! Ferramentas e roteamento: `tool.list` (com classe de risco), simulação de
//! rota (`routing.explain`) e edição das cadeias da seção `routing`
//! (`config.section_set`, preservando `rules` e `decision` como vieram).

use super::Reply;
use crate::sound::Sfx;
use crate::ui::{ToolRow, ToolsState};
use crate::{with, Ctx};
use kai_protocol::{methods, ToolSpec};
use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    /// Seção `routing` como veio do último `config.get` (para preservar o que
    /// a tela não edita: regras e roteador por decisão).
    static LOADED: RefCell<Value> = const { RefCell::new(Value::Null) };
    /// Valores "provedor/modelo" dos modelos configurados (paralelo aos rótulos).
    static CHAIN_VALUES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub fn wire(ctx: &Rc<Ctx>) {
    LOADED.with(|l| *l.borrow_mut() = Value::Null);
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
        "fs.read" | "fs.list" | "fs.search" | "fs.glob" | "skills.load" | "headroom.retrieve" => {
            ("leitura", "low")
        }
        "fs.write" | "fs.edit" => ("escrita em arquivo", "medium"),
        // Subagente roda outras ferramentas sob a mesma política: alto.
        "agent.spawn" => ("subagente autônomo", "high"),
        "memory.write" => ("escrita na memória", "medium"),
        "shell.exec" => ("comando no shell", "high"),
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

fn load_routing(ctx: &Ctx, routing: &Value) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    st.set_default_chain(chain_text(&routing["default"]).into());
    st.set_local_chain(chain_text(&routing["local_only"]).into());
    let rules = routing["rules"].as_array().map(|a| a.len()).unwrap_or(0);
    let decision = routing["decision"]["enabled"].as_bool().unwrap_or(false);
    st.set_routing_note(
        format!(
            "{rules} regra(s) por tipo de tarefa e o roteador por decisão ({}) são preservados \
             como estão no arquivo.",
            if decision { "ligado" } else { "desligado" }
        )
        .into(),
    );
}

fn revert_routing(ctx: &Ctx) {
    let routing = LOADED.with(|l| l.borrow().clone());
    load_routing(ctx, &routing);
    let ui = ctx.ui();
    ui.global::<ToolsState>().set_routing_error("".into());
}

fn save_routing(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let parsed = parse_chain(&st.get_default_chain())
        .and_then(|d| parse_chain(&st.get_local_chain()).map(|l| (d, l)));
    let (default, local) = match parsed {
        Ok(x) => x,
        Err(e) => {
            st.set_routing_error(e.into());
            return;
        }
    };
    let loaded = LOADED.with(|l| l.borrow().clone());
    let rules = loaded.get("rules").cloned().unwrap_or_else(|| json!([]));
    let decision = loaded.get("decision").cloned().unwrap_or(Value::Null);
    st.set_routing_error("".into());
    st.set_routing_notice("".into());
    ctx.call(
        "tools:routing_saved",
        methods::CONFIG_SECTION_SET,
        json!({
            "section": "routing",
            "value": {"default": default, "local_only": local, "rules": rules, "decision": decision},
        }),
    );
}

fn explain(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let mut params = json!({
        "prompt": st.get_prompt().as_str(),
        "local_only": st.get_local_only(),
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
        assert_eq!(risk_of("agent.spawn"), ("subagente autônomo", "high"));
        assert_eq!(risk_of("fs.read"), ("leitura", "low"));
        assert_eq!(risk_of("qualquer.outra"), ("desconhecida", "high"));
    }
}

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
    static SIMULATION: RefCell<Option<Simulation>> = const { RefCell::new(None) };
}

struct Simulation {
    params: Value,
    classifier: Value,
}

pub fn wire(ctx: &Rc<Ctx>) {
    LOADED.with(|l| *l.borrow_mut() = Value::Null);
    SIMULATION.with(|s| s.borrow_mut().take());
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, on_enter));
    let w = ctx.weak();
    st.on_explain(move || with(&w, explain));
    let w = ctx.weak();
    st.on_confirm_explain(move || with(&w, confirm_explain));
    let w = ctx.weak();
    st.on_invalidate_preview(move || {
        with(&w, |c| {
            c.ui().global::<ToolsState>().set_classifier("".into());
        })
    });
    let w = ctx.weak();
    st.on_save_routing(move || with(&w, save_routing));
    let w = ctx.weak();
    st.on_revert_routing(move || with(&w, revert_routing));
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
        "fs.read" | "fs.list" | "fs.search" | "headroom.retrieve" => ("leitura", "low"),
        "fs.write" => ("escrita em arquivo", "medium"),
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
    for (index, line) in text.lines().map(str::trim).enumerate() {
        if line.is_empty() {
            continue;
        }
        match line.split_once('/') {
            Some((p, m)) if !p.trim().is_empty() && !m.trim().is_empty() => {
                out.push(json!({"provider": p.trim(), "model": m.trim()}))
            }
            _ => {
                return Err(format!(
                    "Linha inválida ({}) — use provedor/modelo.",
                    index + 1
                ))
            }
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
    if st.get_saving_routing() {
        return;
    }
    let parsed = parse_chain(&st.get_default_chain())
        .map_err(|e| format!("Cadeia padrão: {e}"))
        .and_then(|d| {
            parse_chain(&st.get_local_chain())
                .map(|l| (d, l))
                .map_err(|e| format!("Cadeia somente local: {e}"))
        });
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
    st.set_saving_routing(true);
    st.set_classifier("".into());
    ctx.call(
        "tools:routing_saved",
        methods::CONFIG_SECTION_SET,
        json!({
            "section": "routing",
            "value": {"default": default, "local_only": local, "rules": rules, "decision": decision},
        }),
    );
}

fn simulation_params(ctx: &Ctx) -> Value {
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
    params
}

fn explain(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    if st.get_explaining() || !st.get_classifier().is_empty() {
        return;
    }
    let params = simulation_params(ctx);
    st.set_classifier("".into());
    st.set_explained(false);
    st.set_explain_error("".into());
    st.set_explaining(true);
    let local = params["local_only"] == true;
    SIMULATION.with(|s| {
        *s.borrow_mut() = Some(Simulation {
            params,
            classifier: Value::Null,
        })
    });
    if local {
        ctx.call("tools:simulation_status", methods::STATUS, json!({}));
    } else {
        preflight(ctx);
    }
}

fn preflight(ctx: &Ctx) {
    let params = SIMULATION.with(|s| {
        s.borrow().as_ref().map(|s| {
            let mut params = s.params.clone();
            params.as_object_mut().unwrap().remove("prompt");
            params["preflight"] = json!(true);
            params
        })
    });
    if let Some(params) = params {
        ctx.call("tools:preflight", methods::ROUTING_EXPLAIN, params);
    }
}

fn confirm_explain(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    if st.get_explaining() || st.get_classifier().is_empty() {
        return;
    }
    send_prompt(ctx);
}

fn send_prompt(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<ToolsState>();
    let params = SIMULATION.with(|s| s.borrow_mut().take());
    let Some(sim) = params else { return };
    st.set_classifier("".into());
    if sim.params != simulation_params(ctx) {
        st.set_explaining(false);
        st.set_explain_error("A entrada mudou. Verifique o destino novamente.".into());
        return;
    }
    let mut params = sim.params;
    st.set_result_mode(if params["local_only"] == true {
        "Simulação somente local".into()
    } else {
        "Simulação com configuração padrão".into()
    });
    params["expected_classifier"] = sim.classifier;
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
        }
        ("simulation_status", Ok(v)) if v["capabilities"]["local_only"] == true => preflight(ctx),
        ("simulation_status", Ok(_)) => {
            st.set_explaining(false);
            st.set_explain_error("O daemon não confirmou suporte a somente local. Atualize o daemon; o prompt não foi enviado.".into());
        }
        ("preflight", Ok(v)) => {
            let local = SIMULATION.with(|s| {
                s.borrow()
                    .as_ref()
                    .is_some_and(|s| s.params["local_only"] == true)
            });
            let classifier = &v["classifier"];
            let destination = classifier["provider"]
                .as_str()
                .zip(classifier["model"].as_str())
                .filter(|(provider, model)| !provider.is_empty() && !model.is_empty());
            if v["preflight"] != true
                || !v.as_object().is_some_and(|v| v.contains_key("classifier"))
                || (!classifier.is_null() && (destination.is_none() || local))
            {
                st.set_explaining(false);
                st.set_explain_error("O daemon não confirmou o destino com segurança. Atualize o daemon; o prompt não foi enviado.".into());
            } else if let Some((provider, model)) = destination {
                let matches_draft = SIMULATION.with(|s| {
                    s.borrow()
                        .as_ref()
                        .is_some_and(|s| s.params == simulation_params(ctx))
                });
                st.set_explaining(false);
                if matches_draft {
                    SIMULATION.with(|s| {
                        if let Some(sim) = s.borrow_mut().as_mut() {
                            sim.classifier = classifier.clone();
                        }
                    });
                    st.set_classifier(format!("{provider}/{model}").into());
                } else {
                    st.set_explain_error("A entrada mudou. Verifique o destino novamente.".into());
                }
            } else {
                send_prompt(ctx);
            }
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
                "Nenhuma rota viável".into()
            } else {
                chain.join(" → ").into()
            });
            let detail = if let Some(reason) = v["reason"].as_str().filter(|r| !r.is_empty()) {
                reason.to_string()
            } else {
                match &v["detail"] {
                    Value::Null => String::new(),
                    Value::Object(m) if m.is_empty() => String::new(),
                    d => d["reason"]
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| crate::fmt::short(&d.to_string(), 600)),
                }
            };
            st.set_detail(detail.into());
            st.set_explained(true);
        }
        ("explain" | "preflight" | "simulation_status", Err(e)) => {
            SIMULATION.with(|s| s.borrow_mut().take());
            st.set_explaining(false);
            st.set_explained(false);
            st.set_explain_error(
                if action == "simulation_status" {
                    format!("Não foi possível confirmar o suporte a somente local ({e}). O prompt não foi enviado; atualize o daemon.")
                } else {
                    format!("Não foi possível explicar: {e}")
                }
                .into(),
            );
            ctx.play(Sfx::Error);
        }
        ("routing_saved", Ok(v)) => {
            st.set_saving_routing(false);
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
            let mut notes = vec!["Roteamento salvo.".to_string()];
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
            st.set_saving_routing(false);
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

//! Ferramentas e roteamento: lista de ferramentas com risco, explicação de
//! rota e edição das cadeias de roteamento (config.section_set).

mod common;
use common::{daemon_with_session, press, type_into, H};
use i_slint_backend_testing::ElementHandle;
use kai_gui::ui::ToolsState;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;
use std::rc::Rc;

fn routing() -> Value {
    json!({
        "default": [{"provider": "openai", "model": "gpt-x"},
                    {"provider": "openrouter", "model": "anthropic/claude-y"}],
        "local_only": [{"provider": "local", "model": "llama"}],
        "rules": [{"task_type": "code", "needs_tools": null,
                   "chain": [{"provider": "openai", "model": "gpt-code"}]}],
        "decision": null
    })
}

type Over = Rc<RefCell<Box<dyn Fn(&kai_gui::backend::Call) -> Option<Result<Value, String>>>>>;

fn open() -> (H, Over) {
    let h = H::new();
    let over: Over = Rc::new(RefCell::new(Box::new(|_| None)));
    let o = over.clone();
    h.fake.respond_with(move |c| {
        if let Some(r) = (o.borrow())(c) {
            return r;
        }
        match c.method.as_str() {
            "tool.list" => Ok(json!([
                {"name": "fs.read", "description": "Lê um arquivo", "schema": {}},
                {"name": "shell.exec", "description": "Executa um comando", "schema": {}},
                {"name": "mcp:git:status", "description": "Status do git", "schema": {}}
            ])),
            "config.get" => Ok(json!({
                "providers": [
                    {"name": "openai", "kind": "openai", "model": "gpt-x",
                     "models": [{"id": "gpt-x"}, {"id": "gpt-y"}]},
                    {"name": "openrouter", "kind": "openrouter", "model": "anthropic/claude-y",
                     "models": [{"id": "anthropic/claude-y"}]},
                    {"name": "local", "kind": "ollama", "model": "llama", "models": []},
                ],
                "routing": routing()
            })),
            "media.models" => Ok(json!({
                "provider": "openrouter", "count": 2,
                "models": [{"id": "typesafe/jev-0"}, {"id": "anthropic/claude-y"}]
            })),
            "routing.explain" => Ok(json!({
                "route": "rules", "source": "rules", "confidence": 0.75,
                "chain": [{"provider": "openai", "model": "gpt-x"},
                          {"provider": "local", "model": "llama"}],
                "detail": {"why": "regra padrão"}
            })),
            "config.section_set" => {
                Ok(json!({"ok": true, "reloaded": true, "warnings": [], "restart_required": []}))
            }
            _ => daemon_with_session()(c),
        }
    });
    // Janela alta: os testes só alcançam o que está dentro da área visível
    // (as quatro seções do roteamento passam de uma tela).
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 5200.0));
    h.connect();
    h.ctx.navigate("tools");
    h.settle();
    (h, over)
}

/// Aciona o interruptor (e não o texto) com esse rótulo.
fn toggle(h: &H, label: &str) {
    let sw = ElementHandle::find_by_accessible_label(&h.ui, label)
        .find(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Switch))
        .unwrap_or_else(|| panic!("interruptor {label}"));
    sw.invoke_accessible_default_action();
}

fn st(h: &H) -> ToolsState<'_> {
    h.ui.global::<ToolsState>()
}

#[test]
fn entering_lists_tools_with_risk() {
    let (h, _) = open();
    let tools: Vec<_> = st(&h).get_tools().iter().collect();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0].name, "fs.read");
    // Ferramentas nativas ganham descrição em português; as demais mantêm a do daemon.
    assert_eq!(tools[0].description, "Lê um arquivo de texto do workspace");
    assert_eq!(tools[2].description, "Status do git");
    assert_eq!(tools[0].risk_level, "low");
    assert_eq!(tools[1].risk_level, "high");
    assert!(tools[1].risk.contains("shell"));
    assert_eq!(tools[2].risk_level, "high");
    assert!(tools[2].risk.contains("MCP"));
}

#[test]
fn entering_loads_routing_chains_as_text() {
    let (h, _) = open();
    assert_eq!(
        st(&h).get_default_chain(),
        "openai/gpt-x\nopenrouter/anthropic/claude-y"
    );
    assert_eq!(st(&h).get_local_chain(), "local/llama");
    assert!(st(&h).get_routing_note().contains("1 regra"));
}

#[test]
fn refresh_reloads() {
    let (h, _) = open();
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(h.fake.methods(), vec!["tool.list", "config.get"]);
}

#[test]
fn tool_list_error_is_shown() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| (c.method == "tool.list").then(|| Err("falhou".into())));
    press(&h.ui, "Atualizar");
    h.settle();
    assert!(st(&h).get_error().contains("falhou"));
}

#[test]
fn explain_sends_prompt_and_flags_and_shows_route() {
    let (h, _) = open();
    type_into(&h.ui, "Prompt para simular", "refatore o módulo x");
    toggle(&h, "Somente local");
    press(&h.ui, "Explicar rota");
    h.settle();
    let p = h.fake.last("routing.explain").unwrap().params;
    assert_eq!(p["prompt"], "refatore o módulo x");
    assert_eq!(p["local_only"], true);
    let s = st(&h);
    assert!(s.get_explained());
    assert_eq!(s.get_route(), "rules");
    assert_eq!(s.get_source(), "rules");
    assert_eq!(s.get_confidence(), "75%");
    assert_eq!(s.get_chain(), "openai/gpt-x → local/llama");
    assert!(s.get_detail().contains("regra padrão"));
}

#[test]
fn explain_with_task_type() {
    let (h, _) = open();
    type_into(&h.ui, "Prompt para simular", "oi");
    type_into(&h.ui, "Tipo de tarefa", "code");
    press(&h.ui, "Explicar rota");
    h.settle();
    let p = h.fake.last("routing.explain").unwrap().params;
    assert_eq!(p["task_type"], "code");
    assert_eq!(p["local_only"], false);
}

#[test]
fn explain_error_is_shown() {
    let (h, over) = open();
    *over.borrow_mut() =
        Box::new(|c| (c.method == "routing.explain").then(|| Err("sem provedores".into())));
    type_into(&h.ui, "Prompt para simular", "oi");
    press(&h.ui, "Explicar rota");
    h.settle();
    assert!(st(&h).get_explain_error().contains("sem provedores"));
    assert!(!st(&h).get_explained());
}

#[test]
fn save_routing_sends_whole_section_preserving_rules() {
    let (h, _) = open();
    type_into(
        &h.ui,
        "Cadeia padrão",
        "openrouter/anthropic/claude-y\n\n openai/gpt-x ",
    );
    type_into(&h.ui, "Cadeia somente local", "");
    h.fake.clear();
    press(&h.ui, "Salvar roteamento");
    h.settle();
    let p = h.fake.last("config.section_set").unwrap().params;
    assert_eq!(p["section"], "routing");
    assert_eq!(
        p["value"]["default"],
        json!([{"provider": "openrouter", "model": "anthropic/claude-y"},
               {"provider": "openai", "model": "gpt-x"}])
    );
    assert_eq!(p["value"]["local_only"], json!([]));
    // Regras vêm do config.get, intactas; a decisão sai do estado da tela
    // (desligada e sem categorias, como estava).
    assert_eq!(p["value"]["rules"], routing()["rules"]);
    assert_eq!(p["value"]["decision"]["enabled"], false);
    assert_eq!(p["value"]["decision"]["routes"], json!([]));
    // Recarrega depois de salvar.
    assert!(h.fake.methods().contains(&"config.get".to_string()));
}

#[test]
fn invalid_chain_line_is_refused_locally() {
    let (h, _) = open();
    type_into(&h.ui, "Cadeia padrão", "só-um-nome");
    h.fake.clear();
    press(&h.ui, "Salvar roteamento");
    h.settle();
    assert!(h.fake.last("config.section_set").is_none());
    assert!(st(&h).get_routing_error().contains("só-um-nome"));
}

#[test]
fn save_routing_refusal_and_restart_are_shown() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "config.section_set").then(|| Err("valor inválido para routing: x".into()))
    });
    press(&h.ui, "Salvar roteamento");
    h.settle();
    assert!(st(&h).get_routing_error().contains("valor inválido"));

    *over.borrow_mut() = Box::new(|c| {
        (c.method == "config.section_set").then(|| {
            Ok(json!({"ok": true, "reloaded": true, "warnings": ["w1"],
                      "restart_required": ["routing"]}))
        })
    });
    press(&h.ui, "Salvar roteamento");
    h.settle();
    assert_eq!(st(&h).get_routing_error(), "");
    assert!(st(&h).get_routing_notice().contains("w1"));
    assert!(st(&h).get_routing_notice().contains("reiniciar"));
}

#[test]
fn revert_routing_restores_loaded_text() {
    let (h, _) = open();
    type_into(&h.ui, "Cadeia padrão", "x/y");
    press(&h.ui, "Desfazer alterações do roteamento");
    assert_eq!(
        st(&h).get_default_chain(),
        "openai/gpt-x\nopenrouter/anthropic/claude-y"
    );
}

#[test]
fn chain_builder_appends_configured_model_without_duplicates() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "config.get").then(|| {
            Ok(json!({
                "providers": [
                    {"name": "openai", "model": "gpt-x", "models": [
                        {"id": "gpt-x", "context": 128000,
                         "price_prompt": 0.000003, "price_completion": 0.000015}]},
                    {"name": "local", "model": "llama", "models": []}
                ],
                "routing": routing()
            }))
        })
    });
    press(&h.ui, "Atualizar");
    h.settle();
    let opts: Vec<String> = st(&h)
        .get_chain_options()
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(opts.len(), 2, "{opts:?}");
    assert!(opts[0].contains("ctx 128000"), "{}", opts[0]);
    assert!(opts[0].contains("US$ 3,00/15,00 por 1M"), "{}", opts[0]);
    // local/llama ainda não está na cadeia padrão: anexa uma vez só.
    st(&h).set_chain_pick_index(1);
    st(&h).invoke_add_to_default_chain();
    assert!(st(&h).get_default_chain().contains("local/llama"));
    let before = st(&h).get_default_chain().to_string();
    st(&h).invoke_add_to_default_chain();
    assert_eq!(st(&h).get_default_chain().as_str(), before.as_str());
    // E para a local funciona igual.
    st(&h).invoke_add_to_local_chain();
    assert!(st(&h).get_local_chain().contains("local/llama"));
}

#[test]
fn risk_covers_new_tools_like_the_policy() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "tool.list").then(|| {
            Ok(json!([
                {"name": "fs.edit", "description": "edita", "schema": {}},
                {"name": "fs.glob", "description": "busca", "schema": {}},
                {"name": "skills.load", "description": "skill", "schema": {}},
                {"name": "agent.spawn", "description": "delega", "schema": {}}
            ]))
        })
    });
    press(&h.ui, "Atualizar");
    h.settle();
    let tools: Vec<_> = st(&h).get_tools().iter().collect();
    assert_eq!(tools[0].risk_level, "medium");
    assert!(tools[0].risk.contains("escrita"));
    assert_eq!(tools[1].risk_level, "low");
    assert_eq!(tools[2].risk_level, "low");
    // agent.spawn é Shell na política do daemon.
    assert_eq!(tools[3].risk_level, "high");
}

#[test]
fn category_flow_builds_decision_route_and_saves() {
    let (h, _) = open();
    let s = st(&h);
    // Dropdowns vêm dos provedores/modelos declarados do config.get.
    let providers: Vec<String> = s.get_provider_options().iter().map(|v| v.to_string()).collect();
    assert_eq!(providers, vec!["openai", "openrouter", "local"]);
    // Cria categoria pela seção 2: nome, descrição e cadeia montada.
    type_into(&h.ui, "Nome da categoria", "codigo");
    type_into(&h.ui, "Descrição da categoria", "editar código e rodar testes");
    s.set_chain_provider_value("openai".into());
    s.set_chain_model_index(1);
    s.set_chain_model_value("gpt-y".into());
    press(&h.ui, "Adicionar modelo à cadeia");
    h.settle();
    press(&h.ui, "Salvar categoria");
    h.settle();
    let cats: Vec<_> = s.get_categories().iter().collect();
    assert_eq!(cats.len(), 1);
    assert_eq!(cats[0].name, "codigo");
    assert!(cats[0].detail.contains("openai/gpt-y"), "{}", cats[0].detail);
    assert_eq!(s.get_category_error(), "");

    // Liga o julgador com preset de confiança e salva a seção inteira.
    s.set_decision_enabled(true);
    s.set_decision_provider_value("openai".into());
    s.set_decision_model_value("gpt-x".into());
    s.set_decision_confidence_index(0);
    h.fake.clear();
    press(&h.ui, "Salvar roteamento");
    h.settle();
    let p = h.fake.last("config.section_set").expect("section_set").params;
    assert_eq!(p["value"]["decision"]["enabled"], true);
    assert_eq!(p["value"]["decision"]["provider"], "openai");
    assert_eq!(p["value"]["decision"]["model"], "gpt-x");
    assert_eq!(p["value"]["decision"]["min_confidence"], 0.8);
    assert_eq!(p["value"]["decision"]["cache_secs"], 300);
    assert!(p["value"]["decision"]["fallback_route"].is_null());
    let routes = p["value"]["decision"]["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0]["name"], "codigo");
    assert_eq!(routes[0]["description"], "editar código e rodar testes");
    assert_eq!(
        routes[0]["chain"],
        json!([{"provider": "openai", "model": "gpt-y"}])
    );
}

#[test]
fn category_validation_duplicate_and_empty_chain() {
    let (h, _) = open();
    let s = st(&h);
    // Sem cadeia: recusa local com mensagem clara.
    type_into(&h.ui, "Nome da categoria", "chat");
    type_into(&h.ui, "Descrição da categoria", "conversa simples");
    press(&h.ui, "Salvar categoria");
    h.settle();
    assert!(s.get_category_error().contains("ao menos um modelo"), "{}", s.get_category_error());
    assert_eq!(s.get_categories().iter().count(), 0);

    s.set_chain_provider_value("local".into());
    s.set_chain_model_value("llama".into());
    press(&h.ui, "Adicionar modelo à cadeia");
    press(&h.ui, "Salvar categoria");
    h.settle();
    assert_eq!(s.get_categories().iter().count(), 1);

    // Duplicada (outra caixa conta igual).
    press(&h.ui, "Nova categoria");
    type_into(&h.ui, "Nome da categoria", "CHAT");
    type_into(&h.ui, "Descrição da categoria", "outra conversa");
    press(&h.ui, "Adicionar modelo à cadeia");
    press(&h.ui, "Salvar categoria");
    h.settle();
    assert!(s.get_category_error().contains("Já existe"), "{}", s.get_category_error());
    assert_eq!(s.get_categories().iter().count(), 1);
}

#[test]
fn fetch_decision_models_populates_dropdown() {
    let (h, _) = open();
    let s = st(&h);
    s.set_decision_provider_value("openrouter".into());
    press(&h.ui, "Buscar modelos de decisão");
    h.settle();
    let p = h.fake.last("media.models").expect("media.models").params;
    assert_eq!(p["provider"], "openrouter");
    assert_eq!(p["modality"], "decisions");
    let models: Vec<String> = s
        .get_decision_model_options()
        .iter()
        .map(|v| v.to_string())
        .collect();
    assert!(models.contains(&"typesafe/jev-0".to_string()), "{models:?}");
    assert!(s.get_models_hint().contains("2 modelo"), "{}", s.get_models_hint());
}

#[test]
fn explain_sends_modality_flags() {
    let (h, _) = open();
    type_into(&h.ui, "Prompt para simular", "descreva esta imagem");
    toggle(&h, "Tem imagem de entrada");
    press(&h.ui, "Explicar rota");
    h.settle();
    let p = h.fake.last("routing.explain").unwrap().params;
    assert_eq!(p["needs_vision"], true);
    assert_eq!(p["needs_tools"], true);
    assert_eq!(p["needs_audio_input"], false);
}

#[test]
fn narrow_layout_keeps_every_control() {
    let (h, _) = open();
    h.ui.window()
        .set_size(slint::LogicalSize::new(600.0, 6400.0));
    for label in [
        "Explicar rota",
        "Salvar roteamento",
        "Cadeia padrão",
        "Nome da categoria",
        "Salvar categoria",
        "Ferramentas disponíveis",
    ] {
        assert!(common::exists(&h.ui, label), "{label}");
    }
}

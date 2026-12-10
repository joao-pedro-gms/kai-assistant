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
            "config.get" => Ok(json!({"providers": [], "routing": routing()})),
            "daemon.status" => Ok(json!({"capabilities": {"local_only": true}})),
            "routing.explain" if c.params["preflight"] == true => Ok(json!({
                "preflight": true, "classifier": null
            })),
            "routing.explain" => Ok(json!({
                "route": "rules", "source": "rules", "confidence": 0.75,
                "chain": [{"provider": "local", "model": "llama"}],
                "detail": {"why": "regra padrão"}
            })),
            "config.section_set" => {
                Ok(json!({"ok": true, "reloaded": true, "warnings": [], "restart_required": []}))
            }
            _ => daemon_with_session()(c),
        }
    });
    // Janela alta: os testes só alcançam o que está dentro da área visível.
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 1600.0));
    // Sem assistente no connect: a tela é o alvo do teste, não o onboarding.
    h.ctx.prefs.borrow_mut().onboarding_done = true;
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
    assert_eq!(s.get_chain(), "local/llama");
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
    // Regras e decisão vêm do config.get, intactas.
    assert_eq!(p["value"]["rules"], routing()["rules"]);
    assert!(p["value"]["decision"].is_null());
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
    assert!(st(&h)
        .get_routing_error()
        .contains("Cadeia padrão: Linha inválida (1)"));
}

#[test]
fn classifier_is_disclosed_before_any_prompt_and_confirmation_sends_once() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "routing.explain" && c.params["preflight"] == true).then(|| {
            Ok(json!({
                "preflight": true, "classifier": {"provider": "mock", "model": "classifier"}
            }))
        })
    });
    let s = st(&h);
    s.set_prompt("texto de teste".into());
    h.fake.clear();
    s.invoke_explain();
    s.invoke_explain();
    h.settle();
    assert_eq!(h.fake.methods(), vec!["routing.explain"]);
    assert!(h
        .fake
        .last("routing.explain")
        .unwrap()
        .params
        .get("prompt")
        .is_none());
    assert_eq!(s.get_classifier(), "mock/classifier");
    press(&h.ui, "Consultar classificador");
    s.invoke_confirm_explain();
    h.settle();
    assert_eq!(h.fake.methods(), vec!["routing.explain", "routing.explain"]);
    let call = h.fake.last("routing.explain").unwrap();
    assert_eq!(call.params["prompt"], "texto de teste");
    assert_eq!(
        call.params["expected_classifier"],
        json!({"provider": "mock", "model": "classifier"})
    );
}

#[test]
fn legacy_daemon_does_not_receive_prompt() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| match c.method.as_str() {
        "daemon.status" | "routing.explain" => Some(Ok(json!({"source": "rules"}))),
        _ => None,
    });
    let s = st(&h);
    s.set_prompt("texto de teste".into());
    s.set_local_only(true);
    h.fake.clear();
    s.invoke_explain();
    h.settle();
    assert_eq!(h.fake.methods(), vec!["daemon.status"]);
    assert!(s.get_explain_error().contains("não foi enviado"));
    s.set_local_only(false);
    s.invoke_explain();
    h.settle();
    assert!(h
        .fake
        .last("routing.explain")
        .unwrap()
        .params
        .get("prompt")
        .is_none());
    assert!(!s.get_explained());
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
fn narrow_layout_keeps_every_control() {
    let (h, _) = open();
    h.ui.window()
        .set_size(slint::LogicalSize::new(600.0, 2400.0));
    for label in [
        "Explicar rota",
        "Salvar roteamento",
        "Cadeia padrão",
        "Ferramentas disponíveis",
    ] {
        assert!(common::exists(&h.ui, label), "{label}");
    }
}

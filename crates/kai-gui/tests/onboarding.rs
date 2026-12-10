//! Onboarding: daemon → provedor → chave → teste → primeira resposta →
//! concluir. Pode ser pulado; a chave só vai em secret.set e é limpa.

mod common;
use common::{daemon_with_session, exists, press, type_into, H};
use kai_gui::sound::Sfx;
use kai_gui::ui::{AppState, ChatState, OnboardingState};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};

const KEY: &str = "sk-SEGREDO-123";

fn presets() -> Value {
    json!([
        {"id": "openai", "protocol": "openai", "base_url": "https://api.openai.com/v1",
         "key_envs": ["OPENAI_API_KEY"], "auth": "bearer", "secret_name": "openai",
         "secret_configured": false},
        {"id": "gemini", "protocol": "openai", "base_url": "https://g",
         "key_envs": [], "auth": "bearer", "secret_name": "gemini",
         "secret_configured": true},
        {"id": "mock", "protocol": "mock", "base_url": "", "key_envs": [], "auth": "none",
         "secret_name": "", "secret_configured": false}
    ])
}

fn only_mock() -> Value {
    json!({"providers": [{"name": "mock", "kind": "mock", "api_key_ref": ""}],
           "routing": {"default": [{"provider": "mock", "model": "mock"}], "local_only": [], "rules": []}})
}

fn daemon(c: &kai_gui::backend::Call) -> Result<Value, String> {
    Ok(match c.method.as_str() {
        "config.get" => only_mock(),
        "provider.presets" => presets(),
        "secret.set" => json!({"ok": true, "configured": true, "warnings": []}),
        "config.provider_upsert" | "config.section_set" => {
            json!({"ok": true, "reloaded": true, "warnings": [], "restart_required": []})
        }
        "provider.test" => {
            json!({"ok": true, "latency_ms": 120, "detail": "3 modelo(s) listado(s)"})
        }
        _ => daemon_with_session()(c)?,
    })
}

fn ob(h: &H) -> OnboardingState<'_> {
    h.ui.global::<OnboardingState>()
}

fn opened() -> H {
    let h = H::new();
    h.fake.respond_with(daemon);
    h.connect();
    assert!(h.ui.global::<AppState>().get_onboarding_open());
    h
}

fn no_secret_leak(h: &H) {
    let toast = h.ui.global::<AppState>().get_toast().to_string();
    assert!(!toast.contains(KEY), "toast vazou o segredo");
    assert!(!ob(h).get_error().contains(KEY), "erro vazou o segredo");
    assert!(!ob(h).get_info().contains(KEY), "info vazou o segredo");
    assert_eq!(ob(h).get_key(), "");
}

#[test]
fn opens_on_first_connection_without_a_real_provider() {
    let h = opened();
    assert_eq!(ob(&h).get_step(), 0);
    assert!(exists(&h.ui, "Pular o assistente"));
}

#[test]
fn does_not_open_when_already_done() {
    let h = H::new();
    h.ctx.prefs.borrow_mut().onboarding_done = true;
    h.fake.respond_with(daemon);
    h.connect();
    assert!(!h.ui.global::<AppState>().get_onboarding_open());
}

#[test]
fn does_not_open_with_a_real_provider_or_unknown_reply() {
    for cfg in [
        json!({"providers": [{"name": "or", "kind": "openrouter"}]}),
        json!({"ok": true}),
    ] {
        let h = H::new();
        let c2 = cfg.clone();
        h.fake.respond_with(move |c| match c.method.as_str() {
            "config.get" => Ok(c2.clone()),
            _ => daemon(c),
        });
        h.connect();
        assert!(
            !h.ui.global::<AppState>().get_onboarding_open(),
            "abriu com {cfg}"
        );
    }
}

#[test]
fn full_flow_reaches_a_real_reply_and_finishes() {
    let h = opened();
    press(&h.ui, "Continuar");
    h.settle();
    assert_eq!(ob(&h).get_step(), 1);
    assert_eq!(ob(&h).get_presets().row_count(), 3);

    press(&h.ui, "Escolher provedor openai");
    assert_eq!(ob(&h).get_chosen(), "openai");
    type_into(&h.ui, "Modelo", "gpt-4o-mini");
    press(&h.ui, "Continuar");
    h.settle();
    assert_eq!(ob(&h).get_step(), 2);

    type_into(&h.ui, "Chave de API", KEY);
    h.fake.clear();
    press(&h.ui, "Salvar chave");
    h.settle();
    let set = h.fake.last("secret.set").unwrap();
    assert_eq!(set.params, json!({"name": "openai", "value": KEY}));
    let up = h.fake.last("config.provider_upsert").unwrap();
    assert_eq!(
        up.params,
        json!({"provider": {"name": "openai", "kind": "openai",
            "api_key": "secret://openai", "model": "gpt-4o-mini"}})
    );
    // a rota padrão só tinha o mock: passa a usar o provedor novo
    let route = h.fake.last("config.section_set").unwrap();
    assert_eq!(route.params["section"], "routing");
    assert_eq!(
        route.params["value"]["default"],
        json!([{"provider": "openai", "model": "gpt-4o-mini"}])
    );
    // o segredo não aparece em nenhuma outra chamada
    for c in h
        .fake
        .calls
        .borrow()
        .iter()
        .filter(|c| c.method != "secret.set")
    {
        assert!(!c.params.to_string().contains(KEY), "{} vazou", c.method);
    }
    no_secret_leak(&h);
    assert_eq!(ob(&h).get_step(), 3);

    press(&h.ui, "Testar conexão");
    h.settle();
    assert_eq!(
        h.fake.last("provider.test").unwrap().params,
        json!({"name": "openai"})
    );
    assert!(ob(&h).get_test_ok());
    assert!(ob(&h).get_test_detail().contains("3 modelo(s)"));
    press(&h.ui, "Continuar");
    assert_eq!(ob(&h).get_step(), 4);

    press(&h.ui, "Enviar mensagem de teste");
    h.settle();
    let send = h.fake.last("session.send").expect("session.send");
    let demo = send.params["session_id"].as_str().unwrap().to_string();
    assert_eq!(demo, "s2", "a demonstração usa a sessão que ela criou");
    assert_eq!(ob(&h).get_step(), 4);
    h.event(
        &demo,
        "run.finished",
        json!({"run_id": "r1", "text": "Funcionando!"}),
    );
    assert_eq!(ob(&h).get_step(), 5);
    assert_eq!(ob(&h).get_reply(), "Funcionando!");

    press(&h.ui, "Concluir");
    assert!(!h.ui.global::<AppState>().get_onboarding_open());
    assert!(h.ctx.prefs.borrow().onboarding_done);
    no_secret_leak(&h);
}

#[test]
fn secret_error_clears_the_field_and_never_echoes_it() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "secret.set" => Err("secret-tool store falhou (status 1)".into()),
        _ => daemon(c),
    });
    h.connect();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor openai");
    press(&h.ui, "Continuar");
    type_into(&h.ui, "Chave de API", KEY);
    press(&h.ui, "Salvar chave");
    h.settle();
    assert!(ob(&h).get_error().contains("secret-tool"));
    assert!(h.fake.last("config.provider_upsert").is_none());
    assert_eq!(ob(&h).get_step(), 2);
    no_secret_leak(&h);
}

#[test]
fn existing_secret_can_be_reused_without_typing() {
    let h = opened();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor gemini");
    press(&h.ui, "Continuar");
    assert_eq!(ob(&h).get_step(), 2);
    press(&h.ui, "Usar a chave já guardada");
    h.settle();
    assert!(h.fake.last("secret.set").is_none());
    let up = h.fake.last("config.provider_upsert").unwrap();
    assert_eq!(up.params["provider"]["api_key"], "secret://gemini");
    // sem modelo informado, a rota não é alterada
    assert!(h.fake.last("config.section_set").is_none());
    assert_eq!(ob(&h).get_step(), 3);
}

#[test]
fn mock_preset_skips_the_key_step() {
    let h = opened();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor mock");
    press(&h.ui, "Continuar");
    h.settle();
    let up = h.fake.last("config.provider_upsert").unwrap();
    assert_eq!(
        up.params,
        json!({"provider": {"name": "mock", "kind": "mock"}})
    );
    assert_eq!(ob(&h).get_step(), 3);
}

#[test]
fn continue_needs_a_chosen_provider() {
    let h = opened();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Continuar");
    assert_eq!(ob(&h).get_step(), 1);
}

#[test]
fn failed_test_shows_detail_and_blocks_continue() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "provider.test" => Ok(json!({"ok": false, "latency_ms": 40, "detail": "HTTP 401"})),
        _ => daemon(c),
    });
    h.connect();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor mock");
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Testar conexão");
    h.settle();
    assert!(!ob(&h).get_test_ok());
    assert!(ob(&h).get_error().contains("HTTP 401"));
    press(&h.ui, "Continuar");
    assert_eq!(ob(&h).get_step(), 3);
}

#[test]
fn run_error_keeps_the_reply_step() {
    let h = opened();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor mock");
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Testar conexão");
    h.settle();
    press(&h.ui, "Continuar");
    press(&h.ui, "Enviar mensagem de teste");
    h.settle();
    let demo = h.fake.last("session.send").unwrap().params["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    h.event(
        &demo,
        "run.error",
        json!({"run_id": "r1", "error": "sem crédito"}),
    );
    assert_eq!(ob(&h).get_step(), 4);
    assert!(ob(&h).get_error().contains("sem crédito"));
}

#[test]
fn back_returns_to_the_previous_step() {
    let h = opened();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor openai");
    press(&h.ui, "Continuar");
    assert_eq!(ob(&h).get_step(), 2);
    press(&h.ui, "Voltar");
    assert_eq!(ob(&h).get_step(), 1);
}

#[test]
fn skip_closes_and_remembers() {
    let h = opened();
    press(&h.ui, "Pular o assistente");
    assert!(!h.ui.global::<AppState>().get_onboarding_open());
    assert!(h.ctx.prefs.borrow().onboarding_done);
}

#[test]
fn daemon_step_offers_to_start_the_daemon_when_offline() {
    let h = H::new();
    kai_gui::screens::onboarding::open(&h.ctx);
    assert!(h.ui.global::<AppState>().get_onboarding_open());
    assert_eq!(ob(&h).get_step(), 0);
    press(&h.ui, "Continuar");
    assert_eq!(ob(&h).get_step(), 0, "sem daemon não avança");
    press(&h.ui, "Iniciar o daemon");
    assert!(h.fake.methods().contains(&"local.start_daemon".to_string()));
}

#[test]
fn send_first_session_send_error_clears_busy_and_shows_error_in_modal() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "session.send" => Err("provedor offline".into()),
        _ => daemon(c),
    });
    h.connect();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor mock");
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Testar conexão");
    h.settle();
    press(&h.ui, "Continuar");
    h.fake.clear();

    press(&h.ui, "Enviar mensagem de teste");
    h.settle();

    let send_call = h.fake.last("session.send").expect("session.send");
    assert!(
        send_call.tag.starts_with("onboarding:"),
        "tag inesperada: {}",
        send_call.tag
    );
    assert_eq!(ob(&h).get_step(), 4);
    assert!(!ob(&h).get_busy(), "busy não pode ficar travado");
    assert!(ob(&h).get_error().contains("provedor offline"));
    assert_eq!(ob(&h).get_info(), "");
    assert_eq!(h.ui.global::<ChatState>().get_error(), "");
    assert!(h.played().contains(&Sfx::Error));
}

#[test]
fn send_first_session_create_error_clears_busy_and_shows_error_in_modal() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "session.list" => Ok(json!([])),
        "session.create" => Err("disco cheio".into()),
        _ => daemon(c),
    });
    h.connect();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor mock");
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Testar conexão");
    h.settle();
    press(&h.ui, "Continuar");
    h.fake.clear();

    press(&h.ui, "Enviar mensagem de teste");
    h.settle();

    let create_call = h.fake.last("session.create").expect("session.create");
    assert!(
        create_call.tag.starts_with("onboarding:"),
        "tag inesperada: {}",
        create_call.tag
    );
    assert_eq!(ob(&h).get_step(), 4);
    assert!(!ob(&h).get_busy(), "busy não pode ficar travado");
    assert!(ob(&h).get_error().contains("disco cheio"));
    assert_eq!(ob(&h).get_info(), "");
    assert_eq!(h.ui.global::<ChatState>().get_error(), "");
    assert!(h.played().contains(&Sfx::Error));
}

#[test]
fn keep_key_clears_any_typed_secret_from_state() {
    let h = opened();
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor gemini");
    press(&h.ui, "Continuar");
    assert_eq!(ob(&h).get_step(), 2);

    type_into(&h.ui, "Chave de API", KEY);
    assert_eq!(ob(&h).get_key(), KEY);
    press(&h.ui, "Usar a chave já guardada");
    h.settle();
    assert_eq!(ob(&h).get_step(), 3);
    no_secret_leak(&h);
}

// ------------------------------------------------------------- UX08 / IM08 --

/// Fluxo até o passo da primeira resposta, sem passar pelo envio.
fn at_reply_step(h: &H) {
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Escolher provedor mock");
    press(&h.ui, "Continuar");
    h.settle();
    press(&h.ui, "Testar conexão");
    h.settle();
    press(&h.ui, "Continuar");
    assert_eq!(ob(h).get_step(), 4);
}

#[test]
fn demo_shows_its_destination_and_uses_a_dedicated_session() {
    let h = opened();
    at_reply_step(&h);
    assert_eq!(ob(&h).get_demo_title(), "Demonstração do onboarding");
    assert!(ob(&h).get_demo_prompt().contains("funcionando"));
    h.fake.clear();
    press(&h.ui, "Enviar mensagem de teste");
    h.settle();
    let create = h.fake.last("session.create").expect("session.create");
    assert_eq!(create.params["title"], "Demonstração do onboarding");
    let send = h.fake.last("session.send").expect("session.send");
    assert_eq!(
        send.params["session_id"], "s2",
        "não pode usar a conversa corrente (s1)"
    );
    assert_ne!(send.params["session_id"], "s1");
}

#[test]
fn event_of_another_run_does_not_finish_the_demo() {
    let h = opened();
    at_reply_step(&h);
    press(&h.ui, "Enviar mensagem de teste");
    h.settle();
    h.event(
        "s2",
        "run.finished",
        json!({"run_id": "outra", "text": "x"}),
    );
    assert_eq!(ob(&h).get_step(), 4, "run de outro id é ignorada");
    h.event("s2", "run.finished", json!({"run_id": "r1", "text": "ok"}));
    assert_eq!(ob(&h).get_step(), 5);
    assert_eq!(ob(&h).get_reply(), "ok");
}

#[test]
fn closing_during_create_leaves_no_pending_send() {
    let h = opened();
    at_reply_step(&h);
    h.fake.clear();
    press(&h.ui, "Enviar mensagem de teste");
    // Fecha antes de o daemon responder à criação.
    press(&h.ui, "Pular o assistente");
    h.settle();
    assert!(!h.ui.global::<AppState>().get_onboarding_open());
    assert!(
        h.fake.last("session.send").is_none(),
        "retorno tardio de create não pode disparar envio"
    );
}

#[test]
fn cancel_asks_the_current_run_and_closure_offers_retry() {
    let h = opened();
    at_reply_step(&h);
    press(&h.ui, "Enviar mensagem de teste");
    h.settle();
    assert!(ob(&h).get_can_cancel());
    press(&h.ui, "Cancelar");
    h.settle();
    let cancel = h.fake.last("session.cancel").expect("session.cancel");
    assert_eq!(cancel.params["run_id"], "r1");
    assert!(!ob(&h).get_can_cancel());
    h.event(
        "s2",
        "run.cancelled",
        json!({"run_id": "r1", "status": "cancelled"}),
    );
    assert_eq!(ob(&h).get_step(), 4);
    assert!(ob(&h).get_error().contains("cancelada"));
    assert!(!ob(&h).get_busy());
}

#[test]
fn offline_reopens_the_assistant_with_how_to_start_the_daemon() {
    let h = H::new();
    h.fake.respond_with(daemon);
    kai_gui::screens::onboarding::on_disconnected(&h.ctx);
    assert!(h.ui.global::<AppState>().get_onboarding_open());
    assert_eq!(ob(&h).get_step(), 0);
    assert!(!h.ui.global::<AppState>().get_connected());
    assert!(exists(&h.ui, "Iniciar o daemon"));
}

#[test]
fn reconnect_replays_the_demo_result_without_resending() {
    let h = opened();
    at_reply_step(&h);
    press(&h.ui, "Enviar mensagem de teste");
    h.settle();
    h.fake.clear();
    h.fake.respond_with(|c| {
        if c.method != "session.get" {
            return daemon(c);
        }
        Ok(json!({
                "session": {"id": "s2", "title": "Demonstração do onboarding", "cwd": "/w",
                            "profile": "interactive", "created_at": "", "updated_at": ""},
                "turns": [], "pending_approvals": [], "recent_actions": [],
                "run": null, "event_cursor": 1,
                "events": [{"seq": 1, "session_id": "s2", "kind": "run.finished",
                            "payload": {"run_id": "r1", "status": "completed", "text": "de volta"},
                            "ts": ""}]
        }))
    });
    kai_gui::screens::onboarding::on_connected(&h.ctx);
    h.settle();
    assert_eq!(ob(&h).get_step(), 5);
    assert_eq!(ob(&h).get_reply(), "de volta");
    assert!(
        h.fake.last("session.send").is_none(),
        "reconexão não reenvia a mensagem"
    );
}

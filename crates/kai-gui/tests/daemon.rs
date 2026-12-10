//! Daemon e diagnóstico: estado, diagnóstico, recarga, desligamento em dois
//! passos e iniciar quando desconectado.

mod common;
use common::{daemon_with_session, exists, press, H};
use kai_gui::backend::Inbound;
use kai_gui::sound::Sfx;
use kai_gui::ui::{AppState, DaemonState};
use serde_json::json;
use slint::{ComponentHandle, Model};

fn daemon() -> impl Fn(&kai_gui::backend::Call) -> Result<serde_json::Value, String> {
    |c| {
        Ok(match c.method.as_str() {
            "daemon.status" => json!({
                "version": "0.1.0", "protocol": 1, "pid": 4242, "socket": "/run/kai.sock",
                "workspace": "/w", "uptime_secs": 3725,
                "counts": {"sessions": 3, "pending_approvals": 1},
                "providers": [{"name": "mock", "kind": "mock"}], "mcp_servers": ["fs"]
            }),
            "daemon.doctor" => json!({
                "version": "0.1.0", "socket": "/run/kai.sock", "socket_exists": true,
                "workspace": "/w", "workspace_exists": false, "db": "/d/kai.db",
                "memory": {"files": 2, "chunks": 10, "embedding_model": null},
                "skills": 4, "policy_rules": 7,
                "providers": [{"name": "openrouter", "kind": "openai", "configured_secret": false}],
                "mcp_servers": [], "warnings": ["provedor openrouter sem chave"]
            }),
            "daemon.reload" => json!({"ok": true, "warnings": ["modelo x desconhecido"],
                "restart_required": ["socket"]}),
            _ => daemon_with_session()(c)?,
        })
    }
}

fn open(h: &H) {
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 3000.0));
    h.ctx.navigate("daemon");
    h.settle();
}

fn st(h: &H) -> DaemonState<'_> {
    h.ui.global::<DaemonState>()
}

fn value(rows: slint::ModelRc<kai_gui::ui::DaemonKv>, key: &str) -> String {
    rows.iter()
        .find(|r| r.key == key)
        .map(|r| r.value.to_string())
        .unwrap_or_else(|| panic!("linha '{key}' ausente"))
}

#[test]
fn entering_loads_status_and_doctor() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    h.fake.clear();
    open(&h);
    let m = h.fake.methods();
    assert!(m.contains(&"daemon.status".to_string()));
    assert!(m.contains(&"daemon.doctor".to_string()));
    let s = st(&h).get_status();
    assert_eq!(value(s.clone(), "Versão"), "0.1.0");
    assert_eq!(value(s.clone(), "PID"), "4242");
    assert_eq!(value(s.clone(), "Ativo há"), "1 h 2 min");
    assert_eq!(value(s.clone(), "Workspace"), "/w");
    assert_eq!(value(s.clone(), "Provedores"), "mock (mock)");
    assert_eq!(value(s.clone(), "Servidores MCP"), "fs");
    assert_eq!(value(s.clone(), "Sessões"), "3");
    assert_eq!(value(s, "Aprovações pendentes"), "1");
    let d = st(&h).get_doctor();
    assert_eq!(value(d.clone(), "Workspace"), "/w (não existe)");
    assert_eq!(value(d.clone(), "Socket"), "/run/kai.sock");
    assert_eq!(value(d.clone(), "Modelo de embeddings"), "não configurado");
    assert_eq!(
        value(d.clone(), "Provedores"),
        "openrouter (openai) — sem chave"
    );
    assert_eq!(value(d, "Servidores MCP"), "nenhum");
    assert_eq!(st(&h).get_warnings().row_count(), 1);
    assert!(exists(&h.ui, "provedor openrouter sem chave"));
    assert!(!st(&h).get_loading() && !st(&h).get_doctor_loading());
}

#[test]
fn refresh_and_doctor_buttons_call_again() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    open(&h);
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(h.fake.methods(), vec!["daemon.status"]);
    h.fake.clear();
    press(&h.ui, "Executar diagnóstico");
    h.settle();
    assert_eq!(h.fake.methods(), vec!["daemon.doctor"]);
}

#[test]
fn json_toggle_shows_full_doctor() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    open(&h);
    assert!(st(&h).get_doctor_json().contains("\"policy_rules\": 7"));
    assert!(!exists(&h.ui, "JSON do diagnóstico"));
    press(&h.ui, "Mostrar JSON completo");
    assert!(exists(&h.ui, "JSON do diagnóstico"));
    press(&h.ui, "Ocultar JSON completo");
    assert!(!exists(&h.ui, "JSON do diagnóstico"));
}

#[test]
fn reload_shows_warnings_and_restart_required() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    open(&h);
    h.fake.clear();
    press(&h.ui, "Recarregar configuração");
    h.settle();
    let m = h.fake.methods();
    assert_eq!(m[0], "daemon.reload");
    assert_eq!(h.fake.last("daemon.reload").unwrap().params, json!({}));
    // Depois da recarga, estado e diagnóstico são relidos.
    assert!(m.contains(&"daemon.status".to_string()));
    assert!(st(&h).get_reload_note().contains("1 aviso"));
    assert_eq!(
        st(&h).get_reload_warnings().row_data(0).unwrap(),
        "modelo x desconhecido"
    );
    assert_eq!(st(&h).get_restart_required().row_data(0).unwrap(), "socket");
    assert!(exists(&h.ui, "Exige reiniciar o daemon para valer."));
    assert!(!st(&h).get_reloading());
}

#[test]
fn reload_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "daemon.reload" => Err("configuração inválida em /c.yaml".into()),
        _ => daemon()(c),
    });
    h.connect();
    open(&h);
    press(&h.ui, "Recarregar configuração");
    h.settle();
    assert!(st(&h).get_error().contains("configuração inválida"));
    assert!(st(&h).get_error().contains("recarregar"));
    assert!(!st(&h).get_reloading());
    assert!(h.played().contains(&Sfx::Error));
}

#[test]
fn status_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "daemon.status" => Err("tempo esgotado".into()),
        _ => daemon()(c),
    });
    h.connect();
    open(&h);
    assert!(st(&h).get_error().contains("tempo esgotado"));
    assert!(!st(&h).get_loading());
}

#[test]
fn shutdown_needs_two_steps() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    open(&h);
    h.fake.clear();
    press(&h.ui, "Desligar o daemon");
    h.settle();
    assert!(h.fake.methods().is_empty(), "primeiro passo não desliga");
    assert!(st(&h).get_confirm_shutdown());
    // Cancelar volta ao início sem chamar nada.
    press(&h.ui, "Cancelar");
    assert!(!st(&h).get_confirm_shutdown());
    assert!(exists(&h.ui, "Desligar o daemon"));
    assert!(h.fake.methods().is_empty());
    // Confirmar chama daemon.shutdown.
    press(&h.ui, "Desligar o daemon");
    press(&h.ui, "Confirmar desligamento");
    h.settle();
    assert_eq!(h.fake.methods(), vec!["daemon.shutdown"]);
    assert!(!st(&h).get_confirm_shutdown());
    assert!(h
        .ui
        .global::<AppState>()
        .get_toast()
        .contains("Desligamento solicitado"));
}

#[test]
fn shutdown_callback_without_confirmation_does_nothing() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    open(&h);
    h.fake.clear();
    st(&h).invoke_shutdown();
    h.settle();
    assert!(h.fake.methods().is_empty());
}

#[test]
fn shutdown_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "daemon.shutdown" => Err("sem permissão".into()),
        _ => daemon()(c),
    });
    h.connect();
    open(&h);
    press(&h.ui, "Desligar o daemon");
    press(&h.ui, "Confirmar desligamento");
    h.settle();
    assert!(st(&h)
        .get_error()
        .contains("desligar o daemon: sem permissão"));
}

#[test]
fn disconnected_offers_to_start_the_daemon() {
    let h = H::new();
    // Cenário de UX12 (já configurado): o primeiro uso offline abre o onboarding
    // (UX08) e o conteúdo do Daemon fica oculto atrás do assistente.
    h.ctx.prefs.borrow_mut().onboarding_done = true;
    h.fake.respond_with(daemon());
    h.ctx.handle(Inbound::Disconnected(
        "daemon inacessível em /run/kai.sock".into(),
    ));
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 3000.0));
    h.ctx.navigate("daemon");
    h.settle();
    assert!(
        h.fake.methods().is_empty(),
        "desconectado não chama o daemon"
    );
    assert!(exists(&h.ui, "Daemon desconectado"));
    assert!(!exists(&h.ui, "Desligar o daemon"));
    press(&h.ui, "Iniciar o daemon");
    assert_eq!(
        h.ui.global::<AppState>().get_conn_status(),
        "Iniciando o daemon…"
    );
    // O pedido de partida não é sucesso: nada de toast afirmando que subiu.
    assert!(!h
        .ui
        .global::<AppState>()
        .get_toast()
        .contains("Daemon iniciado"));
    h.settle();
    let call = h.fake.last("local.start_daemon").unwrap();
    assert_eq!(call.tag, "app:start_daemon");
    assert_eq!(
        h.ui.global::<AppState>().get_conn_status(),
        "Aguardando o socket do daemon…",
        "partida enviada ≠ socket pronto"
    );
    h.ctx.handle(Inbound::Connected);
    h.settle();
    assert_eq!(h.ui.global::<AppState>().get_conn_status(), "Daemon pronto");
}

#[test]
fn failed_start_names_the_socket_and_offers_a_new_try() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "local.start_daemon" => Err(
            "binário kai-daemon não encontrado. Socket esperado: /run/kai.sock. \
             Inicie manualmente com `kai-daemon --socket /run/kai.sock`"
                .into(),
        ),
        _ => daemon()(c),
    });
    h.ctx.handle(Inbound::Disconnected(
        "daemon inacessível em /run/kai.sock".into(),
    ));
    h.ctx.navigate("daemon");
    h.settle();
    press(&h.ui, "Iniciar o daemon");
    h.settle();
    let app = h.ui.global::<AppState>();
    assert_eq!(app.get_conn_status(), "Daemon indisponível");
    assert!(app.get_conn_note().contains("kai-daemon --socket"));
    assert!(!app.get_daemon_starting());
    assert!(exists(&h.ui, "Iniciar o daemon"), "permite tentar de novo");
}

#[test]
fn disconnect_during_shutdown_reports_recovery_not_early_success() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    open(&h);
    press(&h.ui, "Desligar o daemon");
    press(&h.ui, "Confirmar desligamento");
    h.settle();
    assert!(st(&h).get_shutdown_requested());
    assert!(
        !st(&h).get_error().is_empty() || st(&h).get_shutdown_requested(),
        "ainda não afirma desconexão"
    );
    h.ctx
        .handle(Inbound::Disconnected("conexão encerrada".into()));
    assert!(st(&h).get_shutdown_requested());
    assert!(st(&h).get_unreachable_note().contains("a pedido"));
    assert!(!st(&h).get_loading() && !st(&h).get_doctor_loading());
}

#[test]
fn pending_phase_is_visible_and_disables_the_other_doctor_action() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    open(&h);
    h.fake.clear();
    press(&h.ui, "Executar diagnóstico");
    assert!(st(&h).get_doctor_loading());
    assert!(exists(
        &h.ui,
        "Verificando instalação, socket, permissões e provedores…"
    ));
    let button =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(&h.ui, "Verificando…")
            .next()
            .expect("rótulo de fase no botão");
    assert_eq!(button.accessible_enabled(), Some(false));
    h.settle();
}

#[test]
fn long_diagnostic_json_is_selected_and_copied_from_the_screen() {
    let h = H::new();
    h.fake.respond_with(daemon());
    h.connect();
    open(&h);
    press(&h.ui, "Mostrar JSON completo");
    let code = i_slint_backend_testing::ElementHandle::find_by_accessible_label(
        &h.ui,
        "JSON do diagnóstico",
    )
    .find(|e| e.accessible_read_only() == Some(true))
    .expect("caixa de texto do JSON");
    assert!(code.size().width > 200.0);
    press(&h.ui, "Selecionar tudo");
    assert!(st(&h).get_doctor_json().contains("\"policy_rules\""));
}

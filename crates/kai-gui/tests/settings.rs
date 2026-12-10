//! Configurações: preferências locais (tema, movimento, sons, volume,
//! onboarding) e configuração do daemon via config.get / config.section_set /
//! config.policy_set / config.policy_preview.

mod common;
use common::{daemon_with_session, exists, press, type_into, H};
use kai_gui::sound::Sfx;
use kai_gui::ui::{AppState, SettingsState, Theme};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};

fn cfg() -> Value {
    json!({
        "path": "/c/config.yaml",
        "workspace": "/w",
        "workspace_path": "/w",
        "providers": [{"name": "or", "kind": "openrouter", "api_key_ref": "secret://openrouter"}],
        "policy": {"rules": [{"tool": "shell.exec", "contains": "sudo", "effect": "deny", "reason": "sem sudo"}]},
        "routing": {"default": [], "local_only": [], "rules": [], "decision": null},
        "limits": {"max_steps": 16, "compact_at_tokens": 24000, "max_tokens_per_call": 4096,
                   "budget_tokens": 200000, "max_repeats": 3, "keep_after_compaction": 4,
                   "dynamic_limits": false, "hard_max_steps": 64, "hard_budget_tokens": 1000000},
        "media": {"provider": null},
        "memory": {"dirs": [], "skills_dir": null, "watch_secs": 10},
        "token_opt": {},
        "daemon": {"approval_timeout_secs": 180, "notify": true, "socket": "/run/kai.sock"},
        "mcp": {},
        "mcp_servers": []
    })
}

fn daemon(c: &kai_gui::backend::Call) -> Result<Value, String> {
    Ok(match c.method.as_str() {
        "config.get" => cfg(),
        "config.section_set" | "config.policy_set" => {
            json!({"ok": true, "reloaded": true, "warnings": [], "restart_required": []})
        }
        "config.policy_preview" => json!({"verdict": "deny", "reason": "regra: sem sudo",
            "class": "exec", "target": "sudo ls", "summary": "executar sudo ls"}),
        _ => daemon_with_session()(c)?,
    })
}

/// Abre a tela numa janela alta: o testing do Slint só acha controles
/// visíveis, e a tela rola.
fn open_with(f: impl Fn(&kai_gui::backend::Call) -> Result<Value, String> + 'static) -> H {
    let h = H::new();
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 4000.0));
    h.fake.respond_with(f);
    h.connect();
    h.ctx.navigate("settings");
    h.settle();
    h
}

fn open() -> H {
    open_with(daemon)
}

fn st(h: &H) -> SettingsState<'_> {
    h.ui.global::<SettingsState>()
}

// ------------------------------------------------------------------ locais --

#[test]
fn entering_loads_daemon_config_into_the_form() {
    let h = open();
    assert!(h.fake.last("config.get").is_some());
    let s = st(&h);
    assert_eq!(s.get_workspace(), "/w");
    assert_eq!(s.get_config_path(), "/c/config.yaml");
    assert_eq!(s.get_approval_timeout(), "180");
    assert!(s.get_notify());
    assert_eq!(s.get_max_steps(), "16");
    assert_eq!(s.get_max_tokens_per_call(), "4096");
    assert_eq!(s.get_rules().row_count(), 1);
    assert!(!s.get_rules_dirty());
    assert!(!s.get_loading());
}

#[test]
fn theme_switch_applies_live_and_persists() {
    let h = open();
    assert!(h.ui.global::<Theme>().get_dark());
    press(&h.ui, "Tema escuro");
    assert!(!h.ui.global::<Theme>().get_dark());
    assert_eq!(h.ctx.prefs.borrow().theme, "light");
    assert!(!st(&h).get_dark());
    press(&h.ui, "Tema escuro");
    assert!(h.ui.global::<Theme>().get_dark());
    assert_eq!(h.ctx.prefs.borrow().theme, "dark");
}

#[test]
fn top_bar_theme_button_uses_the_same_preference() {
    let h = H::new();
    press(&h.ui, "Usar tema claro");
    assert!(!h.ui.global::<Theme>().get_dark());
    assert_eq!(h.ctx.prefs.borrow().theme, "light");
    press(&h.ui, "Usar tema escuro");
    assert!(h.ui.global::<Theme>().get_dark());
    assert_eq!(h.ctx.prefs.borrow().theme, "dark");
}

#[test]
fn reduce_motion_switch_applies_and_persists() {
    let h = open();
    press(&h.ui, "Reduzir movimento");
    assert!(h.ui.global::<Theme>().get_reduce_motion());
    assert!(h.ctx.prefs.borrow().reduce_motion);
    press(&h.ui, "Reduzir movimento");
    assert!(!h.ui.global::<Theme>().get_reduce_motion());
}

#[test]
fn sounds_switch_mutes_and_test_sound_respects_it() {
    let h = open();
    press(&h.ui, "Sons");
    assert!(!h.ctx.prefs.borrow().sounds);
    press(&h.ui, "Tocar som de teste");
    assert!(h.played().is_empty());
    press(&h.ui, "Sons");
    assert!(h.ctx.prefs.borrow().sounds);
    press(&h.ui, "Tocar som de teste");
    assert_eq!(h.played(), vec![Sfx::Done]);
}

#[test]
fn volume_slider_sets_the_preference() {
    let h = open();
    type_into(&h.ui, "Volume", "30");
    let v = h.ctx.prefs.borrow().volume;
    assert!((v - 0.3).abs() < 0.01, "volume {v}");
}

#[test]
fn redo_onboarding_reopens_the_assistant() {
    let h = open();
    h.ctx.prefs.borrow_mut().onboarding_done = true;
    press(&h.ui, "Refazer o onboarding");
    assert!(h.ui.global::<AppState>().get_onboarding_open());
    assert!(!h.ctx.prefs.borrow().onboarding_done);
}

// ------------------------------------------------------------------ daemon --

#[test]
fn refresh_reads_config_again() {
    let h = open();
    h.fake.clear();
    press(&h.ui, "Recarregar configuração");
    h.settle();
    assert_eq!(h.fake.methods(), vec!["config.get"]);
}

#[test]
fn save_workspace_sends_section_set() {
    let h = open();
    type_into(&h.ui, "Pasta do workspace", "/novo");
    h.fake.clear();
    press(&h.ui, "Salvar workspace");
    h.settle();
    let call = h.fake.last("config.section_set").unwrap();
    assert_eq!(
        call.params,
        json!({"section": "workspace", "value": "/novo"})
    );
    assert_eq!(st(&h).get_notice_level(), "success");
    assert!(st(&h).get_notice().contains("Salvo"));
    // recarrega após gravar
    assert!(h.fake.methods().contains(&"config.get".to_string()));
}

#[test]
fn empty_workspace_is_sent_as_null() {
    let h = open();
    type_into(&h.ui, "Pasta do workspace", "  ");
    press(&h.ui, "Salvar workspace");
    h.settle();
    let call = h.fake.last("config.section_set").unwrap();
    assert_eq!(call.params["value"], Value::Null);
}

#[test]
fn save_daemon_merges_fields_and_never_sends_socket() {
    let h = open();
    // Dropdown de presets: índice 0 = 60 segundos.
    st(&h).invoke_timeout_picked(0);
    assert_eq!(st(&h).get_approval_timeout(), "60");
    press(&h.ui, "Notificações da área de trabalho");
    press(&h.ui, "Salvar daemon");
    h.settle();
    let call = h.fake.last("config.section_set").unwrap();
    assert_eq!(call.params["section"], "daemon");
    assert_eq!(
        call.params["value"],
        json!({"approval_timeout_secs": 60, "notify": false})
    );
}

#[test]
fn timeout_preset_sets_seconds_and_daemon_save_sends_it() {
    let h = open();
    // Carregou 180 (índice 1); o preset 300 grava "300" no estado.
    assert_eq!(st(&h).get_timeout_index(), 1);
    st(&h).invoke_timeout_picked(2);
    assert_eq!(st(&h).get_approval_timeout(), "300");
    h.fake.clear();
    press(&h.ui, "Salvar daemon");
    h.settle();
    let call = h.fake.last("config.section_set").unwrap();
    assert_eq!(call.params["value"]["approval_timeout_secs"], 300);
}

#[test]
fn limits_preset_dropdown_applies_values_and_save_sends_them() {
    let h = open();
    // O config de teste usa os padrões atuais: preset equilibrado (índice 1).
    let s = st(&h);
    assert_eq!(s.get_limits_preset_index(), 1);
    assert!(
        s.get_limits_summary().contains("16 passos"),
        "{}",
        s.get_limits_summary()
    );
    assert!(!s.get_limits_advanced());
    // Conservador grava a tupla inteira nos campos.
    s.invoke_apply_limit_preset(0);
    assert_eq!(st(&h).get_limits_preset_index(), 0);
    assert_eq!(st(&h).get_max_steps(), "8");
    assert_eq!(st(&h).get_max_tokens_per_call(), "2048");
    assert_eq!(st(&h).get_budget_tokens(), "50000");
    assert_eq!(st(&h).get_compact_at_tokens(), "12000");
    h.fake.clear();
    press(&h.ui, "Salvar limites");
    h.settle();
    let call = h.fake.last("config.section_set").unwrap();
    assert_eq!(call.params["section"], "limits");
    assert_eq!(
        call.params["value"],
        json!({"max_steps": 8, "compact_at_tokens": 12000, "max_tokens_per_call": 2048,
               "budget_tokens": 50000, "max_repeats": 3, "keep_after_compaction": 4,
               "dynamic_limits": false, "hard_max_steps": 64, "hard_budget_tokens": 1000000})
    );
    // Estendido também — e liga o modo dinâmico.
    st(&h).invoke_apply_limit_preset(2);
    assert_eq!(st(&h).get_max_steps(), "32");
    assert_eq!(st(&h).get_budget_tokens(), "500000");
    assert_eq!(st(&h).get_limits_mode_index(), 1);
    assert!(st(&h).get_limits_summary().contains("modo dinâmico"));
}

#[test]
fn dynamic_mode_and_hard_ceilings_are_saved() {
    let h = open();
    let s = st(&h);
    // Carregou fixo com os tetos padrão do daemon.
    assert_eq!(s.get_limits_mode_index(), 0);
    assert_eq!(s.get_hard_max_steps(), "64");
    assert_eq!(s.get_hard_budget_tokens(), "1000000");
    // Virar o dropdown para Dinâmico sem mudar valores sai do preset equilibrado.
    s.set_limits_mode_index(1);
    s.invoke_limits_mode_picked(1);
    assert_eq!(st(&h).get_limits_preset_index(), 3);
    press(&h.ui, "Avançado (valores dos limites)");
    type_into(&h.ui, "Teto absoluto de passos", "40");
    h.fake.clear();
    press(&h.ui, "Salvar limites");
    h.settle();
    let call = h.fake.last("config.section_set").unwrap();
    assert_eq!(call.params["value"]["dynamic_limits"], true);
    assert_eq!(call.params["value"]["hard_max_steps"], 40);
    assert_eq!(call.params["value"]["hard_budget_tokens"], 1000000);
}

#[test]
fn editing_limit_field_switches_preset_to_personalizado() {
    let h = open();
    press(&h.ui, "Avançado (valores dos limites)");
    assert!(st(&h).get_limits_advanced());
    type_into(&h.ui, "Máximo de passos", "9");
    assert_eq!(st(&h).get_limits_preset_index(), 3);
}

#[test]
fn save_limits_keeps_untouched_fields() {
    let h = open();
    press(&h.ui, "Avançado (valores dos limites)");
    type_into(&h.ui, "Máximo de passos", "8");
    type_into(&h.ui, "Orçamento de tokens por execução", "50000");
    press(&h.ui, "Salvar limites");
    h.settle();
    let call = h.fake.last("config.section_set").unwrap();
    assert_eq!(call.params["section"], "limits");
    let v = &call.params["value"];
    assert_eq!(v["max_steps"], 8);
    assert_eq!(v["budget_tokens"], 50000);
    assert_eq!(v["max_repeats"], 3);
    assert_eq!(v["max_tokens_per_call"], 4096);
}

#[test]
fn warnings_and_restart_required_are_shown() {
    let h = open_with(|c| match c.method.as_str() {
        "config.section_set" => Ok(json!({"ok": true, "reloaded": true,
            "warnings": ["provedor x sem chave"], "restart_required": ["mcp_servers"]})),
        _ => daemon(c),
    });
    press(&h.ui, "Salvar workspace");
    h.settle();
    let s = st(&h);
    assert_eq!(s.get_notice_level(), "warning");
    assert!(s.get_notice().contains("provedor x sem chave"));
    assert!(s.get_notice().contains("mcp_servers"));
}

#[test]
fn daemon_error_is_shown_with_sound() {
    let h = open_with(|c| match c.method.as_str() {
        "config.section_set" => Err("campo desconhecido: limits.x".into()),
        _ => daemon(c),
    });
    press(&h.ui, "Salvar limites");
    h.settle();
    assert!(st(&h).get_error().contains("campo desconhecido: limits.x"));
    assert!(h.played().contains(&Sfx::Error));
}

#[test]
fn advanced_editor_loads_and_saves_a_section_as_json() {
    let h = open();
    press(&h.ui, "Editar seção memory");
    assert_eq!(st(&h).get_section(), "memory");
    assert!(st(&h).get_section_json().contains("watch_secs"));
    type_into(
        &h.ui,
        "Valor da seção (JSON)",
        r#"{"dirs": ["/notas"], "watch_secs": 30}"#,
    );
    press(&h.ui, "Salvar seção");
    h.settle();
    let call = h.fake.last("config.section_set").unwrap();
    assert_eq!(
        call.params,
        json!({"section": "memory", "value": {"dirs": ["/notas"], "watch_secs": 30}})
    );
}

#[test]
fn advanced_editor_rejects_invalid_json() {
    let h = open();
    press(&h.ui, "Editar seção routing");
    type_into(&h.ui, "Valor da seção (JSON)", "{ quebrado");
    h.fake.clear();
    press(&h.ui, "Salvar seção");
    h.settle();
    assert!(h.fake.last("config.section_set").is_none());
    assert!(st(&h).get_error().contains("JSON"));
}

// ---------------------------------------------------------------- política --

#[test]
fn add_rule_then_save_sends_the_whole_list() {
    let h = open();
    type_into(&h.ui, "Ferramenta da regra", "fs.write");
    type_into(&h.ui, "Prefixo de caminho", "/tmp");
    press(&h.ui, "Efeito: permitir");
    type_into(&h.ui, "Motivo", "tmp livre");
    press(&h.ui, "Adicionar regra");
    assert_eq!(st(&h).get_rules().row_count(), 2);
    assert!(st(&h).get_rules_dirty());
    press(&h.ui, "Salvar regras");
    h.settle();
    let call = h.fake.last("config.policy_set").unwrap();
    assert_eq!(
        call.params["rules"],
        json!([
            {"tool": "shell.exec", "contains": "sudo", "effect": "deny", "reason": "sem sudo"},
            {"tool": "fs.write", "path_prefix": "/tmp", "effect": "allow", "reason": "tmp livre"}
        ])
    );
    // recarregado do daemon: rascunho volta a ficar limpo
    assert!(!st(&h).get_rules_dirty());
}

#[test]
fn allow_rule_without_criteria_is_refused_locally() {
    let h = open();
    press(&h.ui, "Efeito: permitir");
    press(&h.ui, "Adicionar regra");
    assert_eq!(st(&h).get_rules().row_count(), 1);
    assert!(st(&h).get_error().contains("critério"));
}

#[test]
fn remove_move_and_discard_rules() {
    let h = open();
    type_into(&h.ui, "Domínio", "example.com");
    press(&h.ui, "Efeito: perguntar");
    press(&h.ui, "Adicionar regra");
    press(&h.ui, "Subir regra 2");
    let rules = st(&h).get_rules();
    assert_eq!(rules.row_data(0).unwrap().effect, "ask");
    press(&h.ui, "Remover regra 2");
    assert_eq!(st(&h).get_rules().row_count(), 1);
    press(&h.ui, "Descartar alterações");
    let rules = st(&h).get_rules();
    assert_eq!(rules.row_count(), 1);
    assert_eq!(rules.row_data(0).unwrap().effect, "deny");
    assert!(!st(&h).get_rules_dirty());
    press(&h.ui, "Remover regra 1");
    press(&h.ui, "Salvar regras");
    h.settle();
    assert_eq!(
        h.fake.last("config.policy_set").unwrap().params,
        json!({"rules": []})
    );
}

#[test]
fn preview_uses_the_draft_rules_and_shows_the_effect() {
    let h = open();
    type_into(&h.ui, "Ferramenta a testar", "shell.exec");
    type_into(&h.ui, "Argumentos (JSON)", r#"{"command": "sudo ls"}"#);
    press(&h.ui, "Pré-visualizar");
    h.settle();
    let call = h.fake.last("config.policy_preview").unwrap();
    assert_eq!(call.params["tool"], "shell.exec");
    assert_eq!(call.params["args"], json!({"command": "sudo ls"}));
    assert_eq!(call.params["rules"].as_array().unwrap().len(), 1);
    let s = st(&h);
    assert!(s.get_preview().contains("Negar"), "{}", s.get_preview());
    assert!(s.get_preview().contains("sem sudo"));
    assert_eq!(s.get_preview_level(), "error");
    assert!(exists(&h.ui, &s.get_preview()));
}

#[test]
fn preview_rejects_invalid_args() {
    let h = open();
    type_into(&h.ui, "Argumentos (JSON)", "[1, 2");
    h.fake.clear();
    press(&h.ui, "Pré-visualizar");
    h.settle();
    assert!(h.fake.last("config.policy_preview").is_none());
    assert!(st(&h).get_error().contains("JSON"));
}

#[test]
fn policy_set_error_keeps_the_draft() {
    let h = open_with(|c| match c.method.as_str() {
        "config.policy_set" => Err("regra 1 com effect allow sem nenhum critério".into()),
        _ => daemon(c),
    });
    press(&h.ui, "Remover regra 1");
    press(&h.ui, "Salvar regras");
    h.settle();
    assert!(st(&h).get_error().contains("sem nenhum critério"));
    assert!(st(&h).get_rules_dirty());
    assert_eq!(st(&h).get_rules().row_count(), 0);
}

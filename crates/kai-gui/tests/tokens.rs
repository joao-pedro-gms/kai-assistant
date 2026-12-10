//! Tokens: estatísticas, recuperação de original, instalações e edição da
//! seção token_opt (que exige reinício do daemon).

mod common;
use common::{daemon_with_session, press, type_into, H};
use kai_gui::ui::TokensState;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;
use std::rc::Rc;

fn stats() -> Value {
    json!({
        "ponytail": "full",
        "rtk": {"mode": "auto", "found": true, "binary": "/usr/bin/rtk", "version": "rtk 0.9",
                "gain": {"summary": {"total_saved": 5000, "total_commands": 12, "avg_savings_pct": 61.25}}},
        "headroom": {"mode": "native", "min_tokens": 800, "external_available": false,
                     "venv_python": "/d/headroom/bin/python"},
        "savings": {
            "total_before": 12000, "total_after": 4000, "total_saved": 8000, "events": 7,
            "by_kind": {"headroom": {"saved": 6000, "events": 4}, "rtk": {"saved": 2000, "events": 3}},
            "recent": [{"ts": "2026-12-09T10:04:05Z", "kind": "headroom", "detail": "fs.read",
                        "before": 3000, "after": 900}],
            "ccr_stored": 3
        }
    })
}

fn token_opt() -> Value {
    json!({"ponytail": "full", "rtk": "auto", "rtk_binary": null, "headroom": "native",
           "headroom_python": null, "headroom_model": null, "headroom_min_tokens": 800})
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
            "tokens.stats" => Ok(stats()),
            "config.get" => Ok(json!({"providers": [], "token_opt": token_opt()})),
            "tokens.retrieve" => Ok(json!({"id": c.params["id"], "tool": "fs.read",
                "ts": "2026-12-09T10:00:00Z", "original": "conteúdo original completo"})),
            "tokens.headroom_install" => {
                Ok(json!({"ok": true, "python": "/d/headroom/bin/python", "log": "ok"}))
            }
            "tokens.ponytail_install" => {
                Ok(json!({"ok": true, "path": "/d/skills/ponytail.md", "skills": 4}))
            }
            "config.section_set" => Ok(json!({"ok": true, "reloaded": true, "warnings": [],
                "restart_required": ["token_opt"]})),
            _ => daemon_with_session()(c),
        }
    });
    // Janela alta: os testes só alcançam o que está dentro da área visível.
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 1800.0));
    // Sem assistente no connect: a tela é o alvo do teste, não o onboarding.
    h.ctx.prefs.borrow_mut().onboarding_done = true;
    h.connect();
    h.ctx.navigate("tokens");
    h.settle();
    (h, over)
}

fn st(h: &H) -> TokensState<'_> {
    h.ui.global::<TokensState>()
}

#[test]
fn entering_shows_stats() {
    let (h, _) = open();
    let s = st(&h);
    assert_eq!(s.get_ponytail(), "full");
    assert_eq!(s.get_total_saved(), "8,0 mil");
    assert_eq!(s.get_total_before(), "12,0 mil");
    assert_eq!(s.get_total_after(), "4,0 mil");
    assert_eq!(s.get_events(), "7");
    assert_eq!(s.get_ccr_stored(), "3");
    assert!(s.get_rtk().contains("rtk 0.9"));
    assert!(s.get_rtk_gain().contains("12 comandos"));
    assert!(s.get_rtk_gain().contains("61,2%") || s.get_rtk_gain().contains("61,3%"));
    assert!(s.get_headroom().contains("native"));
    let kinds: Vec<_> = s.get_by_kind().iter().collect();
    assert_eq!(kinds.len(), 2);
    assert_eq!(kinds[0].kind, "headroom");
    assert_eq!(kinds[0].saved, "6,0 mil");
    let recent: Vec<_> = s.get_recent().iter().collect();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].when, "09/12 10:04");
    assert_eq!(recent[0].change, "3,0 mil → 900");
}

#[test]
fn refresh_reloads() {
    let (h, _) = open();
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert_eq!(h.fake.methods(), vec!["tokens.stats", "config.get"]);
}

#[test]
fn stats_error_is_shown() {
    let (h, over) = open();
    *over.borrow_mut() =
        Box::new(|c| (c.method == "tokens.stats").then(|| Err("banco ocupado".into())));
    press(&h.ui, "Atualizar");
    h.settle();
    assert!(st(&h).get_error().contains("banco ocupado"));
}

#[test]
fn retrieve_sends_id_and_shows_original() {
    let (h, _) = open();
    type_into(&h.ui, "ID do original", "  abc123 ");
    press(&h.ui, "Recuperar original");
    h.settle();
    assert_eq!(
        h.fake.last("tokens.retrieve").unwrap().params,
        json!({"id": "abc123"})
    );
    let s = st(&h);
    assert!(s.get_retrieved());
    assert_eq!(s.get_r_original(), "conteúdo original completo");
    assert!(s.get_r_meta().contains("fs.read"));
}

#[test]
fn retrieve_empty_id_is_not_sent_and_errors_are_shown() {
    let (h, over) = open();
    h.fake.clear();
    press(&h.ui, "Recuperar original");
    h.settle();
    assert!(h.fake.last("tokens.retrieve").is_none());
    assert!(st(&h).get_retrieve_error().contains("ID"));

    *over.borrow_mut() =
        Box::new(|c| (c.method == "tokens.retrieve").then(|| Err("id não encontrado: zz".into())));
    type_into(&h.ui, "ID do original", "zz");
    press(&h.ui, "Recuperar original");
    h.settle();
    assert!(st(&h).get_retrieve_error().contains("não encontrado"));
    assert!(!st(&h).get_retrieved());
}

#[test]
fn install_headroom_and_ponytail() {
    let (h, _) = open();
    press(&h.ui, "Instalar headroom externo");
    h.settle();
    assert!(h.fake.last("tokens.headroom_install").is_some());
    assert!(st(&h).get_install_note().contains("/d/headroom/bin/python"));
    // Recarrega as estatísticas depois.
    h.fake.clear();
    press(&h.ui, "Instalar skill ponytail");
    h.settle();
    assert!(h.fake.last("tokens.ponytail_install").is_some());
    assert!(st(&h).get_install_note().contains("/d/skills/ponytail.md"));
    assert!(h.fake.methods().contains(&"tokens.stats".to_string()));
}

#[test]
fn install_error_is_shown() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "tokens.headroom_install").then(|| Err("python3 ausente".into()))
    });
    press(&h.ui, "Instalar headroom externo");
    h.settle();
    assert!(st(&h).get_install_error().contains("python3 ausente"));
    assert!(!st(&h).get_installing());
}

#[test]
fn token_opt_is_loaded_from_config() {
    let (h, _) = open();
    let s = st(&h);
    assert_eq!(s.get_o_ponytail(), "full");
    assert_eq!(s.get_o_rtk(), "auto");
    assert_eq!(s.get_o_headroom(), "native");
    assert_eq!(s.get_o_headroom_min(), "800");
    assert_eq!(s.get_o_rtk_binary(), "");
}

#[test]
fn save_token_opt_sends_section_and_warns_restart() {
    let (h, _) = open();
    press(&h.ui, "Ponytail: lite");
    press(&h.ui, "RTK: require");
    press(&h.ui, "Headroom: external");
    type_into(&h.ui, "Python do headroom", "/opt/py/bin/python");
    type_into(&h.ui, "Mínimo de tokens do headroom", "2000");
    press(&h.ui, "Salvar otimização");
    h.settle();
    let p = h.fake.last("config.section_set").unwrap().params;
    assert_eq!(
        p,
        json!({"section": "token_opt", "value": {
            "ponytail": "lite", "rtk": "require", "headroom": "external",
            "headroom_python": "/opt/py/bin/python", "headroom_min_tokens": 2000}})
    );
    assert!(st(&h).get_opt_notice().contains("reiniciar"));
    assert_eq!(st(&h).get_opt_error(), "");
}

#[test]
fn invalid_min_tokens_is_refused_locally() {
    let (h, _) = open();
    type_into(&h.ui, "Mínimo de tokens do headroom", "muito");
    h.fake.clear();
    press(&h.ui, "Salvar otimização");
    h.settle();
    assert!(h.fake.last("config.section_set").is_none());
    assert!(st(&h).get_opt_error().contains("número"));
}

#[test]
fn save_token_opt_refusal_is_shown() {
    let (h, over) = open();
    *over.borrow_mut() = Box::new(|c| {
        (c.method == "config.section_set").then(|| Err("campo desconhecido: token_opt.x".into()))
    });
    press(&h.ui, "Salvar otimização");
    h.settle();
    assert!(st(&h).get_opt_error().contains("campo desconhecido"));
}

#[test]
fn revert_token_opt_restores_loaded_values() {
    let (h, _) = open();
    press(&h.ui, "Ponytail: off");
    type_into(&h.ui, "Binário do RTK", "/x/rtk");
    press(&h.ui, "Desfazer alterações da otimização");
    assert_eq!(st(&h).get_o_ponytail(), "full");
    assert_eq!(st(&h).get_o_rtk_binary(), "");
}

#[test]
fn narrow_layout_keeps_every_control() {
    let (h, _) = open();
    h.ui.window()
        .set_size(slint::LogicalSize::new(600.0, 3000.0));
    for label in [
        "Recuperar original",
        "Salvar otimização",
        "Instalar headroom externo",
        "Ponytail: ultra",
        "Eventos recentes",
    ] {
        assert!(common::exists(&h.ui, label), "{label}");
    }
}

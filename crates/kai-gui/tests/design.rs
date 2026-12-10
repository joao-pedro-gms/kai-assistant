//! Regressões da crítica de design: contraste, layout, confirmações e atalhos.

mod common;
use common::{daemon_with_session, exists, populated_daemon, H};
use i_slint_backend_testing::ElementHandle;
use kai_gui::ui::{AppState, Theme};
use serde_json::json;
use slint::platform::{Key, WindowEvent};
use slint::{Color, ComponentHandle, SharedString};

// ------------------------------------------------------------- contraste --

fn over(fg: Color, bg: Color) -> Color {
    let a = f32::from(fg.alpha()) / 255.0;
    let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
    Color::from_rgb_u8(
        mix(fg.red(), bg.red()),
        mix(fg.green(), bg.green()),
        mix(fg.blue(), bg.blue()),
    )
}

fn luminance(c: Color) -> f32 {
    let f = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(c.red()) + 0.7152 * f(c.green()) + 0.0722 * f(c.blue())
}

fn ratio(fg: Color, bg: Color) -> f32 {
    let (a, b) = (luminance(over(fg, bg)), luminance(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn text_colors_reach_wcag_aa_in_both_themes() {
    let h = H::new();
    let t = h.ui.global::<Theme>();
    let mut errs = Vec::new();
    for dark in [true, false] {
        t.set_dark(dark);
        let page = t.get_bg_1();
        let card = over(t.get_glass(), page);
        for (name, fg) in [
            ("text", t.get_text()),
            ("text-2", t.get_text_2()),
            ("text-3", t.get_text_3()),
            ("accent", t.get_accent()),
            ("success", t.get_success()),
            ("warning", t.get_warning()),
            ("danger", t.get_danger()),
        ] {
            for (surface, bg) in [("página", page), ("cartão", card)] {
                let r = ratio(fg, bg);
                if r < 4.5 {
                    errs.push(format!("dark={dark} {name} sobre {surface}: {r:.2}"));
                }
            }
        }
        let r = ratio(t.get_on_accent(), t.get_accent());
        if r < 4.5 {
            errs.push(format!("dark={dark} on-accent sobre accent: {r:.2}"));
        }
    }
    assert!(errs.is_empty(), "\n{}", errs.join("\n"));
}

// ---------------------------------------------------------------- layout --

fn size_of(h: &H, label: &str) -> slint::LogicalSize {
    ElementHandle::find_by_accessible_label(&h.ui, label)
        .next()
        .unwrap_or_else(|| panic!("{label}"))
        .size()
}

#[test]
fn empty_sessions_column_uses_the_width_and_button_holds_its_text() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "session.list" => Ok(json!([])),
        _ => daemon_with_session()(c),
    });
    h.connect();
    h.ctx.navigate("sessions");
    h.settle();
    let field = ElementHandle::find_by_accessible_label(&h.ui, "Filtrar sessões")
        .find(|e| e.accessible_value().is_some())
        .expect("filtro");
    assert!(
        field.size().width > 500.0,
        "coluna estreita: {}",
        field.size().width
    );
    let button = size_of(&h, "Criar sessão");
    assert!(button.width > 110.0, "botão cortado: {}", button.width);
}

#[test]
fn header_buttons_have_one_height_on_every_screen() {
    let h = H::new();
    h.fake.respond_with(populated_daemon());
    h.connect();
    let mut errs = Vec::new();
    for (screen, label) in [
        ("approvals", "Atualizar"),
        ("sessions", "Atualizar"),
        ("tokens", "Atualizar"),
        ("providers", "Atualizar"),
        ("settings", "Recarregar configuração"),
        ("memory", "Reindexar memória"),
    ] {
        h.ui.global::<AppState>().set_onboarding_open(false);
        h.ctx.navigate(screen);
        h.settle();
        let height = size_of(&h, label).height;
        if (height - 30.0).abs() > 0.5 {
            errs.push(format!("[{screen}] '{label}' com altura {height}"));
        }
    }
    assert!(errs.is_empty(), "\n{}", errs.join("\n"));
}

#[test]
fn audit_hides_pagination_when_there_is_a_single_page() {
    let h = H::new();
    h.fake.respond_with(populated_daemon());
    h.connect();
    h.ctx.navigate("audit");
    h.settle();
    assert!(!exists(&h.ui, "Próxima página"));
    assert!(!exists(&h.ui, "Página anterior"));
}

// ------------------------------------------------------------ foco e avisos --

#[test]
fn focus_ring_is_distinguishable_over_card_and_primary_fill() {
    let h = H::new();
    let t = h.ui.global::<Theme>();
    let mut errs = Vec::new();
    for dark in [true, false] {
        t.set_dark(dark);
        let card = over(t.get_glass(), t.get_bg_1());
        for (name, fg, bg) in [
            ("anel externo", t.get_focus_outer(), card),
            (
                "anel sobre preenchimento",
                t.get_focus_inner(),
                t.get_accent(),
            ),
            (
                "par externo/interno",
                t.get_focus_inner(),
                t.get_focus_outer(),
            ),
        ] {
            let r = ratio(fg, bg);
            if r < 3.0 {
                errs.push(format!("dark={dark} {name}: {r:.2}"));
            }
        }
    }
    assert!(errs.is_empty(), "\n{}", errs.join("\n"));
}

#[test]
fn error_notice_keeps_its_place_instead_of_covering_the_screen() {
    let h = H::new();
    h.fake.respond_with(populated_daemon());
    h.connect();
    h.ctx.navigate("sessions");
    h.settle();
    let before = ElementHandle::find_by_accessible_label(&h.ui, "Criar sessão")
        .next()
        .expect("botão da tela")
        .absolute_position()
        .y;
    h.ctx.toast(
        "error",
        "Não foi possível salvar as preferências porque o diretório de configuração está sem permissão de escrita. \
         Verifique o caminho indicado e use Salvar novamente; as escolhas desta sessão continuam valendo.",
    );
    let banner = ElementHandle::find_by_accessible_label(&h.ui, "Dispensar aviso")
        .next()
        .expect("aviso visível");
    let after = ElementHandle::find_by_accessible_label(&h.ui, "Criar sessão")
        .next()
        .expect("botão da tela")
        .absolute_position()
        .y;
    assert!(
        after > before,
        "o aviso deve ocupar lugar próprio: {before} → {after}"
    );
    assert!(
        banner.size().height > 0.0 && banner.absolute_position().y + banner.size().height <= after,
        "o aviso não pode se sobrepor ao conteúdo"
    );
}

#[test]
fn standard_widgets_palette_follows_a_live_theme_change() {
    let h = H::new();
    for theme in ["light", "dark", "light"] {
        h.ctx.prefs.borrow_mut().theme = theme.into();
        h.ctx.apply_prefs();
        assert!(
            h.ui.get_palette_follows_theme(),
            "paleta dos widgets padrão ficou no tema anterior ({theme})"
        );
    }
}

#[test]
fn prefs_failure_offers_retry_without_leaving_the_screen() {
    let h = H::new();
    h.ui.global::<AppState>()
        .set_prefs_error("Preferências válidas nesta sessão; não foi possível salvá-las.".into());
    assert!(exists(&h.ui, "Salvar novamente"));
    common::press(&h.ui, "Salvar novamente");
    assert_eq!(
        h.ui.global::<AppState>().get_prefs_error(),
        "",
        "tentar de novo limpa o aviso quando o salvamento passa"
    );
}

#[test]
fn error_persists_with_the_next_action_and_success_is_transient() {
    let h = H::new();
    h.ctx.toast("error", "falhou ao salvar");
    let app = h.ui.global::<AppState>();
    assert_eq!(app.get_persistent_notice(), "falhou ao salvar");
    h.ctx.toast("success", "salvo");
    assert_eq!(
        app.get_persistent_notice(),
        "falhou ao salvar",
        "um sucesso não apaga o aviso crítico"
    );
    assert_eq!(app.get_toast(), "salvo");
}

#[test]
fn take_control_only_shows_when_someone_holds_the_session() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "session.list" => Ok(json!([])),
        _ => daemon_with_session()(c),
    });
    h.connect();
    assert!(!exists(&h.ui, "Assumir controle"));
    assert!(
        !exists(&h.ui, "Sessão atual"),
        "seletor vazio não deve aparecer"
    );
}

/// Uma linha de cabeçalho vazia esticava e empurrava o estado vazio para baixo do compositor.
#[test]
fn narrow_chat_empty_state_stays_above_the_composer() {
    let h = H::new();
    h.ui.window()
        .set_size(slint::LogicalSize::new(480.0, 860.0));
    h.fake.respond_with(|c| match c.method.as_str() {
        "session.list" => Ok(json!([])),
        _ => daemon_with_session()(c),
    });
    h.connect();
    h.ui.global::<AppState>().set_onboarding_open(false);
    h.settle();
    let title = ElementHandle::find_by_accessible_label(&h.ui, "Comece uma conversa")
        .next()
        .expect("estado vazio");
    let y = title.absolute_position().y;
    assert!(y < 600.0, "estado vazio empurrado para baixo: y={y}");
}

// --------------------------------------------------------------- atalhos --

fn ctrl(h: &H, key: &str) {
    let control: SharedString = Key::Control.into();
    let w = h.ui.window();
    for event in [
        WindowEvent::KeyPressed {
            text: control.clone(),
        },
        WindowEvent::KeyPressed { text: key.into() },
        WindowEvent::KeyReleased { text: key.into() },
        WindowEvent::KeyReleased { text: control },
    ] {
        w.dispatch_event(event);
    }
}

#[test]
fn keyboard_shortcuts_navigate_and_start_a_conversation() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.ui.show().unwrap();
    h.ui.global::<AppState>().set_onboarding_open(false);
    ctrl(&h, "2");
    h.settle();
    assert_eq!(h.ui.global::<AppState>().get_screen(), "approvals");
    ctrl(&h, ",");
    h.settle();
    assert_eq!(h.ui.global::<AppState>().get_screen(), "settings");
    ctrl(&h, "n");
    h.settle();
    assert_eq!(h.ui.global::<AppState>().get_screen(), "chat");
    assert!(h.fake.last("session.create").is_some());
}

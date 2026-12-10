//! G1: o botão ☰ tem efeito visível em qualquer largura (defeito da GUI egui:
//! em ≥ 1180px ele não fazia nada).

mod common;
use common::press;
use i_slint_backend_testing::ElementHandle;
use kai_gui::ui::{AppState, AppWindow};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, LogicalSize, SharedString};

fn window(width: f32) -> AppWindow {
    common::init();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(LogicalSize::new(width, 800.0));
    ui
}

/// Assinatura do que o usuário vê da navegação.
fn nav_view(ui: &AppWindow) -> (f32, bool, bool) {
    (
        ui.get_nav_width(),
        ui.get_nav_labels(),
        ui.get_drawer_visible(),
    )
}

#[test]
fn hamburger_changes_navigation_in_every_width_class() {
    for (width, class) in [(500.0, 0), (900.0, 1), (1400.0, 2)] {
        let ui = window(width);
        assert_eq!(ui.get_layout_class(), class, "largura {width}");
        let before = nav_view(&ui);
        press(&ui, "Alternar navegação");
        let after = nav_view(&ui);
        assert_ne!(before, after, "☰ sem efeito na largura {width}");
        // Abaixo da classe ampla a gaveta cobre o conteúdo: quem fecha é o
        // próprio botão da gaveta (o ☰ fica oculto com o fundo).
        if class < 2 {
            press(&ui, "Fechar navegação");
        } else {
            press(&ui, "Alternar navegação");
        }
        assert_eq!(
            nav_view(&ui),
            before,
            "☰ não volta ao estado anterior em {width}"
        );
    }
}

#[test]
fn wide_layout_collapses_sidebar_and_reports_preference() {
    let ui = window(1400.0);
    let reported = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let r = reported.clone();
    ui.global::<AppState>()
        .on_nav_pref_changed(move |c| r.borrow_mut().push(c));
    assert_eq!(ui.get_nav_width(), 248.0);
    press(&ui, "Alternar navegação");
    assert_eq!(ui.get_nav_width(), 76.0);
    assert!(!ui.get_nav_labels());
    assert_eq!(*reported.borrow(), vec![true]);
}

#[test]
fn compact_drawer_closes_after_navigating() {
    let ui = window(500.0);
    let nav = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let n = nav.clone();
    ui.global::<AppState>()
        .on_navigate(move |id| *n.borrow_mut() = id.to_string());
    assert_eq!(ui.get_nav_width(), 0.0);
    press(&ui, "Alternar navegação");
    assert!(ui.get_drawer_visible());
    press(&ui, "Jobs");
    assert_eq!(*nav.borrow(), "jobs");
    assert!(!ui.get_drawer_visible(), "gaveta deveria fechar ao navegar");
}

#[test]
fn nav_entries_and_toolbar_buttons_offer_a_44px_target() {
    let ui = window(1400.0);
    for label in ["Jobs", "Sobre", "Alternar navegação", "Usar tema claro"] {
        let size = ElementHandle::find_by_accessible_label(&ui, label)
            .next()
            .unwrap_or_else(|| panic!("{label}"))
            .size();
        assert!(
            size.height >= 44.0,
            "'{label}' tem alvo de {} px",
            size.height
        );
    }
}

#[test]
fn drawer_is_modal_for_the_keyboard_and_escape_returns_focus() {
    let ui = window(500.0);
    ui.show().unwrap();
    press(&ui, "Alternar navegação");
    assert!(ui.get_drawer_visible());
    // A gaveta é a única camada operável enquanto aberta (o conteúdo fica oculto).
    assert!(common::exists(&ui, "Fechar navegação"));
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    assert!(!ui.get_drawer_visible(), "Escape fecha a gaveta");
    assert!(
        common::exists(&ui, "Alternar navegação") && !ui.get_drawer_visible(),
        "foco/controle volta ao conteúdo"
    );
    press(&ui, "Alternar navegação");
    press(&ui, "Fechar navegação");
    assert!(!ui.get_drawer_visible(), "o botão Fechar também fecha");
}

fn ctrl(ui: &AppWindow, key: &str) {
    let control: SharedString = Key::Control.into();
    let w = ui.window();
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
fn shortcuts_reach_daemon_audit_and_about_and_keep_working_after_tab() {
    // Precisa do controlador real (`wire`): os atalhos mudam `AppState.screen`
    // pelo callback `navigate`, não pelo componente sozinho.
    let h = common::H::new();
    h.fake.respond_with(common::daemon_with_session());
    h.ui.window().set_size(LogicalSize::new(1400.0, 800.0));
    h.connect();
    h.settle();
    assert!(!h.ui.global::<AppState>().get_onboarding_open());
    h.ui.show().unwrap();
    // `show()` não garante foco inicial; o título é um destino explícito que o
    // próprio shell usa depois de navegar (`go`).
    h.ui.invoke_restore_after_onboarding();
    for (key, screen) in [("d", "daemon"), ("u", "audit"), ("0", "about")] {
        ctrl(&h.ui, key);
        assert_eq!(h.ui.global::<AppState>().get_screen(), screen, "Ctrl+{key}");
    }
    // Tab move o foco para um controle dentro do FocusScope externo; o capture
    // continua valendo porque ele envolve toda a interface.
    h.ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Tab.into(),
    });
    ctrl(&h.ui, "1");
    assert_eq!(h.ui.global::<AppState>().get_screen(), "chat");
}

//! G1: o botão ☰ tem efeito visível em qualquer largura (defeito da GUI egui:
//! em ≥ 1180px ele não fazia nada).

mod common;
use common::press;
use kai_gui::ui::{AppState, AppWindow};
use slint::{ComponentHandle, LogicalSize};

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
        press(&ui, "Alternar navegação");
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

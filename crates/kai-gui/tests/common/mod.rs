//! Utilitários compartilhados pelos testes de comportamento da GUI.
#![allow(dead_code)]

use i_slint_backend_testing::ElementHandle;
use slint::ComponentHandle;

thread_local! {
    static READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Inicia o backend de testes do Slint uma vez por thread.
pub fn init() {
    READY.with(|r| {
        if !r.get() {
            i_slint_backend_testing::init_no_event_loop();
            r.set(true);
        }
    });
}

/// Aciona o controle com esse rótulo acessível (como o Orca ou um clique faria).
pub fn press(ui: &impl i_slint_backend_testing::ElementRoot, label: &str) {
    let found: Vec<_> = ElementHandle::find_by_accessible_label(ui, label).collect();
    assert!(!found.is_empty(), "controle '{label}' não encontrado");
    found[0].invoke_accessible_default_action();
}

pub fn exists(ui: &impl i_slint_backend_testing::ElementRoot, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .is_some()
}

/// Preenche o campo com esse rótulo acessível.
pub fn type_into(ui: &impl i_slint_backend_testing::ElementRoot, label: &str, text: &str) {
    let found: Vec<_> = ElementHandle::find_by_accessible_label(ui, label)
        .filter(|e| e.accessible_value().is_some())
        .collect();
    assert!(!found.is_empty(), "campo '{label}' não encontrado");
    found[0].set_accessible_value(text);
}

pub fn sized<T: ComponentHandle>(ui: &T, width: f32) {
    ui.window().set_size(slint::LogicalSize::new(width, 800.0));
}

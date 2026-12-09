//! Sobre: versão do daemon, licença, selo do Slint (licença royalty-free) e links.

mod common;
use common::{daemon_with_session, exists, press, H};
use kai_gui::ui::AppState;
use slint::ComponentHandle;

fn open() -> H {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.ctx.navigate("about");
    h.settle();
    h
}

#[test]
fn shows_version_and_license() {
    let h = open();
    assert!(exists(&h.ui, "Versão 0.1.0"));
    assert!(exists(
        &h.ui,
        "kAI Assistant é software livre, distribuído sob a licença MIT."
    ));
}

#[test]
fn unknown_version_is_said_plainly() {
    let h = H::new();
    h.ctx.navigate("about");
    assert!(exists(&h.ui, "Versão desconhecida (daemon desconectado)"));
}

#[test]
fn shows_the_made_with_slint_badge() {
    let h = open();
    assert!(exists(&h.ui, "#MadeWithSlint"));
}

#[test]
fn links_open_in_the_browser_and_say_so() {
    for (label, url) in [
        (
            "Abrir o repositório",
            "https://github.com/joao-pedro-gms/kai-assistant",
        ),
        (
            "Abrir a licença MIT",
            "https://github.com/joao-pedro-gms/kai-assistant/blob/master/LICENSE",
        ),
        (
            "Relatar um problema",
            "https://github.com/joao-pedro-gms/kai-assistant/issues",
        ),
        ("Abrir o site do Slint", "https://slint.dev"),
    ] {
        let h = open();
        press(&h.ui, label);
        let toast = h.ui.global::<AppState>().get_toast().to_string();
        assert!(toast.contains(url), "{label}: {toast}");
    }
}

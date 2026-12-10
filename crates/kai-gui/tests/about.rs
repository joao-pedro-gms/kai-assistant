//! Sobre: versões da interface e do daemon, licença, selo do Slint (licença
//! royalty-free), links e endereços copiáveis quando o navegador falha.

mod common;
use common::{daemon_with_session, exists, press, H};
use i_slint_backend_testing::ElementHandle;
use kai_gui::ui::{AboutState, AppState};
use slint::ComponentHandle;

fn open() -> H {
    let h = H::new();
    // Alto o bastante para os três cartões da tela; o selo do Slint fica no fim
    // do ScrollView e a busca de acessibilidade só vê o que está montado.
    h.ui.window()
        .set_size(slint::LogicalSize::new(1300.0, 1500.0));
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.ctx.navigate("about");
    h.settle();
    h
}

#[test]
fn shows_gui_and_daemon_versions_separately() {
    let h = open();
    assert!(exists(&h.ui, "Interface 0.1.0"));
    assert!(exists(&h.ui, "Daemon 0.1.0"));
    assert!(exists(
        &h.ui,
        "kAI Assistant é software livre, distribuído sob a licença MIT."
    ));
}

#[test]
fn offline_keeps_the_gui_version_and_says_the_daemon_one_is_unknown() {
    let h = H::new();
    h.ctx.navigate("about");
    assert!(exists(&h.ui, "Interface 0.1.0"));
    assert!(exists(
        &h.ui,
        "Daemon desconectado; a versão dele não pode ser confirmada agora."
    ));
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

#[test]
fn url_stays_selectable_and_failure_persists_with_the_address() {
    let h = open();
    let url = "https://github.com/joao-pedro-gms/kai-assistant/blob/master/LICENSE";
    h.ui.global::<AboutState>()
        .invoke_link_opened(url.into(), false);
    let app = h.ui.global::<AppState>();
    assert!(
        app.get_persistent_notice().contains(url),
        "o erro precisa manter o endereço: {}",
        app.get_persistent_notice()
    );
    let box_url =
        ElementHandle::find_by_accessible_label(&h.ui, "Endereço do repositório (copiável)")
            .find(|e| e.accessible_read_only() == Some(true))
            .expect("endereço copiável");
    assert_eq!(box_url.accessible_value().as_deref(), Some(url));
}

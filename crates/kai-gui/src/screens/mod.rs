//! Uma controladora por tela. Cada uma expõe `wire` (liga callbacks), e
//! opcionalmente `on_reply` (respostas com a etiqueta `"<tela>:<ação>"`),
//! `on_event`, `on_connected` e `on_enter` (ao abrir a tela).

use crate::Ctx;
use kai_protocol::EventEnvelope;
use serde_json::Value;
use std::rc::Rc;

pub mod about;
pub mod approvals;
pub mod audit;
pub mod chat;
pub mod daemon;
pub mod jobs;
pub mod media;
pub mod memory;
pub mod onboarding;
pub mod providers;
pub mod sessions;
pub mod settings;
pub mod tokens;
pub mod tools;

pub type Reply = Result<Value, String>;

pub fn wire(ctx: &Rc<Ctx>) {
    chat::wire(ctx);
    approvals::wire(ctx);
    sessions::wire(ctx);
    jobs::wire(ctx);
    memory::wire(ctx);
    providers::wire(ctx);
    tools::wire(ctx);
    tokens::wire(ctx);
    media::wire(ctx);
    daemon::wire(ctx);
    audit::wire(ctx);
    settings::wire(ctx);
    about::wire(ctx);
    onboarding::wire(ctx);
}

pub fn on_connected(ctx: &Ctx) {
    chat::on_connected(ctx);
    approvals::refresh(ctx);
    onboarding::on_connected(ctx);
    let screen = ctx
        .ui()
        .global::<crate::ui::AppState>()
        .get_screen()
        .to_string();
    if screen != "chat" && screen != "approvals" {
        on_enter(ctx, &screen);
    }
}

use slint::ComponentHandle;

pub fn on_enter(ctx: &Ctx, screen: &str) {
    if !ctx.connected.get() {
        return;
    }
    match screen {
        "approvals" => approvals::refresh(ctx),
        "sessions" => sessions::on_enter(ctx),
        "jobs" => jobs::on_enter(ctx),
        "memory" => memory::on_enter(ctx),
        "providers" => providers::on_enter(ctx),
        "tools" => tools::on_enter(ctx),
        "tokens" => tokens::on_enter(ctx),
        "media" => media::on_enter(ctx),
        "daemon" => daemon::on_enter(ctx),
        "audit" => audit::on_enter(ctx),
        "settings" => settings::on_enter(ctx),
        _ => {}
    }
}

pub fn on_reply(ctx: &Ctx, tag: &str, result: Reply) {
    let (screen, action) = tag.split_once(':').unwrap_or((tag, ""));
    match screen {
        "app" => app_reply(ctx, action, result),
        "chat" => chat::on_reply(ctx, action, result),
        "approvals" => approvals::on_reply(ctx, action, result),
        "sessions" => sessions::on_reply(ctx, action, result),
        "jobs" => jobs::on_reply(ctx, action, result),
        "memory" => memory::on_reply(ctx, action, result),
        "providers" => providers::on_reply(ctx, action, result),
        "tools" => tools::on_reply(ctx, action, result),
        "tokens" => tokens::on_reply(ctx, action, result),
        "media" => media::on_reply(ctx, action, result),
        "daemon" => daemon::on_reply(ctx, action, result),
        "audit" => audit::on_reply(ctx, action, result),
        "settings" => settings::on_reply(ctx, action, result),
        "about" => about::on_reply(ctx, action, result),
        "onboarding" => onboarding::on_reply(ctx, action, result),
        _ => {}
    }
}

pub fn on_event(ctx: &Ctx, ev: &EventEnvelope) {
    chat::on_event(ctx, ev);
    approvals::on_event(ctx, ev);
    onboarding::on_event(ctx, ev);
}

fn app_reply(ctx: &Ctx, action: &str, result: Reply) {
    if action == "start_daemon" {
        match result {
            Ok(v) => ctx.toast(
                "info",
                format!(
                    "Daemon iniciado ({}). Conectando…",
                    v["how"].as_str().unwrap_or("processo")
                ),
            ),
            Err(e) => ctx.toast("error", format!("Não foi possível iniciar o daemon: {e}")),
        }
    }
}

//! Onboarding (spec 5.6): daemon → provedor → chave → teste → primeira
//! resposta → concluir. Abre sozinho na primeira conexão quando não há
//! provedor real configurado; pode ser pulado e refeito nas Configurações.
//!
//! Segredo: o valor digitado sai do campo direto para `secret.set` e o campo é
//! limpo na hora; nunca vai para estado, log, toast ou mensagem de erro.

use super::Reply;
use crate::sound::Sfx;
use crate::ui::{AppState, OnboardingPresetRow, OnboardingState};
use crate::{with, Ctx};
use kai_protocol::{methods, EventEnvelope};
use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

/// Passos (espelham `OnboardingState.step`).
const DAEMON: i32 = 0;
const PROVIDER: i32 = 1;
const KEY: i32 = 2;
const TEST: i32 = 3;
const REPLY: i32 = 4;
const DONE: i32 = 5;

const FIRST_PROMPT: &str = "Olá! Responda em uma frase curta, em português: você está funcionando?";

#[derive(Default)]
struct Model {
    presets: Vec<Value>,
    /// Última resposta de `config.get` (provedores e rotas).
    config: Value,
    /// Aguardando `run.finished` da mensagem de teste.
    waiting: bool,
    /// Sessão usada pela mensagem de teste do onboarding.
    session_id: Option<String>,
}

thread_local! {
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
}

fn model<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    MODEL.with(|m| f(&mut m.borrow_mut()))
}

// ------------------------------------------------------------------- wiring --

pub fn wire(ctx: &Rc<Ctx>) {
    model(|m| *m = Model::default());
    let ui = ctx.ui();
    let st = ui.global::<OnboardingState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, fetch));
    let w = ctx.weak();
    st.on_next(move || with(&w, next));
    let w = ctx.weak();
    st.on_back(move || with(&w, back));
    let w = ctx.weak();
    st.on_skip(move || with(&w, |c| close(c, false)));
    let w = ctx.weak();
    st.on_finish(move || with(&w, |c| close(c, true)));
    let w = ctx.weak();
    st.on_pick(move |id| with(&w, |c| pick(c, id.as_str())));
    let w = ctx.weak();
    st.on_save_key(move || with(&w, save_key));
    let w = ctx.weak();
    st.on_keep_key(move || with(&w, upsert));
    let w = ctx.weak();
    st.on_test(move || with(&w, test));
    let w = ctx.weak();
    st.on_send_first(move || with(&w, send_first));
}

fn ob(ctx: &Ctx) -> crate::ui::AppWindow {
    ctx.ui()
}

/// Abre o assistente do começo (primeira execução ou "Refazer o onboarding").
pub fn open(ctx: &Ctx) {
    model(|m| {
        m.waiting = false;
        m.session_id = None;
    });
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    s.set_step(DAEMON);
    s.set_chosen("".into());
    s.set_model("".into());
    s.set_key("".into());
    s.set_busy(false);
    s.set_error("".into());
    s.set_info("".into());
    s.set_test_ok(false);
    s.set_test_detail("".into());
    s.set_reply("".into());
    ui.global::<AppState>().set_onboarding_open(true);
}

fn is_open(ctx: &Ctx) -> bool {
    ctx.ui().global::<AppState>().get_onboarding_open()
}

/// Fecha. `finished`: concluiu (vai para a Conversa); senão foi pulado.
/// Nos dois casos não reabre sozinho; dá para refazer nas Configurações.
fn close(ctx: &Ctx, finished: bool) {
    model(|m| {
        m.waiting = false;
        m.session_id = None;
    });
    let ui = ob(ctx);
    ui.global::<OnboardingState>().set_key("".into());
    ui.global::<AppState>().set_onboarding_open(false);
    ctx.prefs.borrow_mut().onboarding_done = true;
    ctx.save_prefs();
    if finished {
        ctx.navigate("chat");
    }
}

pub fn on_connected(ctx: &Ctx) {
    if ctx.prefs.borrow().onboarding_done || is_open(ctx) {
        return;
    }
    ctx.call("onboarding:check", methods::CONFIG_GET, json!({}));
}

/// Abre só se a resposta for legível e não houver provedor além do `mock`
/// (o daemon sempre tem ao menos um provedor; o padrão é o `mock`).
fn needs_onboarding(cfg: &Value) -> bool {
    match cfg["providers"].as_array() {
        Some(list) => list.iter().all(|p| p["kind"].as_str() == Some("mock")),
        None => false,
    }
}

fn fetch(ctx: &Ctx) {
    ctx.call("onboarding:presets", methods::PROVIDER_PRESETS, json!({}));
    ctx.call("onboarding:config", methods::CONFIG_GET, json!({}));
}

// ------------------------------------------------------------------ passos --

fn set_step(ctx: &Ctx, step: i32) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    s.set_error("".into());
    s.set_info("".into());
    s.set_step(step);
}

fn chosen(ctx: &Ctx) -> Option<Value> {
    let id = ob(ctx).global::<OnboardingState>().get_chosen().to_string();
    model(|m| {
        m.presets
            .iter()
            .find(|p| p["id"].as_str() == Some(id.as_str()))
            .cloned()
    })
}

fn secret_name(preset: &Value) -> String {
    preset["secret_name"].as_str().unwrap_or("").to_string()
}

fn next(ctx: &Ctx) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    if s.get_busy() {
        return;
    }
    match s.get_step() {
        DAEMON if ctx.connected.get() => {
            set_step(ctx, PROVIDER);
            fetch(ctx);
        }
        PROVIDER => {
            let Some(p) = chosen(ctx) else { return };
            if secret_name(&p).is_empty() {
                upsert(ctx);
            } else {
                set_step(ctx, KEY);
            }
        }
        TEST if s.get_test_ok() => set_step(ctx, REPLY),
        _ => {}
    }
}

fn back(ctx: &Ctx) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    if s.get_busy() {
        return;
    }
    s.set_key("".into());
    let step = s.get_step();
    let needs_key = chosen(ctx).map(|p| !secret_name(&p).is_empty());
    let prev = match step {
        TEST if needs_key == Some(false) => PROVIDER,
        REPLY => {
            s.set_test_ok(false);
            TEST
        }
        n if n > DAEMON && n < DONE => n - 1,
        n => n,
    };
    set_step(ctx, prev);
}

fn pick(ctx: &Ctx, id: &str) {
    let Some(p) = model(|m| {
        m.presets
            .iter()
            .find(|p| p["id"].as_str() == Some(id))
            .cloned()
    }) else {
        return;
    };
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    s.set_chosen(id.into());
    s.set_secret_name(secret_name(&p).into());
    s.set_chosen_needs_key(!secret_name(&p).is_empty());
    s.set_key_configured(p["secret_configured"].as_bool().unwrap_or(false));
    s.set_test_ok(false);
    s.set_error("".into());
}

fn save_key(ctx: &Ctx) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    if s.get_busy() {
        return;
    }
    let Some(p) = chosen(ctx) else { return };
    let name = secret_name(&p);
    // Tira o valor do campo antes de qualquer outra coisa.
    let value = s.get_key();
    s.set_key("".into());
    if value.is_empty() || name.is_empty() {
        return;
    }
    s.set_error("".into());
    s.set_busy(true);
    ctx.call(
        "onboarding:secret",
        methods::SECRET_SET,
        json!({"name": name, "value": value.as_str()}),
    );
}

fn upsert(ctx: &Ctx) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    // Limpa qualquer segredo digitado mesmo ao reutilizar a chave já guardada.
    s.set_key("".into());
    let Some(p) = chosen(ctx) else { return };
    let id = p["id"].as_str().unwrap_or("").to_string();
    let mut provider = json!({"name": id, "kind": id});
    let name = secret_name(&p);
    if !name.is_empty() {
        provider["api_key"] = json!(format!("secret://{name}"));
    }
    let model_id = s.get_model().trim().to_string();
    if !model_id.is_empty() && id != "mock" {
        provider["model"] = json!(model_id);
    }
    s.set_error("".into());
    s.set_busy(true);
    ctx.call(
        "onboarding:upsert",
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": provider}),
    );
}

/// Rota padrão nova quando a atual está vazia ou só aponta para `mock`.
fn default_route(provider: &str, model_id: &str) -> Option<Value> {
    if model_id.is_empty() || provider == "mock" {
        return None;
    }
    model(|m| {
        let cfg = &m.config;
        let mocks: Vec<&str> = cfg["providers"]
            .as_array()
            .map(|l| {
                l.iter()
                    .filter(|p| p["kind"].as_str() == Some("mock"))
                    .filter_map(|p| p["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        let current = cfg["routing"]["default"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let only_mock = current
            .iter()
            .all(|t| mocks.contains(&t["provider"].as_str().unwrap_or("")));
        if !cfg["providers"].is_array() || !only_mock {
            return None;
        }
        let mut routing = if cfg["routing"].is_object() {
            cfg["routing"].clone()
        } else {
            json!({})
        };
        routing["default"] = json!([{"provider": provider, "model": model_id}]);
        Some(routing)
    })
}

fn after_upsert(ctx: &Ctx) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    let provider = s.get_chosen().to_string();
    let model_id = s.get_model().trim().to_string();
    match default_route(&provider, &model_id) {
        Some(routing) => ctx.call(
            "onboarding:route",
            methods::CONFIG_SECTION_SET,
            json!({"section": "routing", "value": routing}),
        ),
        None => {
            s.set_busy(false);
            set_step(ctx, TEST);
        }
    }
}

fn test(ctx: &Ctx) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    if s.get_busy() {
        return;
    }
    s.set_error("".into());
    s.set_test_ok(false);
    s.set_busy(true);
    s.set_info("Testando a conexão…".into());
    ctx.call(
        "onboarding:test",
        methods::PROVIDER_TEST,
        json!({"name": s.get_chosen().as_str()}),
    );
}

fn send_first(ctx: &Ctx) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    if s.get_busy() {
        return;
    }
    if ctx.chat.borrow().busy {
        s.set_error("A conversa atual ainda está respondendo; aguarde e tente de novo.".into());
        return;
    }
    let sid = ctx.chat.borrow().session.as_ref().map(|x| x.id.clone());
    model(|m| {
        m.waiting = true;
        m.session_id = sid.clone();
    });
    s.set_error("".into());
    s.set_busy(true);
    s.set_info("Aguardando a resposta do modelo…".into());
    match sid {
        Some(sid) => {
            ctx.call(
                "onboarding:send",
                methods::SESSION_SEND,
                json!({"session_id": sid, "prompt": FIRST_PROMPT}),
            );
            ctx.play(Sfx::Send);
        }
        None => {
            ctx.call(
                "onboarding:create",
                methods::SESSION_CREATE,
                json!({"title": crate::fmt::short(FIRST_PROMPT, 48)}),
            );
        }
    }
}

// ------------------------------------------------------------------ replies --

fn fail(ctx: &Ctx, what: &str, e: &str) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    s.set_busy(false);
    s.set_info("".into());
    s.set_error(format!("Não foi possível {what}: {e}").into());
    ctx.play(Sfx::Error);
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    match (action, result) {
        ("check", Ok(v)) => {
            if needs_onboarding(&v) && !ctx.prefs.borrow().onboarding_done {
                model(|m| m.config = v);
                open(ctx);
            }
        }
        ("check", Err(_)) => {}
        ("presets", Ok(v)) => {
            let list = v.as_array().cloned().unwrap_or_default();
            let rows: Vec<OnboardingPresetRow> = list
                .iter()
                .map(|p| OnboardingPresetRow {
                    id: p["id"].as_str().unwrap_or("").into(),
                    base_url: p["base_url"].as_str().unwrap_or("").into(),
                    configured: p["secret_configured"].as_bool().unwrap_or(false),
                    needs_key: !secret_name(p).is_empty(),
                })
                .collect();
            model(|m| m.presets = list);
            s.set_presets(ModelRc::new(VecModel::from(rows)));
        }
        ("presets", Err(e)) => fail(ctx, "listar os provedores", &e),
        ("config", Ok(v)) => model(|m| m.config = v),
        ("config", Err(_)) => {}
        ("secret", Ok(_)) => {
            s.set_key_configured(true);
            upsert(ctx);
        }
        ("secret", Err(e)) => {
            // O campo já foi limpo no envio; a mensagem vem do daemon, que
            // nunca ecoa o valor.
            s.set_key("".into());
            fail(ctx, "guardar a chave", &e);
        }
        ("upsert", Ok(_)) => after_upsert(ctx),
        ("upsert", Err(e)) => fail(ctx, "salvar o provedor", &e),
        ("route", Ok(_)) => {
            s.set_busy(false);
            set_step(ctx, TEST);
        }
        ("route", Err(e)) => {
            s.set_busy(false);
            set_step(ctx, TEST);
            s.set_error(format!("Provedor salvo, mas a rota padrão não mudou: {e}").into());
        }
        ("test", Ok(v)) => {
            s.set_busy(false);
            s.set_info("".into());
            let detail = v["detail"].as_str().unwrap_or("").to_string();
            let ms = v["latency_ms"].as_u64().unwrap_or(0);
            if v["ok"].as_bool().unwrap_or(false) {
                s.set_test_ok(true);
                s.set_test_detail(format!("{detail} ({ms} ms)").into());
            } else {
                s.set_test_ok(false);
                s.set_test_detail("".into());
                s.set_error(
                    format!(
                        "O teste falhou: {detail}. Confira a chave e o modelo e tente de novo."
                    )
                    .into(),
                );
                ctx.play(Sfx::Error);
            }
        }
        ("test", Err(e)) => fail(ctx, "testar a conexão", &e),
        ("create", Ok(v)) => {
            let sid = v["id"].as_str().unwrap_or("").to_string();
            if sid.is_empty() {
                model(|m| {
                    m.waiting = false;
                    m.session_id = None;
                });
                fail(ctx, "criar a sessão", "resposta inválida do daemon");
                return;
            }
            super::chat::on_reply(ctx, "created", Ok(v));
            model(|m| m.session_id = Some(sid.clone()));
            ctx.call(
                "onboarding:send",
                methods::SESSION_SEND,
                json!({"session_id": sid, "prompt": FIRST_PROMPT}),
            );
            ctx.play(Sfx::Send);
        }
        ("create", Err(e)) => {
            model(|m| {
                m.waiting = false;
                m.session_id = None;
            });
            fail(ctx, "criar a sessão", &e);
        }
        ("send", Ok(v)) => {
            if let Some(r) = v["run_id"].as_str() {
                ctx.chat.borrow_mut().run_id = Some(r.to_string());
            }
        }
        ("send", Err(e)) => {
            model(|m| {
                m.waiting = false;
                m.session_id = None;
            });
            fail(ctx, "enviar a primeira mensagem", &e);
        }
        _ => {}
    }
}

// ------------------------------------------------------------------- events --

pub fn on_event(ctx: &Ctx, ev: &EventEnvelope) {
    if !model(|m| m.waiting) {
        return;
    }
    let expected = model(|m| m.session_id.clone())
        .or_else(|| ctx.chat.borrow().session.as_ref().map(|s| s.id.clone()));
    if expected.is_some_and(|id| id != ev.session_id) {
        return;
    }
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    match ev.kind.as_str() {
        "run.finished" => {
            model(|m| {
                m.waiting = false;
                m.session_id = None;
            });
            let mut text = ev.payload["text"].as_str().unwrap_or("").to_string();
            if text.is_empty() {
                text = ctx
                    .chat
                    .borrow()
                    .msgs
                    .iter()
                    .rev()
                    .find(|m| m.role == "assistant")
                    .map(|m| m.text.clone())
                    .unwrap_or_default();
            }
            s.set_busy(false);
            s.set_reply(text.into());
            set_step(ctx, DONE);
        }
        "run.error" => {
            model(|m| {
                m.waiting = false;
                m.session_id = None;
            });
            let err = ev.payload["error"].as_str().unwrap_or("erro desconhecido");
            fail(ctx, "obter a primeira resposta", err);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mock_or_empty_needs_onboarding() {
        assert!(needs_onboarding(&json!({"providers": []})));
        assert!(needs_onboarding(
            &json!({"providers": [{"name": "mock", "kind": "mock"}]})
        ));
        assert!(!needs_onboarding(
            &json!({"providers": [{"name": "o", "kind": "openai"}]})
        ));
        assert!(!needs_onboarding(&json!({"ok": true})));
    }
}

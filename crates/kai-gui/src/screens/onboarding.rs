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
use std::time::Duration;

/// Passos (espelham `OnboardingState.step`).
const DAEMON: i32 = 0;
const PROVIDER: i32 = 1;
const KEY: i32 = 2;
const TEST: i32 = 3;
const REPLY: i32 = 4;
const DONE: i32 = 5;

const FIRST_PROMPT: &str = "Olá! Responda em uma frase curta, em português: você está funcionando?";
const DEMO_TITLE: &str = "Demonstração do onboarding";

#[derive(Default)]
struct Model {
    presets: Vec<Value>,
    /// Última resposta de `config.get` (provedores e rotas).
    config: Value,
    /// Aguardando `run.finished` da mensagem de teste.
    waiting: bool,
    /// Sessão usada pela mensagem de teste do onboarding.
    session_id: Option<String>,
    run_id: Option<String>,
    early_terminal: Vec<EventEnvelope>,
    generation: u64,
    attempt: u64,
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
    let w = ctx.weak();
    st.on_cancel_first(move || with(&w, cancel_first));
    st.set_demo_prompt(FIRST_PROMPT.into());
    st.set_demo_title(DEMO_TITLE.into());
}

fn call(ctx: &Ctx, action: &str, method: &str, params: Value) {
    let generation = model(|m| m.generation);
    ctx.call(&format!("onboarding:{action}:{generation}"), method, params);
}

fn ob(ctx: &Ctx) -> crate::ui::AppWindow {
    ctx.ui()
}

/// Abre o assistente do começo (primeira execução ou "Refazer o onboarding").
pub fn open(ctx: &Ctx) {
    model(|m| {
        let generation = m.generation.wrapping_add(1);
        *m = Model {
            generation,
            ..Model::default()
        };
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
    s.set_can_cancel(false);
    ui.global::<AppState>().set_onboarding_open(true);
}

fn is_open(ctx: &Ctx) -> bool {
    ctx.ui().global::<AppState>().get_onboarding_open()
}

/// Fecha. `finished`: concluiu (vai para a Conversa); senão foi pulado.
/// Nos dois casos não reabre sozinho; dá para refazer nas Configurações.
fn close(ctx: &Ctx, finished: bool) {
    model(|m| {
        m.generation = m.generation.wrapping_add(1);
        m.waiting = false;
        m.session_id = None;
        m.run_id = None;
        m.early_terminal.clear();
    });
    let ui = ob(ctx);
    ui.global::<OnboardingState>().set_key("".into());
    ui.global::<AppState>().set_onboarding_open(false);
    ctx.prefs.borrow_mut().onboarding_done = true;
    ctx.save_prefs();
    if finished {
        ctx.navigate("chat");
    }
    ui.global::<OnboardingState>().invoke_closed(finished);
}

pub fn on_connected(ctx: &Ctx) {
    if is_open(ctx) {
        recover_demo(ctx);
        return;
    }
    if ctx.prefs.borrow().onboarding_done {
        return;
    }
    call(ctx, "check", methods::CONFIG_GET, json!({}));
}

pub fn on_disconnected(ctx: &Ctx) {
    if is_open(ctx) {
        if model(|m| m.waiting) {
            let ui = ob(ctx);
            let s = ui.global::<OnboardingState>();
            s.set_can_cancel(false);
            s.set_info("Conexão perdida. A resposta será verificada na reconexão.".into());
        }
    } else if !ctx.prefs.borrow().onboarding_done {
        open(ctx);
    }
}

/// Abre só se a resposta for legível e não houver provedor além do `mock`
/// (o daemon sempre tem ao menos um provedor; o padrão é o `mock`).
fn needs_onboarding(cfg: &Value) -> bool {
    match cfg["providers"].as_array() {
        // Lista vazia é resposta ilegível, não "só o mock": `all` vazio abriria
        // o assistente em qualquer config.get incompleto.
        Some(list) => !list.is_empty() && list.iter().all(|p| p["kind"].as_str() == Some("mock")),
        None => false,
    }
}

fn fetch(ctx: &Ctx) {
    call(ctx, "presets", methods::PROVIDER_PRESETS, json!({}));
    call(ctx, "config", methods::CONFIG_GET, json!({}));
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
    call(
        ctx,
        "secret",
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
    call(
        ctx,
        "upsert",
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
        Some(routing) => call(
            ctx,
            "route",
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
    call(
        ctx,
        "test",
        methods::PROVIDER_TEST,
        json!({"name": s.get_chosen().as_str()}),
    );
}

fn send_first(ctx: &Ctx) {
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    if s.get_busy() || !ctx.connected.get() || s.get_step() != REPLY {
        return;
    }
    let attempt = model(|m| {
        m.waiting = true;
        m.session_id = None;
        m.run_id = None;
        m.early_terminal.clear();
        m.attempt = m.attempt.wrapping_add(1);
        (m.generation, m.attempt)
    });
    s.set_error("".into());
    s.set_busy(true);
    s.set_info("Criando a conversa de demonstração…".into());
    demo_call(
        ctx,
        "create",
        methods::SESSION_CREATE,
        json!({"title": DEMO_TITLE}),
    );
    let weak = ctx.weak();
    slint::Timer::single_shot(Duration::from_secs(90), move || {
        with(&weak, |c| {
            if model(|m| m.waiting && (m.generation, m.attempt) == attempt) {
                if c.connected.get() && model(|m| m.session_id.is_some()) {
                    recover_demo(c);
                } else {
                    fail_demo(
                        c,
                        "Tempo esgotado. Uma nova tentativa usará outra conversa de demonstração.",
                    );
                }
            }
        });
    });
}

fn demo_call(ctx: &Ctx, action: &str, method: &str, params: Value) {
    let attempt = model(|m| m.attempt);
    call(ctx, &format!("{action}:{attempt}"), method, params);
}

fn recover_demo(ctx: &Ctx) {
    if let Some(sid) = model(|m| m.waiting.then(|| m.session_id.clone()).flatten()) {
        demo_call(
            ctx,
            "recover",
            methods::SESSION_GET,
            json!({"session_id": sid, "after_event": 0}),
        );
    }
}

fn cancel_first(ctx: &Ctx) {
    let scope = model(|m| Some((m.session_id.clone()?, m.run_id.clone()?)));
    if let Some((sid, run)) = scope.filter(|_| ctx.connected.get()) {
        let ui = ob(ctx);
        let s = ui.global::<OnboardingState>();
        if !s.get_can_cancel() {
            return;
        }
        s.set_can_cancel(false);
        s.set_info("Cancelamento solicitado…".into());
        demo_call(
            ctx,
            "cancel",
            methods::SESSION_CANCEL,
            json!({"session_id": sid, "run_id": run}),
        );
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

fn fail_demo(ctx: &Ctx, message: &str) {
    model(|m| {
        m.waiting = false;
        m.early_terminal.clear();
    });
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    s.set_busy(false);
    s.set_can_cancel(false);
    s.set_info("".into());
    s.set_error(message.into());
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let Some((action, generation)) = action.rsplit_once(':') else {
        return;
    };
    if generation.parse::<u64>().ok() != Some(model(|m| m.generation)) {
        return;
    }
    if action != "check" && !is_open(ctx) {
        return;
    }
    let action = if let Some((action, attempt)) = action.split_once(':') {
        if !model(|m| m.waiting && attempt.parse::<u64>().ok() == Some(m.attempt)) {
            return;
        }
        action
    } else {
        action
    };
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    match (action, result) {
        ("check", Ok(v)) => {
            if needs_onboarding(&v) && !ctx.prefs.borrow().onboarding_done && !is_open(ctx) {
                open(ctx);
                model(|m| m.config = v);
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
            model(|m| m.session_id = Some(sid.clone()));
            super::chat::reload_sessions(ctx);
            s.set_info("Aguardando a resposta do modelo…".into());
            demo_call(
                ctx,
                "send",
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
                let terminal = model(|m| {
                    m.run_id = Some(r.to_string());
                    std::mem::take(&mut m.early_terminal)
                        .into_iter()
                        .find(|event| event.payload["run_id"].as_str() == Some(r))
                });
                s.set_can_cancel(ctx.connected.get());
                if let Some(event) = terminal {
                    on_event(ctx, &event);
                }
            } else {
                fail_demo(ctx, "O daemon não identificou a execução. Confira a conversa de demonstração antes de tentar novamente.");
            }
        }
        ("send", Err(e)) => {
            fail_demo(
                ctx,
                &format!("Não foi possível confirmar a mensagem de teste: {e}"),
            );
            ctx.play(Sfx::Error);
        }
        ("cancel", Ok(_)) => {}
        ("cancel", Err(e)) => {
            s.set_error(format!("Não foi possível confirmar o cancelamento: {e}").into());
            recover_demo(ctx);
        }
        ("recover", Ok(v)) => {
            let events: Vec<EventEnvelope> =
                serde_json::from_value(v["events"].clone()).unwrap_or_default();
            for event in events {
                on_event(ctx, &event);
            }
            if model(|m| m.waiting) {
                let run = model(|m| m.run_id.clone());
                if run
                    .as_deref()
                    .is_some_and(|id| v["run"]["run_id"].as_str() == Some(id))
                {
                    s.set_can_cancel(v["run"]["status"] != "cancelling");
                    s.set_info("A execução continua. Aguarde ou solicite o cancelamento.".into());
                } else {
                    fail_demo(ctx, "Não foi possível confirmar o resultado. Confira a conversa de demonstração ou faça um novo teste.");
                }
            }
        }
        ("recover", Err(e)) => fail_demo(
            ctx,
            &format!("Não foi possível verificar a demonstração: {e}"),
        ),
        _ => {}
    }
}

// ------------------------------------------------------------------- events --

pub fn on_event(ctx: &Ctx, ev: &EventEnvelope) {
    if !is_open(ctx)
        || !matches!(
            ev.kind.as_str(),
            "run.finished" | "run.cancelled" | "run.error"
        )
    {
        return;
    }
    let Some(run) = ev.payload["run_id"].as_str() else {
        return;
    };
    if !model(|m| {
        if !m.waiting || m.session_id.as_deref() != Some(ev.session_id.as_str()) {
            return false;
        }
        if m.run_id.is_none() && m.early_terminal.len() < 16 {
            m.early_terminal.push(ev.clone());
        }
        m.run_id.as_deref() == Some(run)
    }) {
        return;
    }
    let ui = ob(ctx);
    let s = ui.global::<OnboardingState>();
    match ev.kind.as_str() {
        "run.finished" if ev.payload["status"] != "cancelled" => {
            model(|m| {
                m.waiting = false;
                m.session_id = None;
            });
            let text = ev.payload["text"].as_str().unwrap_or("");
            if text.trim().is_empty() {
                fail_demo(
                    ctx,
                    "A demonstração terminou sem texto. Você pode testar novamente.",
                );
                return;
            }
            s.set_busy(false);
            s.set_can_cancel(false);
            s.set_reply(text.into());
            set_step(ctx, DONE);
        }
        "run.cancelled" | "run.finished" => {
            fail_demo(ctx, "Demonstração cancelada. Você pode testar novamente.")
        }
        "run.error" => {
            let err = ev.payload["error"].as_str().unwrap_or("erro desconhecido");
            fail_demo(
                ctx,
                &format!("Não foi possível obter a primeira resposta: {err}"),
            );
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mock_needs_onboarding() {
        assert!(!needs_onboarding(&json!({"providers": []})));
        assert!(needs_onboarding(
            &json!({"providers": [{"name": "mock", "kind": "mock"}]})
        ));
        assert!(!needs_onboarding(
            &json!({"providers": [{"name": "o", "kind": "openai"}]})
        ));
        assert!(!needs_onboarding(&json!({"ok": true})));
    }
}

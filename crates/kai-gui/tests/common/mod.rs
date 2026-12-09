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

// ---------------------------------------------------------------- harness --

use kai_gui::backend::{FakeBackend, Inbound};
use kai_gui::sound::{RecordingSound, Sfx};
use kai_gui::ui::AppWindow;
use kai_gui::Ctx;
use serde_json::{json, Value};
use std::rc::Rc;

/// Janela real + controlador real + daemon falso.
pub struct H {
    pub ui: AppWindow,
    pub ctx: Rc<Ctx>,
    pub fake: Rc<FakeBackend>,
    pub sounds: Rc<RecordingSound>,
}

impl H {
    pub fn new() -> Self {
        init();
        let ui = AppWindow::new().unwrap();
        sized(&ui, 1300.0);
        let fake = Rc::new(FakeBackend::default());
        let sounds = Rc::new(RecordingSound::default());
        let ctx = Ctx::new(
            &ui,
            Box::new(fake.clone()),
            Box::new(sounds.clone()),
            kai_gui::prefs::Prefs::ephemeral(),
        );
        kai_gui::wire(&ctx);
        Self {
            ui,
            ctx,
            fake,
            sounds,
        }
    }

    /// Responde todas as chamadas pendentes (inclusive as que as respostas geram).
    pub fn settle(&self) {
        let mut guard = 0;
        while let Some(reply) = self.fake.next_reply() {
            self.ctx.handle(reply);
            guard += 1;
            assert!(guard < 500, "laço de chamadas sem fim");
        }
    }

    pub fn connect(&self) {
        self.ctx.handle(Inbound::Connected);
        self.settle();
    }

    pub fn event(&self, session: &str, kind: &str, payload: Value) {
        self.ctx
            .handle(Inbound::Event(kai_protocol::EventEnvelope::new(
                1,
                session,
                kind,
                payload,
                "2026-12-09T10:00:00Z",
            )));
    }

    pub fn played(&self) -> Vec<Sfx> {
        self.sounds.played.borrow().clone()
    }
}

/// Respostas plausíveis do daemon para as chamadas de inicialização.
pub fn daemon_with_session() -> impl Fn(&kai_gui::backend::Call) -> Result<Value, String> {
    |c| {
        Ok(match c.method.as_str() {
            "session.list" => json!([{
                "id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
                "created_at": "2026-12-09T09:00:00Z", "updated_at": "2026-12-09T09:30:00Z"
            }]),
            "session.get" => json!({
                "session": {"id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
                            "controller": "conn:9", "created_at": "", "updated_at": ""},
                "turns": [{"role": "user", "content": "oi", "created_at": "2026-12-09T09:00:00Z"},
                          {"role": "assistant", "content": "olá!", "created_at": "2026-12-09T09:00:01Z"}],
                "pending_approvals": [], "recent_actions": []
            }),
            "session.create" => {
                json!({"id": "s2", "title": "nova sessão", "cwd": "/w", "profile": "interactive",
                                         "created_at": "", "updated_at": ""})
            }
            "session.send" => json!({"run_id": "r1"}),
            "approval.list" => json!([]),
            "daemon.status" => json!({"version": "0.1.0", "providers": [{"name": "mock"}]}),
            _ => json!({"ok": true}),
        })
    }
}

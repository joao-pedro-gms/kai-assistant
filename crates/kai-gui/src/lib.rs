//! kAI GUI em Slint.
//!
//! Fluxo único: um controle chama um callback de um global Slint → a tela
//! correspondente em [`screens`] produz uma [`backend::Call`] etiquetada → a
//! resposta (ou um evento do daemon) volta por [`Ctx::handle`] e atualiza os
//! globais. Tudo roda na thread da interface; os testes trocam o daemon por
//! [`backend::FakeBackend`] e acionam controles pelo rótulo acessível.

pub mod ui {
    slint::include_modules!();
}

pub mod audio;
pub mod backend;
pub mod fmt;
pub mod gallery;
pub mod local;
pub mod prefs;
pub mod screens;
pub mod sound;
pub mod tray;

use backend::{Backend, Call, Inbound};
use serde_json::{json, Value};
use slint::ComponentHandle;
use sound::{Sfx, Sound};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use ui::{AppState, AppWindow, Theme};

pub struct Ctx {
    ui: slint::Weak<AppWindow>,
    backend: Box<dyn Backend>,
    sound: Box<dyn Sound>,
    pub prefs: RefCell<prefs::Prefs>,
    pub connected: Cell<bool>,
    /// Workspace do daemon (anexos precisam estar dentro dele).
    pub workspace: RefCell<String>,
    pub chat: RefCell<screens::chat::Model>,
    me: RefCell<Weak<Ctx>>,
}

impl Ctx {
    pub fn new(
        ui: &AppWindow,
        backend: Box<dyn Backend>,
        sound: Box<dyn Sound>,
        prefs: prefs::Prefs,
    ) -> Rc<Self> {
        let ctx = Rc::new(Self {
            ui: ui.as_weak(),
            backend,
            sound,
            prefs: RefCell::new(prefs),
            connected: Cell::new(false),
            workspace: RefCell::new(String::new()),
            chat: RefCell::new(screens::chat::Model::default()),
            me: RefCell::new(Weak::new()),
        });
        *ctx.me.borrow_mut() = Rc::downgrade(&ctx);
        ctx
    }

    /// A janela. O controlador nunca sobrevive à janela.
    pub fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("janela já destruída")
    }

    pub fn weak(&self) -> Weak<Ctx> {
        self.me.borrow().clone()
    }

    /// Envia uma chamada; a resposta volta a `screens::on_reply` pela etiqueta.
    pub fn call(&self, tag: &str, method: &str, params: Value) {
        self.backend.submit(Call::new(tag, method, params));
    }

    pub fn play(&self, sfx: Sfx) {
        let p = self.prefs.borrow();
        if p.sounds {
            self.sound.play(sfx, p.volume);
        }
    }

    pub fn toast(&self, level: &str, msg: impl Into<String>) {
        let ui = self.ui();
        let st = ui.global::<AppState>();
        st.set_toast_level(level.into());
        st.set_toast(msg.into().into());
        let w = self.ui.clone();
        let shown = st.get_toast();
        slint::Timer::single_shot(std::time::Duration::from_secs(6), move || {
            if let Some(ui) = w.upgrade() {
                let st = ui.global::<AppState>();
                if st.get_toast() == shown {
                    st.set_toast("".into());
                }
            }
        });
    }

    pub fn navigate(&self, screen: &str) {
        self.ui().global::<AppState>().set_screen(screen.into());
        screens::on_enter(self, screen);
    }

    pub fn save_prefs(&self) {
        self.prefs.borrow().save();
    }

    /// Ações pedidas pela bandeja, já na thread da interface.
    pub fn tray_action(&self, action: tray::Action) {
        match action {
            tray::Action::ToggleWindow => {
                let ui = self.ui();
                let window = ui.window();
                let result = if window.is_visible() {
                    window.hide()
                } else {
                    window.show()
                };
                self.window_note(result, "alternar a janela");
            }
            tray::Action::OpenDaemon => {
                let ui = self.ui();
                let window = ui.window();
                let _ = window.set_minimized(false);
                if !window.is_visible() {
                    self.window_note(window.show(), "mostrar a janela");
                }
                self.navigate("daemon");
            }
            tray::Action::Quit => {
                let _ = slint::quit_event_loop();
            }
        }
    }

    /// O backend pode recusar ocultar/mostrar (ex.: plataforma sem suporte):
    /// avisamos uma vez e a GUI continua utilizável.
    fn window_note(&self, result: Result<(), slint::PlatformError>, what: &str) {
        if let Err(err) = result {
            eprintln!("kai-gui: backend não permite {what}: {err}");
        }
    }

    /// Aplica tema e movimento das preferências à interface (ao vivo).
    pub fn apply_prefs(&self) {
        let ui = self.ui();
        let p = self.prefs.borrow();
        ui.global::<Theme>().set_dark(p.dark());
        ui.global::<Theme>().set_reduce_motion(p.reduce_motion);
        ui.global::<AppState>()
            .set_sidebar_collapsed(p.sidebar_collapsed);
        ui.invoke_apply_scheme();
    }

    pub fn handle(&self, inbound: Inbound) {
        match inbound {
            Inbound::Connected => {
                self.connected.set(true);
                tray::set_daemon_connected(true);
                let ui = self.ui();
                let st = ui.global::<AppState>();
                st.set_connected(true);
                st.set_conn_note("".into());
                self.call("app:status", kai_protocol::methods::STATUS, json!({}));
                screens::on_connected(self);
            }
            Inbound::Disconnected(note) => {
                self.connected.set(false);
                tray::set_daemon_connected(false);
                let ui = self.ui();
                let st = ui.global::<AppState>();
                st.set_connected(false);
                st.set_conn_note(note.into());
            }
            Inbound::Reply { tag, result } => {
                if tag == "app:status" {
                    if let Ok(v) = &result {
                        self.apply_status(v);
                    }
                    return;
                }
                screens::on_reply(self, &tag, result);
            }
            Inbound::Event(ev) => screens::on_event(self, &ev),
        }
    }

    fn apply_status(&self, v: &Value) {
        let ui = self.ui();
        let st = ui.global::<AppState>();
        st.set_version(v["version"].as_str().unwrap_or("").into());
        if let Some(w) = v["workspace"].as_str() {
            *self.workspace.borrow_mut() = w.to_string();
        }
    }
}

/// Liga todos os callbacks da interface ao controlador.
pub fn wire(ctx: &Rc<Ctx>) {
    let ui = ctx.ui();
    ctx.apply_prefs();
    let st = ui.global::<AppState>();
    {
        let w = ctx.weak();
        st.on_navigate(move |id| {
            if let Some(c) = w.upgrade() {
                c.navigate(&id);
            }
        });
    }
    {
        let w = ctx.weak();
        st.on_nav_pref_changed(move |collapsed| {
            if let Some(c) = w.upgrade() {
                c.prefs.borrow_mut().sidebar_collapsed = collapsed;
                c.save_prefs();
            }
        });
    }
    {
        let w = ctx.weak();
        st.on_dismiss_toast(move || {
            if let Some(c) = w.upgrade() {
                c.ui().global::<AppState>().set_toast("".into());
            }
        });
    }
    {
        let w = ctx.weak();
        st.on_start_daemon(move || {
            if let Some(c) = w.upgrade() {
                c.ui()
                    .global::<AppState>()
                    .set_conn_note("Iniciando o daemon…".into());
                c.call("app:start_daemon", "local.start_daemon", json!({}));
            }
        });
    }
    screens::wire(ctx);
}

/// Executa a interface real: daemon pelo socket, sons reais, preferências em disco.
pub fn run_app(
    socket: std::path::PathBuf,
    gallery: Option<gallery::Gallery>,
) -> anyhow::Result<()> {
    let ui = AppWindow::new()?;
    let weak = ui.as_weak();
    let backend = backend::ThreadBackend::start(socket, move |inbound| {
        let weak = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if weak.upgrade().is_some() {
                CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        ctx.handle(inbound);
                    }
                });
            }
        });
    });
    let prefs = prefs::Prefs::load(prefs::Prefs::default_path());
    let ctx = Ctx::new(&ui, Box::new(backend), audio::player(), prefs);
    wire(&ctx);
    CTX.with(|c| *c.borrow_mut() = Some(ctx.clone()));
    tray::start(|action| {
        let _ = slint::invoke_from_event_loop(move || {
            CTX.with(|c| {
                if let Some(ctx) = c.borrow().as_ref() {
                    ctx.tray_action(action);
                }
            });
        });
    });
    if let Some(g) = gallery {
        gallery::run(ctx.clone(), g);
    }
    ui.run()?;
    tray::shutdown();
    CTX.with(|c| *c.borrow_mut() = None);
    Ok(())
}

thread_local! {
    static CTX: RefCell<Option<Rc<Ctx>>> = const { RefCell::new(None) };
}

/// Atalho para callbacks: executa `f` se o controlador ainda existir.
pub(crate) fn with(w: &Weak<Ctx>, f: impl FnOnce(&Ctx)) {
    if let Some(c) = w.upgrade() {
        f(&c);
    }
}

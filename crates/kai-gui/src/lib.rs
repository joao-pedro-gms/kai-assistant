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

use backend::{Backend, Call, Inbound};
use serde_json::{json, Value};
use slint::ComponentHandle;
use sound::{Sfx, Sound};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;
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
    toast_timer: slint::Timer,
    startup_timer: slint::Timer,
    socket_override: RefCell<Option<PathBuf>>,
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
            toast_timer: slint::Timer::default(),
            startup_timer: slint::Timer::default(),
            socket_override: RefCell::new(None),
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
        let msg = msg.into();
        st.set_toast_level(level.into());
        st.set_toast(msg.clone().into());
        self.toast_timer.stop();
        if level == "error" || level == "warning" {
            st.set_persistent_notice(msg.into());
            return;
        }
        let w = self.ui.clone();
        self.toast_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(6),
            move || {
                if let Some(ui) = w.upgrade() {
                    ui.global::<AppState>().set_toast("".into());
                }
            },
        );
    }

    pub fn navigate(&self, screen: &str) {
        self.ui().global::<AppState>().set_screen(screen.into());
        screens::on_enter(self, screen);
    }

    pub fn save_prefs(&self) {
        let message = match self.prefs.borrow().save() {
            Ok(()) => String::new(),
            Err(error) => format!(
                "Preferências válidas nesta sessão; não foi possível salvá-las. Verifique o caminho e as permissões e tente novamente: {error}"
            ),
        };
        self.ui()
            .global::<AppState>()
            .set_prefs_error(message.into());
    }

    pub(crate) fn start_daemon(&self) {
        let ui = self.ui();
        let st = ui.global::<AppState>();
        if self.connected.get() || st.get_daemon_starting() {
            return;
        }
        st.set_daemon_starting(true);
        st.set_conn_status("Iniciando o daemon…".into());
        self.call(
            "app:start_daemon",
            "local.start_daemon",
            json!({
                "socket": self.socket_override.borrow().as_deref().map(|p| p.to_string_lossy())
            }),
        );
    }

    fn startup_failed(&self, note: String) {
        let ui = self.ui();
        let st = ui.global::<AppState>();
        st.set_daemon_starting(false);
        st.set_conn_status("Daemon indisponível".into());
        st.set_conn_note(note.into());
    }

    fn startup_reply(&self, result: screens::Reply) {
        let ui = self.ui();
        let st = ui.global::<AppState>();
        if self.connected.get() || !st.get_daemon_starting() {
            return;
        }
        match result {
            Err(e) => self.startup_failed(format!("Não foi possível iniciar o daemon. {e}")),
            Ok(_) => {
                st.set_conn_status("Aguardando o socket do daemon…".into());
                self.startup_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(12), {
                    let w = self.weak();
                    move || with(&w, |c| c.startup_failed(
                        "O processo recebeu o pedido de partida, mas o socket ainda não respondeu. Verifique o daemon neste caminho e tente novamente.".into()
                    ))
                });
            }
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
                self.startup_timer.stop();
                self.connected.set(true);
                let ui = self.ui();
                let st = ui.global::<AppState>();
                st.set_connected(true);
                st.set_daemon_starting(false);
                st.set_conn_status("Daemon pronto".into());
                st.set_conn_note("".into());
                self.call("app:status", kai_protocol::methods::STATUS, json!({}));
                screens::on_connected(self);
            }
            Inbound::Disconnected(note) => {
                self.connected.set(false);
                let ui = self.ui();
                let st = ui.global::<AppState>();
                st.set_connected(false);
                st.set_version("".into());
                if !st.get_daemon_starting() {
                    st.set_conn_status("Daemon desconectado".into());
                    st.set_conn_note(note.into());
                }
                screens::onboarding::on_disconnected(self);
                screens::chat::on_disconnected(self);
                screens::daemon::on_disconnected(self);
            }
            Inbound::Reply { tag, result } => {
                if tag == "app:start_daemon" {
                    self.startup_reply(result);
                    return;
                }
                if tag == "app:status" {
                    if let Ok(v) = &result {
                        if self.connected.get() {
                            self.apply_status(v);
                        }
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
    st.set_gui_version(env!("CARGO_PKG_VERSION").into());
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
                let ui = c.ui();
                let st = ui.global::<AppState>();
                c.toast_timer.stop();
                st.set_persistent_notice("".into());
                st.set_toast("".into());
            }
        });
    }
    {
        let w = ctx.weak();
        st.on_start_daemon(move || with(&w, Ctx::start_daemon));
        let w = ctx.weak();
        st.on_retry_prefs(move || with(&w, Ctx::save_prefs));
    }
    screens::wire(ctx);
    let w = ctx.weak();
    ui.global::<ui::OnboardingState>()
        .on_closed(move |_| with(&w, |c| c.ui().invoke_restore_after_onboarding()));
}

/// Executa a interface real: daemon pelo socket, sons reais, preferências em disco.
pub fn run_app(socket: PathBuf, gallery: Option<gallery::Gallery>) -> anyhow::Result<()> {
    let explicit = socket != kai_client::paths::socket_path();
    run_app_with_socket(socket, explicit, gallery)
}

pub fn run_app_with_socket(
    socket: PathBuf,
    explicit: bool,
    gallery: Option<gallery::Gallery>,
) -> anyhow::Result<()> {
    let ui = AppWindow::new()?;
    let weak = ui.as_weak();
    let backend = backend::ThreadBackend::start(socket.clone(), move |inbound| {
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
    ui.global::<AppState>()
        .set_socket_path(socket.to_string_lossy().as_ref().into());
    *ctx.socket_override.borrow_mut() = explicit.then_some(socket);
    wire(&ctx);
    CTX.with(|c| *c.borrow_mut() = Some(ctx.clone()));
    if let Some(g) = gallery {
        gallery::run(ctx.clone(), g);
    }
    ui.run()?;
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

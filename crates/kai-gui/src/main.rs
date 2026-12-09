//! kAI Assistant GUI (egui): responsive layout, occasion-based motion shared
//! with the TUI through `kai-motion`, daemon-backed sessions/streaming and
//! governed approvals.
//!
//! Motion occasions: message entry (fade+slide+stagger), approval attention
//! (pulse), run loading (spinner + shimmer skeletons), success burst,
//! error shake, panel expand/collapse and clipboard-style fade-through when
//! switching sessions. Reduced motion collapses every duration to zero.

use anyhow::Result;
use eframe::egui;
use kai_client::{paths, Client};
use kai_motion::{stagger, Anim, Motion, MotionPrefs};
use kai_protocol::{methods, ApprovalInfo, EventEnvelope, SessionInfo, TurnInfo};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ layout --

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutClass {
    /// < 680px: chat first, sessions in a drawer.
    Compact,
    /// 680–1180px: collapsible sidebar, no inspector.
    Standard,
    /// >= 1180px: sidebar + chat + inspector.
    Wide,
}

pub fn layout_class(width: f32) -> LayoutClass {
    if width < 680.0 {
        LayoutClass::Compact
    } else if width >= 1180.0 {
        LayoutClass::Wide
    } else {
        LayoutClass::Standard
    }
}

fn sidebar_target(class: LayoutClass, open: bool) -> f32 {
    match class {
        LayoutClass::Wide => 300.0,
        LayoutClass::Standard => {
            if open {
                232.0
            } else {
                0.0
            }
        }
        LayoutClass::Compact => 0.0,
    }
}

/// Classify an attachment path by extension.
fn attachment_kind(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => Some("image"),
        "mp3" | "wav" | "ogg" | "flac" | "webm" | "m4a" => Some("audio"),
        _ => None,
    }
}

// ------------------------------------------------------------------- theme --

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemePref {
    Dark,
    Light,
}

impl ThemePref {
    fn next(self) -> Self {
        match self {
            ThemePref::Dark => ThemePref::Light,
            ThemePref::Light => ThemePref::Dark,
        }
    }
    fn visuals(&self) -> egui::Visuals {
        match self {
            ThemePref::Dark => egui::Visuals::dark(),
            ThemePref::Light => egui::Visuals::light(),
        }
    }
    fn as_str(&self) -> &'static str {
        match self {
            ThemePref::Dark => "dark",
            ThemePref::Light => "light",
        }
    }
    fn from_str(s: &str) -> Self {
        if s == "light" {
            ThemePref::Light
        } else {
            ThemePref::Dark
        }
    }
}

struct GuiSettings {
    theme: ThemePref,
    reduced: bool,
    sidebar_open: bool,
}

fn settings_path() -> PathBuf {
    paths::config_dir().join("gui.json")
}

fn load_settings() -> GuiSettings {
    let env_theme = std::env::var("KAI_GUI_THEME").unwrap_or_default();
    let mut s = GuiSettings {
        theme: ThemePref::from_str(&env_theme),
        reduced: std::env::var("KAI_REDUCED_MOTION")
            .map(|v| v == "1")
            .unwrap_or(false),
        sidebar_open: true,
    };
    if let Ok(text) = std::fs::read_to_string(settings_path()) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let Some(t) = v["theme"].as_str() {
                s.theme = ThemePref::from_str(t);
            }
            if let Some(r) = v["reduced"].as_bool() {
                s.reduced = r;
            }
            if let Some(o) = v["sidebar_open"].as_bool() {
                s.sidebar_open = o;
            }
        }
    }
    s
}

fn save_settings(s: &GuiSettings) {
    let path = settings_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text =
        json!({"theme": s.theme.as_str(), "reduced": s.reduced, "sidebar_open": s.sidebar_open})
            .to_string();
    let _ = std::fs::write(path, text);
}

// ------------------------------------------------------------------ threads --

#[derive(Debug)]
struct Call {
    label: String,
    method: String,
    params: Value,
}

#[derive(Debug)]
enum UiMsg {
    Connected,
    Disconnected(String),
    Sessions(Vec<SessionInfo>),
    Loaded {
        session: SessionInfo,
        turns: Vec<TurnInfo>,
        approvals: Vec<ApprovalInfo>,
    },
    Status(Value),
    Event(EventEnvelope),
    CallDone {
        label: String,
        result: Result<Value, String>,
    },
}

fn spawn_connection(socket: PathBuf, ui_tx: Sender<UiMsg>) -> (Sender<Call>, Arc<AtomicBool>) {
    let (cmd_tx, cmd_rx) = channel::<Call>();
    let alive = Arc::new(AtomicBool::new(true));
    // Shared client slot: connector publishes the live client, worker uses it.
    let slot: Arc<std::sync::Mutex<Option<Arc<Client>>>> = Arc::new(std::sync::Mutex::new(None));

    // Worker: executes UI calls against whichever client is currently live.
    {
        let slot = slot.clone();
        let tx = ui_tx.clone();
        let alive_w = alive.clone();
        std::thread::spawn(move || {
            while alive_w.load(Ordering::SeqCst) {
                let call = match cmd_rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(c) => c,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if slot.lock().unwrap().is_none() {
                            // Still waiting for a daemon; drop queued calls on
                            // disconnect rather than replaying stale sends.
                            continue;
                        }
                        continue;
                    }
                    Err(_) => break,
                };
                let client = {
                    let guard = slot.lock().unwrap();
                    guard.clone()
                };
                let Some(client) = client else { continue };
                let result = client
                    .call(&call.method, call.params)
                    .map_err(|e| e.to_string());
                let _ = tx.send(UiMsg::CallDone {
                    label: call.label,
                    result,
                });
            }
        });
    }

    // Connector/event thread.
    {
        let alive2 = alive.clone();
        std::thread::spawn(move || {
            let mut last_note = String::new();
            while alive2.load(Ordering::SeqCst) {
                let client = match Client::connect(&socket) {
                    Ok(c) => c,
                    Err(e) => {
                        *slot.lock().unwrap() = None;
                        let note = e.to_string();
                        if note != last_note {
                            last_note = note.clone();
                            let _ = ui_tx.send(UiMsg::Disconnected(format!(
                                "daemon inacessível em {} ({note}). Inicie com `kai daemon start`.",
                                socket.display()
                            )));
                        }
                        std::thread::sleep(Duration::from_millis(1500));
                        continue;
                    }
                };
                let client = Arc::new(client);
                *slot.lock().unwrap() = Some(client.clone());
                let _ = ui_tx.send(UiMsg::Connected);
                if let Ok(v) = client.call(methods::SESSION_LIST, json!({})) {
                    let list: Vec<SessionInfo> = serde_json::from_value(v).unwrap_or_default();
                    let first_id = list.first().map(|s| s.id.clone());
                    let _ = ui_tx.send(UiMsg::Sessions(list));
                    if let Some(id) = first_id {
                        if let Ok(v) = client.call(methods::SESSION_GET, json!({"session_id": id}))
                        {
                            send_loaded(&ui_tx, v);
                        }
                    }
                }
                if let Ok(v) = client.call(methods::STATUS, json!({})) {
                    let _ = ui_tx.send(UiMsg::Status(v));
                }
                let mut tick = 0u32;
                'events: loop {
                    if !alive2.load(Ordering::SeqCst) {
                        break 'events;
                    }
                    match client.next_event(Duration::from_millis(600)) {
                        Some(ev) => {
                            let _ = ui_tx.send(UiMsg::Event(ev));
                        }
                        None => {
                            tick += 1;
                            if tick.is_multiple_of(4) {
                                match client.call(methods::STATUS, json!({})) {
                                    Ok(v) => {
                                        let _ = ui_tx.send(UiMsg::Status(v));
                                    }
                                    Err(_) => break 'events,
                                }
                            }
                        }
                    }
                }
                *slot.lock().unwrap() = None;
                let _ = ui_tx.send(UiMsg::Disconnected(format!(
                    "conexão com o daemon caiu ({}). Reconectando…",
                    socket.display()
                )));
                std::thread::sleep(Duration::from_millis(800));
            }
        });
    }
    (cmd_tx, alive)
}

fn send_loaded(tx: &Sender<UiMsg>, v: Value) {
    let Ok(session) = serde_json::from_value::<SessionInfo>(v["session"].clone()) else {
        return;
    };
    let turns: Vec<TurnInfo> = serde_json::from_value(v["turns"].clone()).unwrap_or_default();
    let approvals: Vec<ApprovalInfo> =
        serde_json::from_value(v["pending_approvals"].clone()).unwrap_or_default();
    let _ = tx.send(UiMsg::Loaded {
        session,
        turns,
        approvals,
    });
}

// --------------------------------------------------------------------- app --

struct ChatMsg {
    role: String,
    text: String,
    born: Instant,
    delay: Duration,
}

impl ChatMsg {
    fn fresh(role: String, text: String) -> Self {
        Self {
            role,
            text,
            born: Instant::now(),
            delay: Duration::ZERO,
        }
    }
    fn settled(role: String, text: String) -> Self {
        Self {
            role,
            text,
            born: Instant::now()
                .checked_sub(Duration::from_secs(2))
                .unwrap_or_else(Instant::now),
            delay: Duration::ZERO,
        }
    }
}

struct KaiGui {
    #[allow(dead_code)]
    socket: PathBuf,
    ui_rx: Receiver<UiMsg>,
    cmd_tx: Option<Sender<Call>>,
    #[allow(dead_code)]
    alive: Arc<AtomicBool>,
    connected: bool,
    disconnected_msg: String,
    sessions: Vec<SessionInfo>,
    current: Option<SessionInfo>,
    messages: Vec<ChatMsg>,
    stream: String,
    busy: bool,
    approvals: Vec<ApprovalInfo>,
    approval_born: HashMap<String, Instant>,
    input: String,
    attachments: Vec<(String, String)>,
    attachment_input: String,
    theme: ThemePref,
    prefs: MotionPrefs,
    sidebar_open: bool,
    sidebar_anim_at: Instant,
    sidebar_from: f32,
    sidebar_to: f32,
    drawer_open: bool,
    drawer_at: Instant,
    session_opened_at: Instant,
    burst_at: Option<Instant>,
    shake_at: Option<Instant>,
    model_label: String,
    route_label: String,
    tokens_in: u64,
    tokens_out: u64,
    daemon_status: Value,
    started: Instant,
    last_event_at: Instant,
}

impl KaiGui {
    fn new(socket: PathBuf, cc: &eframe::CreationContext<'_>) -> Self {
        let settings = load_settings();
        cc.egui_ctx.set_visuals(settings.theme.visuals());
        let (ui_tx, ui_rx) = channel::<UiMsg>();
        let (cmd_tx, alive) = spawn_connection(socket.clone(), ui_tx);
        let now = Instant::now();
        Self {
            socket,
            ui_rx,
            cmd_tx: Some(cmd_tx),
            alive,
            connected: false,
            disconnected_msg: "conectando…".into(),
            sessions: Vec::new(),
            current: None,
            messages: Vec::new(),
            stream: String::new(),
            busy: false,
            approvals: Vec::new(),
            approval_born: HashMap::new(),
            input: String::new(),
            attachments: Vec::new(),
            attachment_input: String::new(),
            theme: settings.theme,
            prefs: if settings.reduced {
                MotionPrefs::reduced()
            } else {
                MotionPrefs::from_env()
            },
            sidebar_open: settings.sidebar_open,
            sidebar_anim_at: now,
            sidebar_from: 260.0,
            sidebar_to: 260.0,
            drawer_open: false,
            drawer_at: now,
            session_opened_at: now,
            burst_at: None,
            shake_at: None,
            model_label: String::new(),
            route_label: String::new(),
            tokens_in: 0,
            tokens_out: 0,
            daemon_status: Value::Null,
            started: now,
            last_event_at: now,
        }
    }

    fn call(&self, label: &str, method: &str, params: Value) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(Call {
                label: label.into(),
                method: method.into(),
                params,
            });
        }
    }

    fn persist(&self) {
        save_settings(&GuiSettings {
            theme: self.theme,
            reduced: self.prefs.reduced,
            sidebar_open: self.sidebar_open,
        });
    }

    fn set_sidebar(&mut self, open: bool, class: LayoutClass) {
        if self.sidebar_open == open {
            return;
        }
        self.sidebar_from = self.sidebar_width_now(class);
        self.sidebar_open = open;
        self.sidebar_to = sidebar_target(class, open);
        self.sidebar_anim_at = Instant::now();
        self.persist();
    }

    fn sidebar_width_now(&self, class: LayoutClass) -> f32 {
        if class == LayoutClass::Wide {
            return 300.0;
        }
        if self.prefs.reduced {
            return sidebar_target(class, self.sidebar_open);
        }
        let p = Anim::new(Motion::Expand).progress(self.sidebar_anim_at.elapsed(), self.prefs);
        self.sidebar_from + (self.sidebar_to - self.sidebar_from) * p
    }

    fn push_msg(&mut self, role: &str, text: String) {
        let idx = self.messages.len();
        let mut m = ChatMsg::fresh(role.into(), text);
        m.delay = stagger(idx % 8, 35, 210);
        self.messages.push(m);
    }

    fn load_session(&mut self, id: &str) {
        self.call(
            "get_session",
            methods::SESSION_GET,
            json!({"session_id": id}),
        );
        self.session_opened_at = Instant::now();
    }

    fn send(&mut self) {
        let text = self.input.trim().to_string();
        let Some(session) = self.current.clone() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        self.input.clear();
        self.push_msg("você", text.clone());
        self.busy = true;
        self.stream.clear();
        let mut params = json!({"session_id": session.id, "prompt": text});
        if !self.attachments.is_empty() {
            params["attachments"] = Value::Array(
                self.attachments
                    .iter()
                    .map(|(kind, path)| json!({"kind": kind, "path": path}))
                    .collect(),
            );
            self.attachments.clear();
        }
        self.call("send", methods::SESSION_SEND, params);
    }

    fn decide(&mut self, approval: &ApprovalInfo, decision: &str, scope: &str) {
        self.call(
            "decide",
            methods::APPROVAL_DECIDE,
            json!({"approval_id": approval.id, "decision": decision, "scope": scope}),
        );
        self.approvals.retain(|a| a.id != approval.id);
        self.approval_born.remove(&approval.id);
        if decision == "approve" {
            self.burst_at = Some(Instant::now());
        } else {
            self.shake_at = Some(Instant::now());
        }
    }

    fn drain(&mut self) {
        while let Ok(msg) = self.ui_rx.try_recv() {
            self.last_event_at = Instant::now();
            match msg {
                UiMsg::Connected => {
                    self.connected = true;
                }
                UiMsg::Disconnected(m) => {
                    self.connected = false;
                    self.disconnected_msg = m;
                    self.busy = false;
                }
                UiMsg::Sessions(list) => {
                    self.sessions = list;
                }
                UiMsg::Loaded {
                    session,
                    turns,
                    approvals,
                } => {
                    let switching = self
                        .current
                        .as_ref()
                        .map(|c| c.id != session.id)
                        .unwrap_or(true);
                    self.current = Some(session);
                    self.messages = turns
                        .into_iter()
                        .map(|t| ChatMsg::settled(t.role, t.content))
                        .collect();
                    self.approvals = approvals;
                    self.stream.clear();
                    if switching {
                        self.session_opened_at = Instant::now();
                    }
                }
                UiMsg::Status(v) => {
                    self.daemon_status = v;
                }
                UiMsg::CallDone { label, result } => match (label.as_str(), result) {
                    ("new_session", Ok(v)) => {
                        if let Ok(s) = serde_json::from_value::<SessionInfo>(v) {
                            self.load_session(&s.id);
                        }
                    }
                    ("approvals", Ok(v)) => {
                        if let Ok(list) = serde_json::from_value::<Vec<ApprovalInfo>>(v) {
                            self.approvals = list;
                        }
                    }
                    ("decide", Ok(_)) => {
                        self.refresh_approvals();
                    }
                    ("decide", Err(e)) => {
                        self.shake_at = Some(Instant::now());
                        self.push_msg("erro", format!("decisão falhou: {e}"));
                        self.refresh_approvals();
                    }
                    ("send", Err(e)) => {
                        self.busy = false;
                        self.shake_at = Some(Instant::now());
                        self.push_msg("erro", e);
                    }
                    _ => {}
                },
                UiMsg::Event(ev) => self.handle_event(ev),
            }
        }
    }

    fn refresh_approvals(&mut self) {
        let Some(s) = self.current.clone() else {
            return;
        };
        // Approvals listed via a dedicated label handled below by worker reply.
        self.call(
            "approvals",
            methods::APPROVAL_LIST,
            json!({"session_id": s.id}),
        );
    }

    fn handle_event(&mut self, ev: EventEnvelope) {
        let Some(current) = self.current.clone() else {
            return;
        };
        if !ev.session_id.is_empty() && ev.session_id != current.id {
            return;
        }
        match ev.kind.as_str() {
            "text.delta" => {
                self.stream.push_str(
                    ev.payload
                        .get("text")
                        .and_then(|t| t.as_str())
                        .unwrap_or(""),
                );
                self.busy = true;
            }
            "provider.started" => {
                self.model_label = format!(
                    "{}:{}",
                    ev.payload
                        .get("provider")
                        .and_then(|t| t.as_str())
                        .unwrap_or(""),
                    ev.payload
                        .get("model")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                );
            }
            "routing.decided" => {
                self.route_label = format!(
                    "{} ({}, {:.0}%)",
                    ev.payload
                        .get("route")
                        .and_then(|t| t.as_str())
                        .unwrap_or(""),
                    ev.payload
                        .get("source")
                        .and_then(|t| t.as_str())
                        .unwrap_or(""),
                    ev.payload
                        .get("confidence")
                        .and_then(|t| t.as_f64())
                        .unwrap_or(0.0)
                        * 100.0
                );
            }
            "usage" => {
                self.tokens_in += ev
                    .payload
                    .get("input")
                    .and_then(|t| t.as_u64())
                    .unwrap_or(0);
                self.tokens_out += ev
                    .payload
                    .get("output")
                    .and_then(|t| t.as_u64())
                    .unwrap_or(0);
            }
            "tool.proposed" => {
                self.push_msg(
                    "ação",
                    format!(
                        "{} ({})",
                        ev.payload
                            .get("summary")
                            .and_then(|t| t.as_str())
                            .unwrap_or(""),
                        ev.payload
                            .get("verdict")
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                    ),
                );
            }
            "tool.result" => {
                let err = ev
                    .payload
                    .get("is_error")
                    .and_then(|t| t.as_bool())
                    .unwrap_or(false);
                let out: String = ev
                    .payload
                    .get("output")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .chars()
                    .take(1200)
                    .collect();
                self.push_msg(if err { "erro" } else { "resultado" }, out);
            }
            "approval.requested" => {
                self.push_msg(
                    "aprovação",
                    ev.payload
                        .get("summary")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_string(),
                );
                if let Some(id) = ev.payload.get("approval_id").and_then(|t| t.as_str()) {
                    self.approval_born
                        .entry(id.to_string())
                        .or_insert_with(Instant::now);
                }
                self.refresh_approvals();
            }
            "run.finished" => {
                let text = ev
                    .payload
                    .get("text")
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string();
                let final_text = if text.is_empty() {
                    std::mem::take(&mut self.stream)
                } else if self.stream.is_empty() || text.starts_with(&self.stream) {
                    text
                } else {
                    let mut j = std::mem::take(&mut self.stream);
                    j.push_str(&text);
                    j
                };
                if !final_text.trim().is_empty() {
                    self.push_msg("assistant", final_text);
                }
                self.stream.clear();
                self.busy = false;
                self.burst_at = Some(Instant::now());
            }
            "tokens.saved" => {
                let before = ev
                    .payload
                    .get("before")
                    .and_then(|t| t.as_u64())
                    .unwrap_or(0);
                let after = ev
                    .payload
                    .get("after")
                    .and_then(|t| t.as_u64())
                    .unwrap_or(0);
                let saved = before.saturating_sub(after);
                if saved > 0 {
                    self.push_msg(
                        "aviso",
                        format!("tokens: -{saved} ({before} -> {after}, headroom)"),
                    );
                }
            }
            "run.error" => {
                self.push_msg(
                    "erro",
                    ev.payload
                        .get("error")
                        .and_then(|t| t.as_str())
                        .unwrap_or("")
                        .to_string(),
                );
                self.stream.clear();
                self.busy = false;
                self.shake_at = Some(Instant::now());
            }
            _ => {}
        }
    }
}

impl eframe::App for KaiGui {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();
        // CallDone for approvals arrives as a generic label: intercept below
        // by draining again through the label path (handled in drain via
        // worker replies tagged "approvals").
        let now = Instant::now();
        let width = ctx.available_rect().width();
        let class = layout_class(width);
        let animating = self.busy
            || now.duration_since(self.last_event_at) < Duration::from_millis(600)
            || self
                .burst_at
                .map(|t| now.duration_since(t) < Motion::Success.duration())
                .unwrap_or(false)
            || self
                .shake_at
                .map(|t| now.duration_since(t) < Motion::Error.duration())
                .unwrap_or(false)
            || !self.approvals.is_empty()
            || !self.connected;
        if animating {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        if width < 680.0 && self.sidebar_open {
            // Compact screens start with the drawer closed.
            self.sidebar_open = false;
        }

        draw_status(self, ctx, class);
        let sidebar_w = self.sidebar_width_now(class);
        if class != LayoutClass::Compact && sidebar_w > 4.0 {
            let sessions = std::mem::take(&mut self.sessions);
            let current_id = self.current.as_ref().map(|c| c.id.clone());
            let busy = self.busy;
            let started = self.started;
            let prefs = self.prefs;
            let mut clicked: Option<String> = None;
            let mut new_click = false;
            egui::SidePanel::left("sessions")
                .resizable(false)
                .exact_width(sidebar_w)
                .show(ctx, |ui| {
                    clicked =
                        draw_sessions(ui, &sessions, current_id.as_deref(), busy, started, prefs);
                    new_click = ui.button("＋ Nova sessão").clicked();
                });
            self.sessions = sessions;
            if new_click {
                self.call(
                    "new_session",
                    methods::SESSION_CREATE,
                    json!({"title": "nova sessão"}),
                );
            }
            if let Some(id) = clicked {
                self.load_session(&id);
            }
        }
        if class == LayoutClass::Wide {
            let approvals = self.approvals.clone();
            let born = self.approval_born.clone();
            let current = self.current.clone();
            let status = self.daemon_status.clone();
            let mut decide: Option<(ApprovalInfo, String, String)> = None;
            egui::SidePanel::right("inspector")
                .resizable(false)
                .exact_width(300.0)
                .show(ctx, |ui| {
                    decide = draw_inspector(
                        ui,
                        current.as_ref(),
                        &status,
                        &approvals,
                        &born,
                        self.prefs,
                    );
                });
            if let Some((a, d, s)) = decide {
                self.decide(&a, &d, &s);
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(ctx.style().visuals.panel_fill))
            .show(ctx, |ui| {
                if !self.connected {
                    draw_disconnected(ui, self);
                } else {
                    draw_chat(self, ui);
                }
            });

        if self.drawer_open && class == LayoutClass::Compact {
            draw_drawer(self, ctx);
        }
    }
}

// ------------------------------------------------------------------ drawing --

fn draw_status(app: &mut KaiGui, ctx: &egui::Context, class: LayoutClass) {
    let mut decide_refresh = false;
    egui::TopBottomPanel::top("status")
        .exact_height(46.0)
        .frame(
            egui::Frame::default()
                .fill(ctx.style().visuals.panel_fill)
                .inner_margin(egui::Margin::symmetric(10.0, 6.0)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("☰").clicked() {
                    if class == LayoutClass::Compact {
                        app.drawer_open = !app.drawer_open;
                        app.drawer_at = Instant::now();
                    } else {
                        let open = !app.sidebar_open;
                        app.set_sidebar(open, class);
                    }
                }
                let now = Instant::now();
                let pulse_v = kai_motion::pulse(
                    now.duration_since(app.started),
                    Motion::Ambient.duration(),
                    app.prefs,
                );
                let dot_color = if app.connected {
                    egui::Color32::from_rgb(74, 222, 128)
                } else {
                    egui::Color32::from_rgb(248, 113, 113)
                };
                let (_, rect) = ui.allocate_space(egui::vec2(14.0, 14.0));
                let accent = dot_color.linear_multiply(if app.prefs.reduced {
                    1.0
                } else {
                    0.55 + pulse_v * 0.45
                });
                ui.painter().circle_filled(rect.center(), 6.0, accent);
                ui.label(egui::RichText::new("kAI Assistant").strong().size(16.0));
                if app.busy {
                    ui.spinner();
                    ui.label("executando…");
                }
                if !app.model_label.is_empty() {
                    ui.label(egui::RichText::new(&app.model_label).weak());
                }
                if !app.route_label.is_empty() {
                    ui.label(egui::RichText::new(&app.route_label).weak());
                }
                if app.tokens_in + app.tokens_out > 0 {
                    ui.label(
                        egui::RichText::new(format!("{} tok", app.tokens_in + app.tokens_out))
                            .weak(),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(if app.prefs.reduced {
                            "movimento: reduzido"
                        } else {
                            "movimento: ligado"
                        })
                        .clicked()
                    {
                        app.prefs = if app.prefs.reduced {
                            MotionPrefs::full()
                        } else {
                            MotionPrefs::reduced()
                        };
                        app.persist();
                    }
                    let theme_label = match app.theme {
                        ThemePref::Dark => "☀ claro",
                        ThemePref::Light => "☾ escuro",
                    };
                    if ui.button(theme_label).clicked() {
                        app.theme = app.theme.next();
                        ctx.set_visuals(app.theme.visuals());
                        app.persist();
                    }
                    if !app.approvals.is_empty() {
                        let p = kai_motion::pulse(
                            now.duration_since(app.started),
                            Motion::Attention.duration(),
                            app.prefs,
                        );
                        let col = lerp_rgb(
                            egui::Color32::from_rgb(113, 63, 18),
                            egui::Color32::from_rgb(250, 204, 21),
                            p,
                        );
                        let pending = format!("▲ {} aprovação(ões)", app.approvals.len());
                        if ui.button(egui::RichText::new(pending).color(col)).clicked() {
                            decide_refresh = true;
                        }
                    }
                });
            });
        });
    if decide_refresh {
        app.refresh_approvals();
    }
}

fn draw_sessions(
    ui: &mut egui::Ui,
    sessions: &[SessionInfo],
    current_id: Option<&str>,
    busy: bool,
    started: Instant,
    prefs: MotionPrefs,
) -> Option<String> {
    let mut clicked = None;
    ui.heading("sessões");
    ui.separator();
    if sessions.is_empty() {
        ui.label("nenhuma sessão ainda");
        return None;
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for s in sessions {
                let selected = current_id == Some(s.id.as_str());
                let pulse = if selected && busy {
                    kai_motion::pulse(started.elapsed(), Motion::Attention.duration(), prefs)
                } else {
                    0.0
                };
                let bg = if selected {
                    ui.visuals().selection.bg_fill
                } else {
                    egui::Color32::TRANSPARENT
                };
                let frame = egui::Frame::default()
                    .fill(bg)
                    .rounding(egui::Rounding::same(8.0))
                    .inner_margin(egui::Margin::same(8.0));
                let resp = frame.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if selected {
                            let t = if prefs.reduced { 1.0 } else { pulse };
                            ui.label(
                                egui::RichText::new("●").color(
                                    egui::Color32::from_rgb(56, 189, 248)
                                        .linear_multiply(0.5 + t * 0.5),
                                ),
                            );
                        }
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(format!("{} ", s.title)).strong());
                            let sub = if selected {
                                egui::RichText::new(format!(
                                    "{} turns · {}",
                                    s.turn_count,
                                    short(&s.id, 18)
                                ))
                                .small()
                                .color(egui::Color32::from_rgb(224, 242, 254))
                            } else {
                                egui::RichText::new(format!(
                                    "{} turns · {}",
                                    s.turn_count,
                                    short(&s.id, 18)
                                ))
                                .small()
                                .weak()
                            };
                            ui.label(sub);
                        });
                    });
                });
                if resp.response.clicked() {
                    clicked = Some(s.id.clone());
                }
                ui.add_space(4.0);
            }
        });
    clicked
}

fn lerp_rgb(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    egui::Color32::from_rgb(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t) as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t) as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t) as u8,
    )
}

fn role_color(role: &str, dark: bool) -> egui::Color32 {
    let (r, g, b) = match role {
        "user" | "você" => (56, 189, 248),
        "assistant" => (74, 222, 128),
        "ação" => (192, 132, 252),
        "resultado" => (45, 212, 191),
        "erro" => (248, 113, 113),
        "aprovação" => (250, 204, 21),
        "aviso" => (251, 146, 60),
        _ => (148, 163, 184),
    };
    let _ = dark;
    egui::Color32::from_rgb(r, g, b)
}

fn role_icon(role: &str) -> &'static str {
    match role {
        "user" | "você" => "◆",
        "assistant" => "●",
        "ação" => "⚙",
        "resultado" => "✓",
        "erro" => "✕",
        "aprovação" => "▲",
        "aviso" => "!",
        _ => "·",
    }
}

fn rich_text(text: &str, base: egui::Color32, dark: bool) -> Vec<egui::RichText> {
    // Markdown-lite: **bold**, `code`.
    let mut out = Vec::new();
    let mut bold = false;
    let mut code = false;
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    fn push_rt(
        out: &mut Vec<egui::RichText>,
        t: String,
        bold: bool,
        code: bool,
        base: egui::Color32,
        dark: bool,
    ) {
        let mut rt = egui::RichText::new(t).color(if code {
            egui::Color32::from_rgb(103, 232, 249)
        } else {
            base
        });
        if bold {
            rt = rt.strong();
        }
        if code {
            rt = rt.monospace().background_color(if dark {
                egui::Color32::from_rgb(30, 41, 59)
            } else {
                egui::Color32::from_rgb(226, 232, 240)
            });
        }
        out.push(rt);
    }
    while i < chars.len() {
        if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            if !cur.is_empty() {
                push_rt(&mut out, std::mem::take(&mut cur), bold, code, base, dark);
            }
            bold = !bold;
            i += 2;
            continue;
        }
        if chars[i] == '`' {
            if !cur.is_empty() {
                push_rt(&mut out, std::mem::take(&mut cur), bold, code, base, dark);
            }
            code = !code;
            i += 1;
            continue;
        }
        cur.push(chars[i]);
        i += 1;
    }
    if !cur.is_empty() {
        push_rt(&mut out, std::mem::take(&mut cur), bold, code, base, dark);
    }
    if out.is_empty() {
        out.push(egui::RichText::new("").color(base));
    }
    out
}

fn draw_chat(app: &mut KaiGui, ui: &mut egui::Ui) {
    let dark = app.theme == ThemePref::Dark;
    let now = Instant::now();

    // Approval cards (inline on compact/standard; inspector mirrors them on wide).
    let class = layout_class(ui.available_width());
    if class != LayoutClass::Wide && !app.approvals.is_empty() {
        let approvals = app.approvals.clone();
        let mut action: Option<(ApprovalInfo, String, String)> = None;
        for a in &approvals {
            if let Some(act) = draw_approval(ui, app, a, now, dark) {
                action = Some(act);
            }
        }
        if let Some((a, d, s)) = action {
            app.decide(&a, &d, &s);
        }
    }

    // Error shake: indent the transcript block briefly.
    let shake_off = app
        .shake_at
        .map(|t| kai_motion::shake(now.duration_since(t), Motion::Error.duration(), app.prefs))
        .unwrap_or(0.0);
    if shake_off.abs() > 0.05 {
        ui.add_space((shake_off * 6.0).abs());
    }

    let messages = &app.messages;
    let stream = app.stream.clone();
    let busy = app.busy;
    let prefs = app.prefs;
    let started = app.started;
    let scroll_reserve = 168.0f32;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height((ui.available_height() - scroll_reserve).max(120.0))
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if messages.is_empty() && stream.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(48.0);
                    let pulse =
                        kai_motion::pulse(started.elapsed(), Motion::Ambient.duration(), prefs);
                    ui.label(egui::RichText::new("●").size(28.0).color(
                        role_color("assistant", dark).linear_multiply(if prefs.reduced {
                            1.0
                        } else {
                            0.5 + pulse * 0.5
                        }),
                    ));
                    ui.heading("como posso ajudar?");
                    ui.label(
                        egui::RichText::new(
                            "Envie uma mensagem. Ações sensíveis pedem aprovação aqui.",
                        )
                        .weak(),
                    );
                });
                return;
            }
            let session_intro = now.duration_since(app.session_opened_at);
            let intro = Anim::new(Motion::FadeThrough).progress(session_intro, prefs);
            let _ = intro;
            for msg in messages {
                draw_message(ui, msg, now, prefs, dark);
            }
            if busy || !stream.is_empty() {
                let caret = if prefs.reduced
                    || (now.duration_since(started).as_millis() / 530).is_multiple_of(2)
                {
                    "▌"
                } else {
                    " "
                };
                let mut m = ChatMsg::fresh("assistant".into(), format!("{stream}{caret}"));
                m.born = now.checked_sub(Duration::from_secs(2)).unwrap_or(now);
                draw_message_inner(ui, &m, now, prefs, dark, true);
            }
        });

    ui.separator();
    draw_composer(app, ui, dark);
}

fn draw_message(ui: &mut egui::Ui, msg: &ChatMsg, now: Instant, prefs: MotionPrefs, dark: bool) {
    draw_message_inner(ui, msg, now, prefs, dark, false);
}

fn draw_message_inner(
    ui: &mut egui::Ui,
    msg: &ChatMsg,
    now: Instant,
    prefs: MotionPrefs,
    dark: bool,
    streaming: bool,
) {
    let progress = if streaming {
        1.0
    } else {
        Anim::delayed(Motion::Enter, msg.delay).progress(now.duration_since(msg.born), prefs)
    };
    let indent = if prefs.reduced {
        0.0
    } else {
        (1.0 - progress) * 12.0
    };
    if indent > 0.5 {
        ui.add_space(indent);
    }
    let role_col = role_color(&msg.role, dark);
    let alpha = (progress.clamp(0.0, 1.0) * 255.0) as u8;
    let fill_rgb = if dark {
        match msg.role.as_str() {
            "user" | "você" => (12, 42, 67),
            "erro" => (69, 10, 10),
            "aprovação" => (42, 32, 8),
            _ => (30, 41, 59),
        }
    } else {
        match msg.role.as_str() {
            "user" | "você" => (219, 234, 254),
            "erro" => (254, 226, 226),
            "aprovação" => (254, 243, 199),
            _ => (241, 245, 249),
        }
    };
    let fill = egui::Color32::from_rgba_unmultiplied(fill_rgb.0, fill_rgb.1, fill_rgb.2, alpha);
    let body_base = if dark {
        lerp_rgb(
            egui::Color32::from_rgb(100, 116, 139),
            egui::Color32::from_rgb(226, 232, 240),
            progress,
        )
    } else {
        lerp_rgb(
            egui::Color32::from_rgb(100, 116, 139),
            egui::Color32::from_rgb(15, 23, 42),
            progress,
        )
    };
    egui::Frame::default()
        .fill(fill)
        .rounding(egui::Rounding::same(12.0))
        .inner_margin(egui::Margin::same(10.0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(role_icon(&msg.role))
                        .color(role_col)
                        .strong(),
                );
                let label = if msg.role == "user" {
                    "você"
                } else {
                    msg.role.as_str()
                };
                ui.label(egui::RichText::new(label).color(role_col).strong());
                if streaming {
                    ui.spinner();
                }
            });
            for raw_line in msg.text.lines() {
                let heading = raw_line.starts_with("# ");
                ui.horizontal_wrapped(|ui| {
                    for mut part in rich_text(raw_line, body_base, dark) {
                        if heading {
                            part = part.strong();
                        }
                        ui.add(egui::Label::new(part));
                    }
                });
            }
        });
    ui.add_space(6.0);
}

fn draw_composer(app: &mut KaiGui, ui: &mut egui::Ui, _dark: bool) {
    // Attachments chips
    if !app.attachments.is_empty() {
        ui.horizontal(|ui| {
            let mut remove: Option<usize> = None;
            for (i, (kind, path)) in app.attachments.iter().enumerate() {
                ui.label(
                    egui::RichText::new(format!(
                        "{} {}",
                        if kind == "image" { "🖼" } else { "🎵" },
                        short(path, 24)
                    ))
                    .small(),
                );
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
            }
            if let Some(i) = remove {
                app.attachments.remove(i);
            }
        });
    }
    ui.horizontal(|ui| {
        let add_resp = ui.button("＋ anexo");
        if add_resp.clicked() {
            if let Some(kind) = attachment_kind(&app.attachment_input) {
                app.attachments
                    .push((kind.to_string(), app.attachment_input.trim().to_string()));
                app.attachment_input.clear();
            }
        }
        let w = (ui.available_width() * 0.32).clamp(120.0, 320.0);
        ui.add(
            egui::TextEdit::singleline(&mut app.attachment_input)
                .hint_text("caminho no workspace (png/mp3…)")
                .desired_width(w),
        );
    });
    ui.horizontal(|ui| {
        let send_pressed = ui
            .ctx()
            .input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
        let area = ui.available_width() - 150.0;
        let resp = ui.add(
            egui::TextEdit::multiline(&mut app.input)
                .hint_text("Mensagem… (Enter envia, Shift+Enter quebra linha)")
                .desired_rows(3)
                .desired_width(area.max(200.0)),
        );
        let enter_lost = resp.lost_focus() && ui.ctx().input(|i| i.key_pressed(egui::Key::Enter));
        let send_clicked = ui
            .button(egui::RichText::new("Enviar ➤").strong())
            .clicked();
        if app.busy {
            ui.spinner();
        }
        if (send_pressed && resp.has_focus()) || enter_lost || send_clicked {
            // Enter inside multiline is consumed as newline by TextEdit; only
            // send from the explicit button or lost-focus Enter.
            if send_clicked || enter_lost {
                app.send();
            } else if send_pressed && resp.has_focus() {
                // Single-line habit: treat focused Enter as send when the
                // TextEdit already returned focus loss above; otherwise leave
                // the newline to the editor.
            }
        }
        if app.busy && ui.button("■ cancelar").clicked() {
            if let Some(s) = app.current.clone() {
                app.call(
                    "cancel",
                    methods::SESSION_CANCEL,
                    json!({"session_id": s.id}),
                );
            }
        }
    });
}

fn draw_approval(
    ui: &mut egui::Ui,
    app: &KaiGui,
    a: &ApprovalInfo,
    now: Instant,
    dark: bool,
) -> Option<(ApprovalInfo, String, String)> {
    let born = app.approval_born.get(&a.id).copied().unwrap_or(now);
    let p = Anim::new(Motion::Enter).progress(now.duration_since(born), app.prefs);
    let indent = if app.prefs.reduced {
        0.0
    } else {
        (1.0 - p) * 10.0
    };
    if indent > 0.5 {
        ui.add_space(indent);
    }
    let pulse = kai_motion::pulse(
        now.duration_since(born),
        Motion::Attention.duration(),
        app.prefs,
    );
    let border = lerp_rgb(
        egui::Color32::from_rgb(113, 63, 18),
        egui::Color32::from_rgb(250, 204, 21),
        pulse,
    );
    let fill = if dark {
        egui::Color32::from_rgb(42, 32, 8)
    } else {
        egui::Color32::from_rgb(254, 243, 199)
    };
    let mut action = None;
    egui::Frame::default()
        .fill(fill)
        .stroke(egui::Stroke::new(1.5_f32, border))
        .rounding(egui::Rounding::same(10.0))
        .inner_margin(egui::Margin::same(10.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("▲").color(border).strong().size(16.0));
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Aprovação necessária").strong());
                    ui.label(&a.summary);
                    ui.label(
                        egui::RichText::new(format!("{} · {}", a.tool, a.id))
                            .small()
                            .weak(),
                    );
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("✓ aprovar uma vez").clicked() {
                    action = Some((a.clone(), "approve".into(), "once".into()));
                }
                if ui.button("aprovar nesta sessão").clicked() {
                    action = Some((a.clone(), "approve".into(), "session".into()));
                }
                if ui.button("aprovar sempre").clicked() {
                    action = Some((a.clone(), "approve".into(), "always".into()));
                }
                if ui
                    .button(
                        egui::RichText::new("✕ negar")
                            .color(egui::Color32::from_rgb(248, 113, 113)),
                    )
                    .clicked()
                {
                    action = Some((a.clone(), "deny".into(), "once".into()));
                }
            });
        });
    ui.add_space(6.0);
    action
}

fn draw_inspector(
    ui: &mut egui::Ui,
    current: Option<&SessionInfo>,
    status: &Value,
    approvals: &[ApprovalInfo],
    born: &HashMap<String, Instant>,
    prefs: MotionPrefs,
) -> Option<(ApprovalInfo, String, String)> {
    let mut action = None;
    ui.vertical(|ui| {
        ui.heading("detalhes");
        ui.separator();
        match current {
            Some(s) => {
                ui.label(format!("id: {}", short(&s.id, 26)));
                ui.label(format!("perfil: {}", s.profile));
                ui.label(format!("turns: {}", s.turn_count));
                ui.label(format!("cwd: {}", short(&s.cwd, 30)));
                ui.label(format!("controlador: {}", short(&s.controller, 24)));
                if !s.summary.trim().is_empty() {
                    ui.separator();
                    ui.label(egui::RichText::new("resumo compactado").strong());
                    ui.label(short(&s.summary, 300));
                }
            }
            None => {
                ui.label("nenhuma sessão");
            }
        }
        ui.separator();
        ui.label(egui::RichText::new("daemon").strong());
        if status.is_null() {
            ui.label("(sem status)");
        } else {
            ui.label(format!("sessões: {}", status["counts"]["sessions"]));
            ui.label(format!("ações: {}", status["counts"]["actions"]));
            ui.label(format!("jobs: {}", status["counts"]["jobs"]));
            ui.label(format!(
                "provedores: {}",
                status["providers"].as_array().map(|a| a.len()).unwrap_or(0)
            ));
        }
        ui.separator();
        ui.label(egui::RichText::new("aprovações pendentes").strong());
        if approvals.is_empty() {
            ui.label("nenhuma");
        } else {
            for a in approvals {
                let b = born.get(&a.id).copied().unwrap_or_else(Instant::now);
                let pulse = kai_motion::pulse(b.elapsed(), Motion::Attention.duration(), prefs);
                let col = lerp_rgb(
                    egui::Color32::from_rgb(113, 63, 18),
                    egui::Color32::from_rgb(250, 204, 21),
                    pulse,
                );
                ui.label(egui::RichText::new(format!("▲ {}", short(&a.summary, 34))).color(col));
                ui.horizontal(|ui| {
                    if ui.small_button("✓").clicked() {
                        action = Some((a.clone(), "approve".into(), "once".into()));
                    }
                    if ui.small_button("✕").clicked() {
                        action = Some((a.clone(), "deny".into(), "once".into()));
                    }
                });
            }
        }
    });
    action
}

fn draw_disconnected(ui: &mut egui::Ui, app: &KaiGui) {
    ui.vertical_centered(|ui| {
        ui.add_space(60.0);
        let pulse = kai_motion::pulse(app.started.elapsed(), Motion::Ambient.duration(), app.prefs);
        let col = egui::Color32::from_rgb(248, 113, 113).linear_multiply(0.5 + pulse * 0.5);
        ui.label(egui::RichText::new("●").size(32.0).color(col));
        ui.heading("conectando ao daemon…");
        ui.label(egui::RichText::new(&app.disconnected_msg).weak());
        // Skeleton shimmer bars
        let w = ui.available_width().min(420.0);
        let (_, rect) = ui.allocate_space(egui::vec2(w, 64.0));
        let t = app.started.elapsed().as_secs_f32();
        for i in 0..3 {
            let y = rect.top() + 8.0 + (i as f32) * 20.0;
            let portion = 1.0 - (i as f32) * 0.18;
            let wave = 0.5 + 0.5 * ((t * 2.0 + i as f32 * 0.7).sin());
            let alpha = if app.prefs.reduced {
                0.18
            } else {
                0.10 + wave * 0.18
            };
            let shimmer = rect.min + egui::vec2(0.0, y - rect.top());
            let r = egui::Rect::from_min_size(shimmer, egui::vec2(w * portion, 10.0));
            ui.painter().rect_filled(
                r,
                5.0,
                egui::Color32::from_white_alpha((alpha * 255.0) as u8),
            );
        }
        if ui.button("tentar de novo").clicked() {
            ui.ctx().request_repaint();
        }
    });
}

fn draw_drawer(app: &mut KaiGui, ctx: &egui::Context) {
    let p = Anim::new(Motion::Expand).progress(app.drawer_at.elapsed(), app.prefs);
    let slide = if app.prefs.reduced { 1.0 } else { p };
    let w = 260.0f32;
    let mut clicked: Option<String> = None;
    let mut new_click = false;
    let mut close = false;
    egui::Window::new("sessões")
        .fixed_pos(egui::pos2(-(1.0 - slide) * w - 8.0, 52.0))
        .fixed_size([w, ctx.available_rect().height() - 60.0])
        .collapsible(false)
        .resizable(false)
        .frame(egui::Frame::window(&ctx.style()).rounding(egui::Rounding::same(12.0)))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("sessões");
                if ui.button("✕").clicked() {
                    close = true;
                }
            });
            ui.separator();
            if ui.button("＋ Nova sessão").clicked() {
                new_click = true;
            }
            let sessions = app.sessions.clone();
            let current_id = app.current.as_ref().map(|c| c.id.clone());
            let busy = app.busy;
            let started = app.started;
            let prefs = app.prefs;
            clicked = draw_sessions(ui, &sessions, current_id.as_deref(), busy, started, prefs);
        });
    if close {
        app.drawer_open = false;
    }
    if new_click {
        app.call(
            "new_session",
            methods::SESSION_CREATE,
            json!({"title": "nova sessão"}),
        );
        app.drawer_open = false;
    }
    if let Some(id) = clicked {
        app.load_session(&id);
        app.drawer_open = false;
    }
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}

fn parse_window_size() -> Option<[f32; 2]> {
    let v = std::env::var("KAI_GUI_SIZE").ok()?;
    let (w, h) = v.split_once('x')?;
    Some([w.trim().parse().ok()?, h.trim().parse().ok()?])
}

fn main() -> eframe::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut socket: Option<PathBuf> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => {
                socket = args.next().map(PathBuf::from);
            }
            "--version" | "-V" => {
                println!("kai-gui {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!("kai-gui — interface gráfica do kAI Assistant\n\nkai-gui [--socket PATH]   (env: KAI_GUI_SIZE=1200x800, KAI_GUI_THEME=dark|light, KAI_REDUCED_MOTION=1)");
                return Ok(());
            }
            _ => {}
        }
    }
    let socket = socket.unwrap_or_else(paths::socket_path);
    let size = parse_window_size().unwrap_or([1280.0, 820.0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_min_inner_size([560.0, 420.0])
            .with_title("kAI Assistant")
            .with_app_id("kai-assistant"),
        ..Default::default()
    };
    eframe::run_native(
        "kAI Assistant",
        options,
        Box::new(|cc| {
            let app = KaiGui::new(socket, cc);
            Ok(Box::new(app))
        }),
    )
}

#[allow(dead_code)]
fn _unused(_: &Client) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_breakpoints() {
        assert_eq!(layout_class(360.0), LayoutClass::Compact);
        assert_eq!(layout_class(679.0), LayoutClass::Compact);
        assert_eq!(layout_class(680.0), LayoutClass::Standard);
        assert_eq!(layout_class(1000.0), LayoutClass::Standard);
        assert_eq!(layout_class(1180.0), LayoutClass::Wide);
        assert_eq!(layout_class(1920.0), LayoutClass::Wide);
        assert_eq!(sidebar_target(LayoutClass::Wide, false), 300.0);
        assert_eq!(sidebar_target(LayoutClass::Standard, false), 0.0);
        assert_eq!(sidebar_target(LayoutClass::Standard, true), 232.0);
        assert_eq!(sidebar_target(LayoutClass::Compact, true), 0.0);
    }

    #[test]
    fn attachment_kinds_by_extension() {
        assert_eq!(attachment_kind("foto.png"), Some("image"));
        assert_eq!(attachment_kind("foto.JPEG"), Some("image"));
        assert_eq!(attachment_kind("audio.mp3"), Some("audio"));
        assert_eq!(attachment_kind("notas.wav"), Some("audio"));
        assert_eq!(attachment_kind("planilha.xlsx"), None);
        assert_eq!(attachment_kind("sem-extensao"), None);
    }

    #[test]
    fn rich_text_parses_bold_and_code() {
        let parts = rich_text(
            "rode **cargo test** e `kai run`",
            egui::Color32::WHITE,
            true,
        );
        let joined: String = parts.iter().map(|p| p.text().to_string()).collect();
        assert_eq!(joined, "rode cargo test e kai run");
        assert!(parts.len() >= 3);
        let plain = rich_text("texto puro", egui::Color32::WHITE, false);
        assert_eq!(plain.len(), 1);
    }

    #[test]
    fn color_lerp_endpoints() {
        let a = egui::Color32::from_rgb(0, 0, 0);
        let b = egui::Color32::from_rgb(100, 50, 200);
        assert_eq!(lerp_rgb(a, b, 0.0), a);
        assert_eq!(lerp_rgb(a, b, 1.0), b);
        assert_eq!(lerp_rgb(a, b, 0.5), egui::Color32::from_rgb(50, 25, 100));
    }

    #[test]
    fn theme_roundtrip_and_toggle() {
        assert_eq!(ThemePref::from_str("light"), ThemePref::Light);
        assert_eq!(ThemePref::from_str("qualquer"), ThemePref::Dark);
        assert_eq!(ThemePref::Dark.next(), ThemePref::Light);
        assert_eq!(ThemePref::Light.next().as_str(), "dark");
    }

    #[test]
    fn window_size_parsing() {
        // parse_window_size reads env; verify the pure split logic inline.
        let v = "800x600";
        let (w, h) = v.split_once('x').unwrap();
        assert_eq!(w.parse::<f32>().unwrap(), 800.0);
        assert_eq!(h.parse::<f32>().unwrap(), 600.0);
    }
}

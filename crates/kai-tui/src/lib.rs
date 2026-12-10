//! Terminal client: same daemon, same session — rich, animated, responsive.
//!
//! The daemon is never called from the loop that draws and reads keys: every
//! request runs on a worker ([`rpc`]) and its late answer is applied to the
//! session it belongs to. Scrolling and the composer work on visual cells
//! (grapheme width), not on characters, so CJK, accents and emoji keep the
//! cursor and the transcript honest.

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use kai_client::{CallError, Client};
use kai_motion::{stagger, Anim, Motion, MotionPrefs};
use kai_protocol::{methods, ApprovalInfo, EventEnvelope, SessionInfo, TurnInfo};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{IsTerminal, Stdout};
use std::ops::{Deref, DerefMut};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

mod rpc;
use rpc::{Reply, RequestKind, Rpc};

const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutMode {
    /// One column: chat first, sessions behind Tab.
    Compact,
    /// Sidebar + chat.
    Standard,
    /// Sidebar + chat + inspector.
    Wide,
}

/// Breakpoints by terminal width (columns).
pub fn layout_for(width: u16, _height: u16) -> LayoutMode {
    if width < 64 {
        LayoutMode::Compact
    } else if width >= 148 {
        LayoutMode::Wide
    } else {
        LayoutMode::Standard
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorTier {
    Basic,
    Indexed,
    True,
}

fn color_tier() -> ColorTier {
    match std::env::var("COLORTERM").unwrap_or_default().as_str() {
        "truecolor" | "24bit" => return ColorTier::True,
        _ => {}
    }
    let term = std::env::var("TERM").unwrap_or_default();
    if term.contains("truecolor") || term.contains("direct") {
        ColorTier::True
    } else if term.contains("256") {
        ColorTier::Indexed
    } else {
        ColorTier::Basic
    }
}

fn rgb(c: (u8, u8, u8)) -> Color {
    Color::Rgb(c.0, c.1, c.2)
}

#[allow(dead_code)] // exercised by colour tests and available to motion callers
fn lerp_color(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    rgb((
        (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t) as u8,
        (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t) as u8,
        (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t) as u8,
    ))
}

/// Spinner frame for `elapsed`; static dot under reduced motion.
pub fn spinner_frame(elapsed: Duration, prefs: MotionPrefs) -> &'static str {
    if prefs.reduced {
        return "●";
    }
    let step = (elapsed.as_millis() / 80) as usize;
    SPINNER[step % SPINNER.len()]
}

/// Indeterminate shimmer bar: a bright window sweeping across dim blocks.
pub fn shimmer_bar(width: usize, elapsed: Duration, prefs: MotionPrefs) -> String {
    if width == 0 {
        return String::new();
    }
    if prefs.reduced {
        return "─".repeat(width);
    }
    let period = 1400.0f32;
    let phase = (elapsed.as_secs_f32() * 1000.0) % period / period;
    let center = (phase * (width as f32 + 6.0)) as i32 - 3;
    let mut out = String::with_capacity(width);
    for i in 0..width as i32 {
        let d = (i - center).abs();
        out.push(if d == 0 {
            '█'
        } else if d == 1 {
            '▓'
        } else if d == 2 {
            '▒'
        } else {
            '░'
        });
    }
    out
}

/// Sparkle burst rendered right after a successful run; vanishes under reduced motion.
pub fn burst_sparkles(elapsed: Duration, prefs: MotionPrefs) -> String {
    if prefs.reduced {
        return String::new();
    }
    let total = Motion::Success.duration();
    if elapsed >= total {
        return String::new();
    }
    let t = elapsed.as_secs_f32() / total.as_secs_f32();
    let n = ((1.0 - t) * 7.0).ceil() as usize;
    let glyphs = ['✦', '✧', '✶', '·', '✦', '✧', '✶'];
    glyphs.iter().take(n).collect()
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

/// Raw accent per role. Contrast is decided in [`role_style`], which keeps body
/// text at the terminal foreground and never relies on color alone.
fn role_color(role: &str) -> (u8, u8, u8) {
    match role {
        "user" | "você" => (56, 189, 248),
        "assistant" => (74, 222, 128),
        "ação" => (192, 132, 252),
        "resultado" => (45, 212, 191),
        "erro" => (248, 113, 113),
        "aprovação" => (250, 204, 21),
        "aviso" => (251, 146, 60),
        _ => (148, 163, 184),
    }
}

fn accent(role: &str) -> Color {
    match color_tier() {
        ColorTier::Basic => match role {
            "erro" => Color::Red,
            "aviso" => Color::Yellow,
            "user" | "você" => Color::Blue,
            "aprovação" => Color::Yellow,
            "ação" => Color::Magenta,
            _ => Color::Green,
        },
        ColorTier::Indexed => match role {
            "erro" => Color::Indexed(203),
            "aviso" => Color::Indexed(214),
            "user" | "você" => Color::Indexed(75),
            "aprovação" => Color::Indexed(220),
            "ação" => Color::Indexed(141),
            _ => Color::Indexed(78),
        },
        ColorTier::True => rgb(role_color(role)),
    }
}

/// Essential text keeps the terminal foreground; role names carry an icon and
/// bold so color is never the only signal.
fn role_style(role: &str) -> Style {
    Style::default()
        .fg(accent(role))
        .add_modifier(Modifier::BOLD)
}

fn display_role(role: &str) -> String {
    match role {
        "user" => "você".to_string(),
        other => other.to_string(),
    }
}

/// Markdown-lite inline parsing: **bold**, `code`, *italic*.
pub fn parse_inline(text: &str) -> Vec<(String, bool, bool, bool)> {
    // (text, bold, italic, code)
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<(String, bool, bool, bool)> = Vec::new();
    let (mut bold, mut italic, mut code) = (false, false, false);
    fn flush(
        cur: &mut String,
        out: &mut Vec<(String, bool, bool, bool)>,
        bold: bool,
        italic: bool,
        code: bool,
    ) {
        if !cur.is_empty() {
            out.push((std::mem::take(cur), bold, italic, code));
        }
    }
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            flush(&mut cur, &mut out, bold, italic, code);
            bold = !bold;
            i += 2;
            continue;
        }
        if chars[i] == '*' && !bold {
            flush(&mut cur, &mut out, bold, italic, code);
            italic = !italic;
            i += 1;
            continue;
        }
        if chars[i] == '`' {
            flush(&mut cur, &mut out, bold, italic, code);
            code = !code;
            i += 1;
            continue;
        }
        cur.push(chars[i]);
        i += 1;
    }
    flush(&mut cur, &mut out, bold, italic, code);
    if out.is_empty() {
        out.push((String::new(), false, false, false));
    }
    out
}

fn spans_for(text: &str, base_fg: Color, heading: bool) -> Vec<Span<'static>> {
    parse_inline(text)
        .into_iter()
        .map(|(t, bold, italic, code)| {
            let mut style = Style::default().fg(if code { Color::Cyan } else { base_fg });
            if bold || heading {
                style = style.add_modifier(Modifier::BOLD);
            }
            if italic {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if code {
                style = style.bg(Color::Reset).add_modifier(Modifier::DIM);
            }
            Span::styled(t, style)
        })
        .collect()
}

/// Wraps styled spans at `width` using display cells, never splitting a
/// grapheme. This is the one place that decides where a visual line ends, so
/// scrolling counts exactly what is drawn.
fn wrap_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for span in spans {
        let mut chunk = String::new();
        for grapheme in span.content.graphemes(true) {
            let w = UnicodeWidthStr::width(grapheme);
            if used > 0 && used + w > width {
                if !chunk.is_empty() {
                    current.push(Span::styled(std::mem::take(&mut chunk), span.style));
                }
                out.push(Line::from(std::mem::take(&mut current)));
                used = 0;
            }
            chunk.push_str(grapheme);
            used += w;
        }
        if !chunk.is_empty() {
            current.push(Span::styled(chunk, span.style));
        }
    }
    out.push(Line::from(current));
    out
}

fn wrap_text_line(line: &str, width: usize, base: Color) -> Vec<Line<'static>> {
    wrap_spans(spans_for(line, base, false), width)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Chat,
    Sessions,
}

struct Msg {
    role: String,
    text: String,
    born: Instant,
    delay: Duration,
}

impl Msg {
    fn new(role: String, text: String) -> Self {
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

struct SessionView {
    messages: Vec<Msg>,
    stream: String,
    input: String,
    cursor: usize,
    selection: Option<usize>,
    approvals: Vec<ApprovalInfo>,
    approval_sel: usize,
    approval_confirm: Option<String>,
    show_approvals: bool,
    approvals_since: Option<Instant>,
    status: String,
    busy: bool,
    cancelling: bool,
    cancel_pending: bool,
    deciding: bool,
    // None follows the bottom; Some is the first visible visual row.
    scroll: Option<usize>,
    scroll_limit: usize,
    chat_page: usize,
    run_id: Option<String>,
    event_cursor: i64,
    pending_send: Option<String>,
    uncertain_send: Option<String>,
    loading: bool,
    loaded: bool,
    dirty_approvals: bool,
    approval_revision: u64,
    model_label: String,
    route_label: String,
    tokens_in: u64,
    tokens_out: u64,
    changed_at: Instant,
}

impl Default for SessionView {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            stream: String::new(),
            input: String::new(),
            cursor: 0,
            selection: None,
            approvals: Vec::new(),
            approval_sel: 0,
            approval_confirm: None,
            show_approvals: false,
            approvals_since: None,
            status: String::new(),
            busy: false,
            cancelling: false,
            cancel_pending: false,
            deciding: false,
            scroll: None,
            scroll_limit: 0,
            chat_page: 1,
            run_id: None,
            event_cursor: 0,
            pending_send: None,
            uncertain_send: None,
            loading: false,
            loaded: false,
            dirty_approvals: false,
            approval_revision: 0,
            model_label: String::new(),
            route_label: String::new(),
            tokens_in: 0,
            tokens_out: 0,
            changed_at: Instant::now(),
        }
    }
}

struct App {
    client: Arc<Client>,
    rpc: Rpc,
    replies: mpsc::Receiver<Reply>,
    session: SessionInfo,
    sessions: Vec<SessionInfo>,
    view: SessionView,
    saved: HashMap<String, SessionView>,
    requested_session: Option<String>,
    next_request: u64,
    listing: bool,
    creating: bool,
    disconnected: bool,
    reconnecting: bool,
    inflight: usize,
    show_help: bool,
    help_scroll: usize,
    help_limit: usize,
    show_inspector: bool,
    quit: bool,
    focus: Focus,
    prefs: MotionPrefs,
    started: Instant,
    last_change: Instant,
    burst_at: Option<Instant>,
    daemon_status: Value,
    sidebar_rect: Rect,
    approvals_rect: Rect,
    sessions_overlay: bool,
}

impl Deref for App {
    type Target = SessionView;

    fn deref(&self) -> &Self::Target {
        &self.view
    }
}

impl DerefMut for App {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.view
    }
}

impl App {
    fn start(client: Client, session: Option<String>) -> Self {
        let (rpc, replies) = Rpc::new();
        let now = Instant::now();
        let mut app = Self {
            client: Arc::new(client),
            rpc,
            replies,
            session: SessionInfo::default(),
            sessions: Vec::new(),
            view: SessionView {
                status: "conectando…".into(),
                changed_at: now,
                ..SessionView::default()
            },
            saved: HashMap::new(),
            requested_session: session,
            next_request: 0,
            listing: false,
            creating: false,
            disconnected: false,
            reconnecting: false,
            inflight: 0,
            show_help: false,
            help_scroll: 0,
            help_limit: 0,
            show_inspector: true,
            quit: false,
            focus: Focus::Chat,
            prefs: MotionPrefs::from_env(),
            started: now,
            last_change: now,
            burst_at: None,
            daemon_status: Value::Null,
            sidebar_rect: Rect::default(),
            approvals_rect: Rect::default(),
            sessions_overlay: false,
        };
        app.refresh_sessions();
        app
    }

    fn request(&mut self, kind: RequestKind, method: &'static str, params: Value) {
        self.inflight += 1;
        self.rpc.call(&self.client, kind, method, params);
    }

    fn refresh_sessions(&mut self) {
        if !self.listing {
            self.listing = true;
            self.inflight += 1;
            self.rpc.call(
                &self.client,
                RequestKind::Sessions,
                methods::SESSION_LIST,
                json!({}),
            );
        }
    }

    fn view_for(&mut self, session_id: &str) -> &mut SessionView {
        if session_id == self.session.id {
            &mut self.view
        } else {
            self.saved.entry(session_id.to_owned()).or_default()
        }
    }

    fn touch(&mut self) {
        self.last_change = Instant::now();
        self.view.changed_at = self.last_change;
    }

    fn reload(&mut self) {
        if self.disconnected {
            if !self.reconnecting {
                self.reconnecting = true;
                self.inflight += 1;
                self.rpc.reconnect(&self.client);
            }
            return;
        }
        self.refresh_sessions();
        self.load_session();
        self.request(RequestKind::Status, methods::STATUS, json!({}));
        self.status = "recarregado".into();
    }

    fn load_session(&mut self) {
        if self.loading || self.session.id.is_empty() {
            return;
        }
        self.loading = true;
        let sid = self.session.id.clone();
        self.request(
            RequestKind::Load(sid.clone()),
            methods::SESSION_GET,
            json!({"session_id": sid, "after_event": self.event_cursor}),
        );
    }

    fn finish_request(&mut self, reply: Reply) {
        self.inflight = self.inflight.saturating_sub(1);
        match reply {
            Reply::Connected(result) => {
                self.reconnecting = false;
                match result {
                    Ok(client) => {
                        self.client = Arc::new(client);
                        self.disconnected = false;
                        self.view.status = "reconectado; verificando a sessão".into();
                        self.load_session();
                        self.refresh_sessions();
                    }
                    Err(error) => {
                        self.view.status = format!("falha ao reconectar: {error}");
                    }
                }
            }
            Reply::Call(kind, result) => self.finish_call(kind, result),
        }
        self.touch();
    }

    fn transport(&mut self, error: &anyhow::Error) -> bool {
        match error.downcast_ref::<CallError>() {
            Some(CallError::Disconnected | CallError::DeliveryUncertain) => {
                self.disconnected = true;
                self.view.status = "desconectado — Ctrl+R reconecta".into();
                true
            }
            _ => false,
        }
    }

    fn finish_call(&mut self, kind: RequestKind, result: Result<Value>) {
        match kind {
            RequestKind::Sessions => {
                self.listing = false;
                match result.and_then(|value| Ok(serde_json::from_value(value)?)) {
                    Ok(sessions) => self.sessions = sessions,
                    Err(error) => {
                        self.transport(&error);
                        self.view.status = format!("falha ao listar sessões: {error}");
                        return;
                    }
                }
                if self.session.id.is_empty() && !self.disconnected {
                    let requested = self.requested_session.take();
                    let selected = requested
                        .as_deref()
                        .and_then(|id| self.sessions.iter().find(|s| s.id == id))
                        .or_else(|| self.sessions.first())
                        .cloned();
                    match selected {
                        Some(session) => self.switch_session(session),
                        None => self.new_session(),
                    }
                }
            }
            RequestKind::Status => {
                if let Ok(value) = result {
                    self.daemon_status = value;
                }
            }
            RequestKind::Create => {
                self.creating = false;
                match result.and_then(|value| Ok(serde_json::from_value::<SessionInfo>(value)?)) {
                    Ok(session) => {
                        self.sessions.insert(0, session.clone());
                        self.switch_session(session);
                        self.refresh_sessions();
                    }
                    Err(error) => {
                        self.transport(&error);
                        self.status = format!("falha ao criar sessão: {error}");
                    }
                }
            }
            RequestKind::Load(sid) => {
                if let Err(error) = &result {
                    self.transport(error);
                }
                self.view_for(&sid).finish_load(result);
            }
            RequestKind::Send {
                sid,
                request_id,
                prompt,
            } => {
                if let Err(error) = &result {
                    self.transport(error);
                }
                self.view_for(&sid)
                    .finish_send(result, &request_id, &prompt);
            }
            RequestKind::Approvals { sid, revision } => {
                self.view_for(&sid).finish_approvals(result, revision);
            }
            RequestKind::Decide {
                sid,
                approval_id,
                approve,
            } => {
                if let Err(error) = &result {
                    self.transport(error);
                }
                self.view_for(&sid)
                    .finish_decide(result, &approval_id, approve);
            }
            RequestKind::Cancel { sid, run_id } => {
                if let Err(error) = &result {
                    self.transport(error);
                }
                let reload = self.view_for(&sid).finish_cancel(result, &run_id);
                if reload {
                    self.load_session();
                }
            }
        }
    }

    fn drain_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok(reply) = self.replies.try_recv() {
            self.finish_request(reply);
            changed = true;
        }
        // Bound each tick even when an active stream continually feeds events.
        for _ in 0..256 {
            match self.client.poll_event() {
                Ok(Some(ev)) => {
                    let sid = ev.session_id.clone();
                    let current = sid == self.session.id;
                    self.view_for(&sid).accept_event(ev);
                    changed |= current;
                }
                Ok(None) => break,
                Err(_) => {
                    if !self.disconnected {
                        self.disconnected = true;
                        self.view.status = "desconectado — Ctrl+R reconecta".into();
                        changed = true;
                    }
                    break;
                }
            }
        }
        if self.dirty_approvals && !self.disconnected {
            self.refresh_approvals();
        }
        if changed {
            self.touch();
        }
        changed
    }

    fn refresh_approvals(&mut self) {
        self.dirty_approvals = false;
        self.approval_confirm = None;
        self.approval_revision += 1;
        let sid = self.session.id.clone();
        let revision = self.approval_revision;
        self.request(
            RequestKind::Approvals {
                sid: sid.clone(),
                revision,
            },
            methods::APPROVAL_LIST,
            json!({"session_id": sid}),
        );
    }

    fn send(&mut self) {
        let prompt = self.view.input.trim().to_string();
        if prompt.is_empty() || self.busy || self.pending_send.is_some() {
            return;
        }
        if self.disconnected || self.uncertain_send.is_some() || !self.loaded {
            self.status = "confirme a sessão com Ctrl+R antes de enviar".into();
            return;
        }
        self.next_request += 1;
        let request_id = format!("{}:{}", self.client.client_id, self.next_request);
        self.pending_send = Some(request_id.clone());
        self.status = "envio pendente de confirmação".into();
        let sid = self.session.id.clone();
        let params = json!({
            "session_id": sid,
            "prompt": prompt,
            "local_only": false,
            "request_id": request_id,
        });
        self.request(
            RequestKind::Send {
                sid: sid.clone(),
                request_id: request_id.clone(),
                prompt,
            },
            methods::SESSION_SEND,
            params,
        );
    }

    /// Ctrl+C cancels a run and never leaves the client; Ctrl+Q is the exit.
    fn interrupt(&mut self) {
        if self.busy || self.pending_send.is_some() {
            self.cancel();
        } else {
            self.status = "nada em execução; Ctrl+Q sai (rascunho preservado)".into();
        }
    }

    fn cancel(&mut self) {
        if self.disconnected || self.cancelling || self.cancel_pending {
            return;
        }
        if !self.busy {
            self.status = "nenhuma execução ativa".into();
            return;
        }
        let Some(run_id) = self.run_id.clone() else {
            self.status = "execução sem run_id; Ctrl+R verifica o estado".into();
            return;
        };
        self.cancel_pending = true;
        self.status = "enviando pedido de cancelamento…".into();
        let sid = self.session.id.clone();
        self.request(
            RequestKind::Cancel {
                sid: sid.clone(),
                run_id: run_id.clone(),
            },
            methods::SESSION_CANCEL,
            json!({"session_id": sid, "run_id": run_id}),
        );
    }

    fn decide(&mut self, approve: bool) {
        if self.deciding {
            return;
        }
        let Some(approval) = self.approvals.get(self.approval_sel) else {
            return;
        };
        if approval.session_id != self.session.id {
            self.status = "aprovação pertence a outra sessão".into();
            return;
        }
        if approve && self.approval_confirm.as_deref() != Some(approval.id.as_str()) {
            self.approval_confirm = Some(approval.id.clone());
            self.status = "Enter de novo confirma: aprovar uma vez".into();
            return;
        }
        let approval_id = approval.id.clone();
        self.approval_confirm = None;
        self.deciding = true;
        let decision = if approve { "approve" } else { "deny" };
        self.request(
            RequestKind::Decide {
                sid: self.session.id.clone(),
                approval_id: approval_id.clone(),
                approve,
            },
            methods::APPROVAL_DECIDE,
            json!({"approval_id": approval_id, "decision": decision, "scope": "once"}),
        );
    }

    fn new_session(&mut self) {
        if self.creating || self.disconnected {
            return;
        }
        self.creating = true;
        self.request(
            RequestKind::Create,
            methods::SESSION_CREATE,
            json!({"title": "tui"}),
        );
    }

    fn switch_session(&mut self, session: SessionInfo) {
        if session.id == self.session.id {
            self.sessions_overlay = false;
            return;
        }
        let old_id = std::mem::replace(&mut self.session, session).id;
        let next = self.saved.remove(&self.session.id).unwrap_or_default();
        let previous = std::mem::replace(&mut self.view, next);
        if !old_id.is_empty() {
            self.saved.insert(old_id, previous);
        }
        self.sessions_overlay = false;
        self.focus = Focus::Chat;
        if !self.disconnected {
            self.load_session();
        }
    }

    fn select_session(&mut self, delta: i32) {
        if self.sessions.is_empty() {
            return;
        }
        let current = self
            .sessions
            .iter()
            .position(|s| s.id == self.session.id)
            .unwrap_or(0) as i32;
        let index = (current + delta).rem_euclid(self.sessions.len() as i32) as usize;
        self.switch_session(self.sessions[index].clone());
    }

    fn select_session_at(&mut self, row: usize) {
        if let Some(session) = self.sessions.get(row).cloned() {
            self.switch_session(session);
        }
    }

    fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        if self.show_help {
            match code {
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::F(1) => self.show_help = false,
                KeyCode::Char('q') if mods.contains(KeyModifiers::CONTROL) => self.quit = true,
                KeyCode::Up => self.help_scroll = self.help_scroll.saturating_sub(1),
                KeyCode::Down => {
                    self.help_scroll = (self.help_scroll + 1).min(self.help_limit);
                }
                KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(8),
                KeyCode::PageDown => {
                    self.help_scroll = (self.help_scroll + 8).min(self.help_limit);
                }
                _ => {}
            }
            return;
        }
        if self.show_approvals && !self.approvals.is_empty() {
            match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.approval_sel = self.approval_sel.saturating_sub(1);
                    self.approval_confirm = None;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.approval_sel = (self.approval_sel + 1).min(self.approvals.len() - 1);
                    self.approval_confirm = None;
                }
                KeyCode::Enter | KeyCode::Char('y') => self.decide(true),
                KeyCode::Char('d') | KeyCode::Char('n') => self.decide(false),
                KeyCode::Esc | KeyCode::Tab => {
                    self.show_approvals = false;
                    self.approval_confirm = None;
                    self.focus = Focus::Chat;
                }
                _ => {}
            }
            return;
        }
        let control = mods.contains(KeyModifiers::CONTROL);
        if control {
            match code {
                KeyCode::Char('c') => self.interrupt(),
                KeyCode::Char('q') => self.quit = true,
                KeyCode::Char('n') => self.new_session(),
                KeyCode::Char('r') => {
                    self.status = "recarregando…".into();
                    self.reload();
                }
                KeyCode::Char('a') => {
                    self.show_approvals = !self.show_approvals;
                    self.approvals_since = if self.show_approvals {
                        Some(Instant::now())
                    } else {
                        None
                    };
                    if self.show_approvals {
                        self.refresh_approvals();
                    }
                }
                KeyCode::Char('m') => {
                    self.prefs = if self.prefs.reduced {
                        MotionPrefs::full()
                    } else {
                        MotionPrefs::reduced()
                    };
                    self.status = if self.prefs.reduced {
                        "movimento reduzido".into()
                    } else {
                        "movimento ligado".into()
                    };
                }
                KeyCode::Char('i') => {
                    self.show_inspector = !self.show_inspector;
                    self.status = if self.show_inspector {
                        "inspetor visível em telas largas".into()
                    } else {
                        "inspetor oculto".into()
                    };
                }
                KeyCode::Char('/') => self.show_help = true,
                KeyCode::Char('k') => self.delete_to_end(),
                KeyCode::Char('u') => self.delete_to_start(),
                KeyCode::Left => self.move_cursor(-1, mods),
                KeyCode::Right => self.move_cursor(1, mods),
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::F(1) => self.show_help = true,
            KeyCode::Char('?') if self.view.input.is_empty() => self.show_help = true,
            KeyCode::Esc => {
                if self.sessions_overlay {
                    self.sessions_overlay = false;
                    self.focus = Focus::Chat;
                } else {
                    self.selection = None;
                }
            }
            KeyCode::Tab => {
                self.focus = if self.focus == Focus::Chat {
                    Focus::Sessions
                } else {
                    Focus::Chat
                };
                self.sessions_overlay = self.focus == Focus::Sessions;
            }
            KeyCode::Enter => self.send(),
            KeyCode::Backspace => self.delete_backward(),
            KeyCode::Delete => self.delete_forward(),
            KeyCode::Left => self.move_cursor(-1, mods),
            KeyCode::Right => self.move_cursor(1, mods),
            KeyCode::Home => {
                self.cursor = 0;
                self.selection = None;
            }
            KeyCode::End => {
                self.cursor = self.view.input.len();
                self.selection = None;
            }
            KeyCode::Char(c) => self.insert_char(c),
            KeyCode::Up => {
                if self.focus == Focus::Sessions {
                    self.select_session(-1);
                } else {
                    self.scroll_by(-1);
                }
            }
            KeyCode::Down => {
                if self.focus == Focus::Sessions {
                    self.select_session(1);
                } else {
                    self.scroll_by(1);
                }
            }
            KeyCode::PageUp => {
                let page = self.chat_page.max(1) as isize;
                self.scroll_by(-page)
            }
            KeyCode::PageDown => {
                let page = self.chat_page.max(1) as isize;
                self.scroll_by(page)
            }
            _ => {}
        }
    }

    fn handle_mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        match kind {
            MouseEventKind::ScrollUp => self.scroll_by(-3),
            MouseEventKind::ScrollDown => self.scroll_by(3),
            MouseEventKind::Down(MouseButton::Left) => {
                let sidebar = self.sidebar_rect;
                if sidebar.width > 2
                    && sidebar.height > 2
                    && col >= sidebar.x
                    && col < sidebar.x + sidebar.width
                    && row > sidebar.y
                    && row + 1 < sidebar.y + sidebar.height
                {
                    let idx = ((row - sidebar.y - 1) / 2) as usize;
                    self.select_session_at(idx);
                }
                let approvals = self.approvals_rect;
                if self.show_approvals
                    && approvals.width > 2
                    && approvals.height > 2
                    && col >= approvals.x
                    && col < approvals.x + approvals.width
                    && row > approvals.y
                    && row + 1 < approvals.y + approvals.height
                {
                    let idx = ((row - approvals.y - 1) / 2) as usize;
                    if idx < self.approvals.len() {
                        self.approval_sel = idx;
                        self.approval_confirm = None;
                    }
                }
            }
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        if self.busy || self.pending_send.is_some() || self.reconnecting {
            return true;
        }
        let now = Instant::now();
        if now.duration_since(self.last_change) < Duration::from_millis(500) {
            return true;
        }
        self.burst_at
            .map(|t| now.duration_since(t) < Motion::Success.duration())
            .unwrap_or(false)
    }
}

impl SessionView {
    fn push(&mut self, role: impl Into<String>, text: impl Into<String>) {
        let index = self.messages.len();
        let mut msg = Msg::new(role.into(), text.into());
        msg.delay = stagger(index % 8, 35, 210);
        self.messages.push(msg);
        self.changed_at = Instant::now();
    }

    fn finish_load(&mut self, result: Result<Value>) {
        self.loading = false;
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                self.status = format!("falha ao carregar a sessão: {error}");
                return;
            }
        };
        match serde_json::from_value::<Vec<TurnInfo>>(value["turns"].clone()) {
            Ok(turns) => {
                self.messages = turns
                    .into_iter()
                    .map(|t| {
                        let content = if t.role == "assistant" {
                            kai_widgets::to_plain(&t.content)
                        } else {
                            t.content
                        };
                        Msg::settled(display_role(&t.role), content)
                    })
                    .collect();
            }
            Err(error) => self.status = format!("histórico inválido: {error}"),
        }
        if let Ok(approvals) = serde_json::from_value(value["pending_approvals"].clone()) {
            self.set_approvals(approvals);
        }
        let run = &value["run"];
        let run_id = run["run_id"].as_str().map(str::to_owned);
        let status = run["status"].as_str().unwrap_or("");
        let active = matches!(status, "running" | "cancelling");
        if active {
            self.run_id = run_id.clone();
            self.busy = true;
            self.cancelling = status == "cancelling";
            self.status = if self.cancelling {
                "cancelamento solicitado".into()
            } else {
                "executando — Ctrl+C cancela".into()
            };
        } else if !self.busy {
            self.run_id = None;
            self.cancelling = false;
        }
        let run_request = run["request_id"].as_str();
        let mut confirmed = false;
        if let Some(uncertain) = self.uncertain_send.clone() {
            if run_request == Some(uncertain.as_str()) {
                self.uncertain_send = None;
                confirmed = true;
            } else if !self.busy {
                self.status = "envio não confirmado; revise o histórico antes de reenviar".into();
            }
        }
        if confirmed {
            self.status = if self.cancelling {
                "envio confirmado · cancelamento solicitado".into()
            } else if self.busy {
                "envio confirmado · executando".into()
            } else {
                "envio confirmado".into()
            };
        }
        let cursor = value["event_cursor"].as_i64().unwrap_or(self.event_cursor);
        if let Some(events) = value["events"].as_array() {
            for event in events {
                if let Ok(event) = serde_json::from_value::<EventEnvelope>(event.clone()) {
                    self.apply_event(event);
                }
            }
        }
        self.event_cursor = self.event_cursor.max(cursor);
        self.loaded = true;
    }

    fn finish_send(&mut self, result: Result<Value>, request_id: &str, prompt: &str) {
        self.pending_send = None;
        match result {
            Ok(ack) => {
                match ack["request_id"].as_str() {
                    Some(answered) if answered != request_id => {
                        // The daemon answered a different request; treat this one as uncertain.
                        self.uncertain_send = Some(request_id.to_owned());
                        self.status =
                            "confirmação não corresponde ao envio; Ctrl+R verifica".into();
                        return;
                    }
                    Some(_) => {}
                    // Older daemons omit the field: the run was accepted, correlation is absent.
                    None => self.status = "enviado (daemon sem correlação de pedido)".into(),
                }
                self.uncertain_send = None;
                let run_id = ack["run_id"].as_str().unwrap_or("").to_string();
                if !run_id.is_empty() {
                    self.run_id = Some(run_id);
                }
                self.busy = true;
                self.cancelling = false;
                self.cancel_pending = false;
                self.scroll = None;
                self.push("você", prompt.to_owned());
                if self.input.trim() == prompt {
                    self.input.clear();
                    self.cursor = 0;
                    self.selection = None;
                }
                if self.status.is_empty() || self.status.starts_with("enviado (") {
                    self.status = "executando — Ctrl+C cancela".into();
                }
            }
            Err(error) => {
                let uncertain = matches!(
                    error.downcast_ref::<CallError>(),
                    Some(CallError::DeliveryUncertain)
                );
                if uncertain {
                    self.uncertain_send = Some(request_id.to_owned());
                    self.status = "entrega incerta — Ctrl+R verifica antes de reenviar".into();
                } else {
                    self.status = format!("envio recusado: {error}. A mensagem continua editável.");
                }
            }
        }
    }

    fn finish_approvals(&mut self, result: Result<Value>, revision: u64) {
        if revision != self.approval_revision {
            return;
        }
        match result.and_then(|value| Ok(serde_json::from_value(value)?)) {
            Ok(approvals) => self.set_approvals(approvals),
            Err(error) => self.status = format!("falha ao listar aprovações: {error}"),
        }
    }

    fn finish_decide(&mut self, result: Result<Value>, approval_id: &str, approve: bool) {
        self.deciding = false;
        match result {
            Ok(_) => {
                self.approvals.retain(|a| a.id != approval_id);
                self.status = if approve {
                    "aprovado uma vez".into()
                } else {
                    "negado".into()
                };
                self.show_approvals = !self.approvals.is_empty();
                if self.approval_sel >= self.approvals.len() {
                    self.approval_sel = self.approvals.len().saturating_sub(1);
                }
            }
            Err(error) => self.status = format!("decisão não confirmada: {error}"),
        }
        self.dirty_approvals = true;
    }

    /// True when the caller should reload the session (terminal ACK).
    fn finish_cancel(&mut self, result: Result<Value>, run_id: &str) -> bool {
        self.cancel_pending = false;
        if self.run_id.as_deref() != Some(run_id) || !self.busy {
            return true;
        }
        match result {
            Ok(value)
                if matches!(
                    value["status"].as_str(),
                    Some("completed" | "failed" | "cancelled")
                ) =>
            {
                self.status = "execução já terminou; verificando desfecho".into();
                true
            }
            Ok(value) if value["status"].as_str() == Some("cancelling") => {
                self.mark_cancelling();
                false
            }
            Ok(_) => {
                self.mark_cancelling();
                false
            }
            Err(error) => {
                self.status = format!("cancelamento não confirmado: {error}");
                true
            }
        }
    }

    fn mark_cancelling(&mut self) {
        self.cancelling = true;
        self.cancel_pending = false;
        self.status = "cancelamento solicitado — aguardando desfecho".into();
    }

    fn set_approvals(&mut self, approvals: Vec<ApprovalInfo>) {
        let first = self.approvals.is_empty();
        self.approvals = approvals;
        if self.approval_sel >= self.approvals.len() {
            self.approval_sel = self.approvals.len().saturating_sub(1);
        }
        if first && !self.approvals.is_empty() && !self.show_approvals {
            self.show_approvals = true;
            self.approvals_since = Some(Instant::now());
        }
        if self.approvals.is_empty() {
            self.show_approvals = false;
            self.approval_confirm = None;
        }
    }

    fn accept_event(&mut self, ev: EventEnvelope) {
        self.apply_event(ev);
    }

    fn apply_event(&mut self, ev: EventEnvelope) {
        // Live and replayed events share one cursor: a seq already applied is dropped.
        if ev.seq > 0 && ev.seq <= self.event_cursor {
            return;
        }
        if ev.seq > 0 {
            self.event_cursor = ev.seq;
        }
        self.changed_at = Instant::now();
        let run_id = ev.payload["run_id"].as_str();
        if let (Some(event_run), Some(current)) = (run_id, self.run_id.as_deref()) {
            if event_run != current
                && matches!(
                    ev.kind.as_str(),
                    "run.finished" | "run.error" | "run.cancelled" | "run.cancelling"
                )
            {
                return;
            }
        }
        match ev.kind.as_str() {
            "run.started" => {
                if let Some(id) = run_id {
                    self.run_id = Some(id.to_owned());
                }
                self.busy = true;
                self.cancelling = false;
                self.status = "executando — Ctrl+C cancela".into();
            }
            "text.delta" => {
                self.stream
                    .push_str(ev.payload["text"].as_str().unwrap_or(""));
                self.busy = true;
            }
            "provider.started" => {
                let provider = ev.payload["provider"].as_str().unwrap_or("");
                let model = ev.payload["model"].as_str().unwrap_or("");
                self.model_label = format!("{provider}:{model}");
            }
            "routing.decided" => {
                let route = ev.payload["route"].as_str().unwrap_or("");
                let source = ev.payload["source"].as_str().unwrap_or("");
                let confidence = ev.payload["confidence"].as_f64().unwrap_or(0.0);
                self.route_label = format!("rota {route} ({source} {confidence:.0}%)");
            }
            "usage" => {
                self.tokens_in += ev.payload["input"].as_u64().unwrap_or(0);
                self.tokens_out += ev.payload["output"].as_u64().unwrap_or(0);
            }
            "tool.proposed" => {
                let summary = ev.payload["summary"].as_str().unwrap_or("");
                let verdict = ev.payload["verdict"].as_str().unwrap_or("");
                self.push("ação", format!("{summary} ({verdict})"));
            }
            "tool.result" => {
                let out = ev.payload["output"].as_str().unwrap_or("");
                let is_error = ev.payload["is_error"].as_bool().unwrap_or(false);
                let short: String = out.chars().take(600).collect();
                self.push(if is_error { "erro" } else { "resultado" }, short);
            }
            "approval.requested" => {
                let summary = ev.payload["summary"].as_str().unwrap_or("");
                self.push("aprovação", summary.to_string());
                self.status = "aprovação pendente — Ctrl+A".into();
                self.dirty_approvals = true;
            }
            "notice" => {
                if let Some(message) = ev.payload["message"].as_str() {
                    self.push("aviso", message.to_string());
                }
            }
            "run.cancelling" => {
                if !self.cancelling {
                    self.mark_cancelling();
                }
            }
            "run.cancelled" => {
                let partial = std::mem::take(&mut self.stream);
                if !partial.trim().is_empty() {
                    self.push("assistant", kai_widgets::to_plain(&partial));
                }
                self.busy = false;
                self.cancelling = false;
                self.cancel_pending = false;
                self.run_id = None;
                self.status = "cancelado".into();
                self.dirty_approvals = true;
            }
            "run.finished" if ev.payload["status"].as_str() == Some("cancelled") => {
                let partial = std::mem::take(&mut self.stream);
                if !partial.trim().is_empty() {
                    self.push("assistant", kai_widgets::to_plain(&partial));
                }
                self.busy = false;
                self.cancelling = false;
                self.cancel_pending = false;
                self.run_id = None;
                self.status = "cancelado".into();
                self.dirty_approvals = true;
            }
            "run.finished" => {
                let text = ev.payload["text"].as_str().unwrap_or("");
                let stream = std::mem::take(&mut self.stream);
                let final_text = if text.trim().is_empty() {
                    stream
                } else if stream.is_empty()
                    || text.starts_with(&stream)
                    || stream.trim() == text.trim()
                {
                    text.to_string()
                } else {
                    // The core revised the answer; the persisted text wins.
                    self.push(
                        "aviso",
                        "a prévia exibida foi substituída pela resposta final".to_string(),
                    );
                    text.to_string()
                };
                if !final_text.trim().is_empty() {
                    let rendered = kai_widgets::to_plain(&final_text);
                    let already_stored = self
                        .messages
                        .last()
                        .is_some_and(|m| m.role == "assistant" && m.text == rendered);
                    if !already_stored {
                        self.push("assistant", rendered);
                    }
                }
                self.busy = false;
                self.cancelling = false;
                self.run_id = None;
                self.status = "pronto".into();
                self.dirty_approvals = true;
            }
            "run.error" => {
                let error = ev.payload["error"].as_str().unwrap_or("");
                let partial = std::mem::take(&mut self.stream);
                if !partial.trim().is_empty() {
                    self.push("aviso", format!("prévia parcial:\n{partial}"));
                }
                self.push("erro", error.to_string());
                self.busy = false;
                self.cancelling = false;
                self.run_id = None;
                self.status = format!("erro: {error}");
            }
            "provider.fallback" => {
                self.status = "fallback de provedor".into();
            }
            "tokens.saved" => {
                let before = ev.payload["before"].as_u64().unwrap_or(0);
                let after = ev.payload["after"].as_u64().unwrap_or(0);
                let saved = before.saturating_sub(after);
                if saved > 0 {
                    self.push(
                        "aviso",
                        format!("tokens: -{saved} ({before} -> {after}, headroom)"),
                    );
                }
            }
            _ => {}
        }
    }

    fn scroll_by(&mut self, delta: isize) {
        let max = self.scroll_limit as isize;
        let current = self.scroll.map(|s| s as isize).unwrap_or(max);
        let next = (current + delta).clamp(0, max);
        self.scroll = if next >= max {
            None
        } else {
            Some(next as usize)
        };
    }

    fn selected_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection?;
        let (start, end) = if anchor <= self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };
        (start != end).then_some((start, end))
    }

    fn prev_boundary(&self, at: usize) -> usize {
        let text = &self.input[..at];
        text.grapheme_indices(true)
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0)
    }

    fn next_boundary(&self, at: usize) -> usize {
        self.input[at..]
            .graphemes(true)
            .next()
            .map(|g| at + g.len())
            .unwrap_or(at)
    }

    fn delete_selection(&mut self) -> bool {
        if let Some((start, end)) = self.selected_range() {
            self.input.replace_range(start..end, "");
            self.cursor = start;
            self.selection = None;
            return true;
        }
        false
    }

    fn insert_char(&mut self, c: char) {
        self.delete_selection();
        self.input.insert(self.cursor, c);
        self.cursor += c.len_utf8();
        self.selection = None;
    }

    fn delete_backward(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor > 0 {
            let start = self.prev_boundary(self.cursor);
            self.input.replace_range(start..self.cursor, "");
            self.cursor = start;
        }
    }

    fn delete_forward(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor < self.input.len() {
            let end = self.next_boundary(self.cursor);
            self.input.replace_range(self.cursor..end, "");
        }
    }

    fn delete_to_end(&mut self) {
        if !self.delete_selection() {
            self.input.truncate(self.cursor);
        }
    }

    fn delete_to_start(&mut self) {
        if !self.delete_selection() {
            self.input.replace_range(..self.cursor, "");
            self.cursor = 0;
        }
    }

    fn move_cursor(&mut self, direction: i8, mods: KeyModifiers) {
        let shift = mods.contains(KeyModifiers::SHIFT);
        if shift {
            if self.selection.is_none() {
                self.selection = Some(self.cursor);
            }
        } else {
            self.selection = None;
        }
        if direction < 0 {
            self.cursor = self.prev_boundary(self.cursor);
        } else if self.cursor < self.input.len() {
            self.cursor = self.next_boundary(self.cursor);
        }
    }
}

fn run_app(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    client: Client,
    session: Option<String>,
) -> Result<()> {
    let mut app = App::start(client, session);
    let mut dirty = true;
    loop {
        if app.quit {
            break;
        }
        if app.drain_events() {
            dirty = true;
        }
        let animating = app.animating();
        if dirty || animating {
            terminal.draw(|f| draw(f, &mut app))?;
            dirty = false;
        }
        let timeout = if animating {
            Duration::from_millis(80)
        } else if app.inflight > 0 {
            Duration::from_millis(60)
        } else {
            Duration::from_millis(400)
        };
        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    app.handle_key(k.code, k.modifiers);
                    app.touch();
                    dirty = true;
                }
                Event::Mouse(m) => {
                    app.handle_mouse(m.kind, m.column, m.row);
                    app.touch();
                    dirty = true;
                }
                Event::Resize(_, _) => dirty = true,
                _ => {}
            }
        } else if animating {
            dirty = true;
        }
    }
    Ok(())
}

pub fn run(client: Client, session: Option<String>) -> Result<()> {
    if !std::io::stdout().is_terminal() {
        anyhow::bail!("a TUI precisa de um terminal interativo; use `kai chat` ou `kai run`");
    }
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let result = run_app(&mut terminal, client, session);
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    result
}

fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let mode = layout_for(area.width, area.height);
    let now = Instant::now();
    let elapsed = now.duration_since(app.started);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(3),
        ])
        .split(area);

    draw_status(f, app, rows[0], elapsed, mode);
    let body = split_body(rows[1], mode);
    app.sidebar_rect = body.first().copied().unwrap_or_default();
    draw_sessions(f, app, body[0], mode);
    draw_chat(f, app, body[1], now);
    if mode == LayoutMode::Wide && app.show_inspector {
        if let Some(rect) = body.get(2) {
            draw_inspector(f, app, *rect);
        }
    }
    draw_input(f, app, rows[3]);
    draw_hints(f, app, rows[2], mode);

    if app.sessions_overlay && mode == LayoutMode::Compact {
        let width = area.width.min(28);
        let rect = Rect {
            x: area.x,
            y: rows[1].y,
            width,
            height: rows[1].height,
        };
        f.render_widget(Clear, rect);
        app.sidebar_rect = rect;
        draw_sessions(f, app, rect, mode);
    }
    if app.show_approvals && !app.approvals.is_empty() {
        draw_approvals(f, app, area, now);
    }
    if app.show_help {
        draw_help(f, app, area);
    }
}

fn split_body(area: Rect, mode: LayoutMode) -> Vec<Rect> {
    match mode {
        LayoutMode::Compact => vec![
            Rect {
                width: 0,
                height: area.height,
                ..area
            },
            area,
        ],
        LayoutMode::Standard => Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(24), Constraint::Min(20)])
            .split(area)
            .to_vec(),
        LayoutMode::Wide => Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(28),
                Constraint::Min(24),
                Constraint::Length(34),
            ])
            .split(area)
            .to_vec(),
    }
}

fn draw_status(f: &mut Frame, app: &App, area: Rect, elapsed: Duration, mode: LayoutMode) {
    let spin = if app.busy || app.pending_send.is_some() {
        format!("{} ", spinner_frame(elapsed, app.prefs))
    } else {
        String::new()
    };
    let burst = app
        .burst_at
        .map(|t| burst_sparkles(t.elapsed(), app.prefs))
        .unwrap_or_default();
    let pending = if app.approvals.is_empty() {
        "sem pendências".to_string()
    } else {
        format!("{} aprovação(ões)", app.approvals.len())
    };
    let state = if app.disconnected {
        "desconectado".to_string()
    } else if app.pending_send.is_some() {
        format!("envio pendente ({})", app.status)
    } else if app.uncertain_send.is_some() {
        "entrega incerta".to_string()
    } else if app.cancelling {
        "cancelando".to_string()
    } else if app.busy {
        "ocupado".to_string()
    } else {
        "pronto".to_string()
    };
    let mut left = format!(
        "{spin}{} · {state}  |  {pending}  |  {}",
        short(&app.session.title, 28),
        app.status
    );
    if !burst.is_empty() {
        left.push(' ');
        left.push_str(&burst);
    }
    if !app.model_label.is_empty() {
        left.push_str(&format!("  |  {}", app.model_label));
    }
    if !app.route_label.is_empty() {
        left.push_str(&format!("  |  {}", app.route_label));
    }
    if app.tokens_in + app.tokens_out > 0 {
        left.push_str(&format!("  |  {} tok", app.tokens_in + app.tokens_out));
    }
    if mode == LayoutMode::Compact {
        left = format!(
            "{spin}{}  |  {} sessões  |  {state}  |  {}",
            short(&app.session.title, 14),
            app.sessions.len(),
            app.status
        );
    }
    let style = if app.disconnected {
        role_style("erro")
    } else {
        Style::default()
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                " kAI ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {left}"), style),
        ])),
        area,
    );
}

fn draw_sessions(f: &mut Frame, app: &App, area: Rect, mode: LayoutMode) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let items: Vec<ListItem> = app
        .sessions
        .iter()
        .map(|s| {
            let active = s.id == app.session.id;
            let marker = if active { "▸" } else { " " };
            let style = if active {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let state = if active && (app.busy || app.pending_send.is_some()) {
                if app.cancelling {
                    " · cancelando"
                } else {
                    " · em execução"
                }
            } else {
                ""
            };
            ListItem::new(vec![
                Line::from(Span::styled(
                    format!("{marker} {}", short(&s.title, 20)),
                    style,
                )),
                Line::from(format!("   {} turnos{state}", s.turn_count)),
            ])
        })
        .collect();
    let title = if mode == LayoutMode::Compact {
        "sessões (Tab)"
    } else {
        "sessões (↑↓/Tab)"
    };
    let mut state = ratatui::widgets::ListState::default();
    if let Some(index) = app.sessions.iter().position(|s| s.id == app.session.id) {
        state.select(Some(index));
    }
    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title))
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol(" ");
    f.render_stateful_widget(list, area, &mut state);
}

fn transcript_lines(app: &App, width: usize, now: Instant) -> Vec<Line<'static>> {
    let width = width.max(1);
    let _ = now;
    let mut lines: Vec<Line<'static>> = Vec::new();
    for msg in &app.messages {
        let mut header = vec![Span::styled(
            format!("{} {}", role_icon(&msg.role), msg.role),
            role_style(&msg.role),
        )];
        if !app.prefs.reduced {
            let progress = Anim::delayed(Motion::Enter, msg.delay)
                .progress(now.duration_since(msg.born), app.prefs);
            if progress < 1.0 {
                header.insert(0, Span::raw(" ".repeat(((1.0 - progress) * 2.0) as usize)));
            }
        }
        lines.push(Line::from(header));
        if msg.text.is_empty() {
            lines.push(Line::from(""));
        } else {
            for raw in msg.text.lines() {
                if raw.is_empty() {
                    lines.push(Line::from(""));
                    continue;
                }
                let heading = raw.starts_with("# ");
                lines.extend(wrap_spans(spans_for(raw, Color::Reset, heading), width));
            }
        }
        lines.push(Line::from(""));
    }
    if app.busy || !app.stream.is_empty() {
        let caret = if app.prefs.reduced
            || (now.duration_since(app.started).as_millis() / 530).is_multiple_of(2)
        {
            "▌"
        } else {
            " "
        };
        let label = if app.cancelling {
            "cancelando"
        } else {
            "assistant"
        };
        lines.push(Line::from(vec![Span::styled(
            format!("{} {label}", role_icon("assistant")),
            role_style("assistant"),
        )]));
        if app.stream.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("pensando{caret}"),
                Style::default().add_modifier(Modifier::DIM),
            )));
        } else {
            for raw in app.stream.lines() {
                lines.extend(wrap_text_line(raw, width.saturating_sub(1), Color::Reset));
            }
            if let Some(last) = lines.last_mut() {
                last.spans
                    .push(Span::styled(caret.to_string(), role_style("assistant")));
            }
        }
        lines.push(Line::from(""));
    }
    if lines.is_empty() {
        lines.push(Line::from(""));
    }
    lines
}

fn draw_chat(f: &mut Frame, app: &mut App, area: Rect, now: Instant) {
    if area.width < 3 || area.height < 3 {
        app.scroll_limit = 0;
        app.chat_page = 1;
        return;
    }
    let width = area.width.saturating_sub(2) as usize;
    let height = area.height.saturating_sub(2) as usize;
    let lines = transcript_lines(app, width, now);
    let total = lines.len();
    let limit = total.saturating_sub(height);
    app.scroll_limit = limit;
    app.chat_page = height.saturating_sub(1).max(1);
    let scroll = app.scroll.map(|s| s.min(limit));
    app.scroll = scroll;
    let start = scroll.unwrap_or(limit);
    let visible: Vec<Line> = lines.into_iter().skip(start).take(height.max(1)).collect();
    let title = if app.busy {
        "conversa — executando"
    } else if scroll.is_some() {
        "conversa — leitura (PgDn até o fim)"
    } else {
        "conversa"
    };
    let chat = Paragraph::new(visible).block(Block::default().borders(Borders::ALL).title(title));
    f.render_widget(chat, area);
}

fn draw_inspector(f: &mut Frame, app: &App, area: Rect) {
    let session = &app.session;
    let counts = &app.daemon_status;
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            "sessão",
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(format!("  id: {}", short(&session.id, 22))),
        Line::from(format!("  perfil: {}", session.profile)),
        Line::from(format!("  turnos: {}", session.turn_count)),
        Line::from(format!("  cwd: {}", short(&session.cwd, 26))),
        Line::from(""),
        Line::from(Span::styled(
            "execução",
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(format!(
            "  run: {} · {}",
            app.run_id.as_deref().unwrap_or("—"),
            if app.busy {
                if app.cancelling {
                    "cancelando"
                } else {
                    "ativa"
                }
            } else {
                "parada"
            }
        )),
        Line::from(format!(
            "  enviado: {}",
            app.uncertain_send
                .as_deref()
                .map(|id| format!("entrega incerta ({})", short(id, 18)))
                .unwrap_or_else(|| {
                    app.pending_send
                        .as_deref()
                        .map(|id| format!("pendente ({})", short(id, 18)))
                        .unwrap_or_else(|| "nada pendente".into())
                })
        )),
        Line::from(format!("  eventos até: {}", app.event_cursor)),
        Line::from(format!(
            "  modelo: {}",
            if app.model_label.is_empty() {
                "—".into()
            } else {
                app.model_label.clone()
            }
        )),
        Line::from(format!(
            "  rota: {}",
            if app.route_label.is_empty() {
                "—".into()
            } else {
                app.route_label.clone()
            }
        )),
        Line::from(format!(
            "  tokens: {} in / {} out",
            app.tokens_in, app.tokens_out
        )),
        Line::from(""),
        Line::from(Span::styled(
            "daemon",
            Style::default().add_modifier(Modifier::BOLD),
        )),
    ];
    if counts.is_null() {
        lines.push(Line::from("  (sem status)".to_string()));
    } else {
        lines.push(Line::from(format!(
            "  sessões: {}",
            counts["counts"]["sessions"]
        )));
        lines.push(Line::from(format!(
            "  ações: {}",
            counts["counts"]["actions"]
        )));
        lines.push(Line::from(format!("  jobs: {}", counts["counts"]["jobs"])));
        lines.push(Line::from(format!(
            "  provedores: {}",
            counts["providers"].as_array().map(|a| a.len()).unwrap_or(0)
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "pendências",
        Style::default().add_modifier(Modifier::BOLD),
    )));
    if app.approvals.is_empty() {
        lines.push(Line::from("  nenhuma".to_string()));
    } else {
        for a in app.approvals.iter().take(4) {
            lines.push(Line::from(format!("  ▲ {}", short(&a.summary, 24))));
        }
    }
    f.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("detalhes (Ctrl+I)"),
            )
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_hints(f: &mut Frame, app: &App, area: Rect, mode: LayoutMode) {
    let hint = if app.busy {
        "executando · Ctrl+C cancela · PgUp/PgDn só a conversa · Ctrl+Q sai".to_string()
    } else if app.disconnected {
        "desconectado · Ctrl+R reconecta · sem reenvio automático".to_string()
    } else {
        match mode {
            LayoutMode::Compact => {
                "Tab sessões · Ctrl+A aprovações · F1 ajuda · Ctrl+Q sair".to_string()
            }
            _ => "↑↓ sessões · PgUp/PgDn conversa · Ctrl+N nova · Ctrl+A aprovações · F1 ajuda · Ctrl+Q sair".to_string(),
        }
    };
    f.render_widget(
        Paragraph::new(hint).style(Style::default().add_modifier(Modifier::DIM)),
        area,
    );
}

fn draw_input(f: &mut Frame, app: &mut App, area: Rect) {
    let border_color = if app.disconnected {
        accent("erro")
    } else if app.busy {
        accent("aprovação")
    } else {
        Color::Reset
    };
    let title = if app.pending_send.is_some() {
        "mensagem · envio pendente (texto preservado)"
    } else if app.uncertain_send.is_some() {
        "mensagem · entrega incerta (Ctrl+R verifica)"
    } else {
        "mensagem · Enter envia · F1 ajuda"
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color))
        .title(title);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.input.is_empty() {
        let placeholder = if app.busy {
            "aguarde a resposta (texto novo fica para a próxima)"
        } else {
            "digite sua mensagem…"
        };
        f.render_widget(
            Paragraph::new(placeholder).style(Style::default().add_modifier(Modifier::DIM)),
            inner,
        );
        return;
    }
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let before = &app.input[..app.cursor];
    let cursor_width = UnicodeWidthStr::width(before);
    let offset = cursor_width.saturating_sub(width.saturating_sub(1));
    let (start, _) = grapheme_at_width(&app.input, offset);
    let mut spans: Vec<Span> = Vec::new();
    let selection = app.selected_range();
    for (index, grapheme) in app.input[start..].grapheme_indices(true) {
        let at = start + index;
        let style = if selection.map(|(s, e)| at >= s && at < e).unwrap_or(false) {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        spans.push(Span::styled(grapheme.to_string(), style));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), inner);
    let x =
        inner.x + (cursor_width.saturating_sub(offset) as u16).min(inner.width.saturating_sub(1));
    f.set_cursor_position((x, inner.y));
}

/// Byte offset of the first grapheme that keeps the visible width within `skip`.
fn grapheme_at_width(text: &str, skip: usize) -> (usize, usize) {
    let mut used = 0usize;
    for (index, grapheme) in text.grapheme_indices(true) {
        let width = UnicodeWidthStr::width(grapheme);
        if used + width > skip {
            return (index, used);
        }
        used += width;
    }
    (text.len(), used)
}

fn draw_approvals(f: &mut Frame, app: &mut App, area: Rect, now: Instant) {
    let rect = centered(area, 88, 76);
    app.approvals_rect = rect;
    let since = app.approvals_since.unwrap_or(now);
    let progress = Anim::new(Motion::Expand).progress(now.duration_since(since), app.prefs);
    f.render_widget(Clear, rect);
    let items: Vec<ListItem> = app
        .approvals
        .iter()
        .map(|a| {
            let own = a.session_id == app.session.id;
            ListItem::new(vec![
                Line::from(Span::styled(
                    format!("▲ {}", short(&a.summary, 60)),
                    Style::default(),
                )),
                Line::from(format!(
                    "  {}  [{}]  sessão {}{}",
                    a.id,
                    a.tool,
                    short(&a.session_id, 12),
                    if own { "" } else { "  (outra sessão)" }
                )),
            ])
        })
        .collect();
    let border = if progress < 1.0 && !app.prefs.reduced {
        BorderType::Double
    } else {
        BorderType::Plain
    };
    let selected = app.approvals.get(app.approval_sel);
    let state = match (&app.approval_confirm, selected) {
        (Some(id), Some(a)) if *id == a.id => format!(
            "Enter de novo CONFIRMA aprovar uma vez: {} ({} · sessão {})",
            short(&a.summary, 28),
            a.tool,
            short(&a.session_id, 12)
        ),
        _ => "↑↓ escolhe · Enter seleciona (não aprova) · d nega · Esc volta".to_string(),
    };
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(border)
                .title(format!("aprovações · {state}")),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("> ");
    let mut list_state = ratatui::widgets::ListState::default();
    list_state.select(Some(app.approval_sel));
    f.render_stateful_widget(list, rect, &mut list_state);
}

const HELP_LINES: &[&str] = &[
    "enviar e editar",
    "  Enter          enviar (bloqueado durante uma execução)",
    "  ← →            mover o cursor por grafema",
    "  Shift+← →      selecionar; Backspace/Delete apaga a seleção",
    "  Home/End       início/fim da linha",
    "  Ctrl+K/U       apagar até o fim/início",
    "  Esc            fechar sobreposições ou limpar seleção",
    "",
    "execução",
    "  Ctrl+C         cancela a execução ativa (não sai)",
    "  Ctrl+Q         sair",
    "  Ctrl+R         recarregar e verificar a última entrega",
    "  Ctrl+I         mostrar/ocultar o inspetor em telas largas",
    "  PgUp/PgDn      rolar somente a conversa (PgDn até o fim volta a seguir)",
    "  roda do mouse  rolar a conversa",
    "",
    "sessões e aprovações",
    "  Tab            alternar foco/sessões (telas estreitas)",
    "  ↑↓             escolher sessão; PgUp/PgDn conversa",
    "  Ctrl+N         nova sessão",
    "  Ctrl+A         aprovações: ↑↓ escolhe, Enter seleciona,",
    "                 Enter de novo aprova uma vez, d nega, Esc volta",
    "",
    "ajuda",
    "  F1 / Ctrl+/    esta ajuda, mesmo com rascunho",
    "  ?              esta ajuda quando o compositor está vazio",
    "  ↑↓ / PgUp/PgDn rolar esta ajuda; Esc fecha e devolve o foco",
    "",
    "movimento",
    "  Ctrl+M         ligar/desligar movimento (também KAI_REDUCED_MOTION)",
];

fn draw_help(f: &mut Frame, app: &mut App, area: Rect) {
    let rect = centered(area, 90, 88);
    f.render_widget(Clear, rect);
    let width = rect.width.saturating_sub(2).max(1) as usize;
    let visible_height = rect.height.saturating_sub(2).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    for line in HELP_LINES {
        if line.is_empty() {
            lines.push(Line::from(""));
            continue;
        }
        let header = !line.starts_with(' ');
        let mut spans = spans_for(line, Color::Reset, header);
        if header {
            for span in &mut spans {
                span.style = span.style.add_modifier(Modifier::BOLD);
            }
        }
        lines.extend(wrap_spans(spans, width));
    }
    let limit = lines.len().saturating_sub(visible_height);
    app.help_limit = limit;
    app.help_scroll = app.help_scroll.min(limit);
    let visible: Vec<Line> = lines
        .into_iter()
        .skip(app.help_scroll)
        .take(visible_height)
        .collect();
    let position = if limit == 0 {
        "F1 ou Esc fecha".to_string()
    } else {
        format!(
            "{}/{} · ↑↓/PgUp/PgDn rolam · Esc fecha e devolve o foco",
            app.help_scroll + 1,
            limit + 1
        )
    };
    let help = Paragraph::new(visible)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!("ajuda · {position}")),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(help, rect);
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

fn short(s: &str, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    let width = UnicodeWidthStr::width(s);
    if width <= n {
        s.to_string()
    } else {
        let mut out = String::new();
        let mut used = 0;
        for grapheme in s.graphemes(true) {
            let w = UnicodeWidthStr::width(grapheme);
            if used + w > n.saturating_sub(1) {
                break;
            }
            out.push_str(grapheme);
            used += w;
        }
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests;

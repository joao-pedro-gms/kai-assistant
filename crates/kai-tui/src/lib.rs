//! Terminal client: same daemon, same session — rich, animated, responsive.
//!
//! Motion comes from `kai-motion`: message entries
//! fade/slide in with stagger, approvals pulse for attention, streaming gets
//! a blinking caret, runs finish with a sparkle burst, errors shake, and a
//! shimmer bar tracks progress. Reduced motion collapses all of it.

use anyhow::Result;
use crossterm::event::{
    self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use kai_client::Client;
use kai_motion::{stagger, Anim, Motion, MotionPrefs};
use kai_protocol::{methods, ApprovalInfo, SessionInfo, TurnInfo};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use serde_json::{json, Value};
use std::io::{IsTerminal, Stdout};
use std::time::{Duration, Instant};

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

fn rgb(c: (u8, u8, u8)) -> Color {
    Color::Rgb(c.0, c.1, c.2)
}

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

/// Sparkle burst rendered right after a successful run; decays over the
/// Success duration and vanishes instantly under reduced motion.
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
                style = style.bg(Color::Rgb(30, 41, 59));
            }
            Span::styled(t, style)
        })
        .collect()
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

struct App {
    client: Client,
    session: SessionInfo,
    sessions: Vec<SessionInfo>,
    messages: Vec<Msg>,
    stream: String,
    input: String,
    approvals: Vec<ApprovalInfo>,
    approval_sel: usize,
    show_approvals: bool,
    approvals_since: Option<Instant>,
    show_help: bool,
    help_since: Option<Instant>,
    status: String,
    busy: bool,
    quit: bool,
    scroll: u16,
    focus: Focus,
    prefs: MotionPrefs,
    started: Instant,
    last_change: Instant,
    burst_at: Option<Instant>,
    shake_at: Option<Instant>,
    model_label: String,
    route_label: String,
    tokens_in: u64,
    tokens_out: u64,
    daemon_status: Value,
    sidebar_rect: Rect,
    approvals_rect: Rect,
    sessions_overlay: bool,
}

impl App {
    fn new(client: Client, session: Option<String>) -> Result<Self> {
        let sessions = list_sessions(&client)?;
        let session = match session.and_then(|id| sessions.iter().find(|s| s.id == id).cloned()) {
            Some(s) => s,
            None => match sessions.first().cloned() {
                Some(s) => s,
                None => create_session(&client, "tui")?,
            },
        };
        let now = Instant::now();
        let mut app = Self {
            client,
            session,
            sessions,
            messages: Vec::new(),
            stream: String::new(),
            input: String::new(),
            approvals: Vec::new(),
            approval_sel: 0,
            show_approvals: false,
            approvals_since: None,
            show_help: false,
            help_since: None,
            status: "pronto".into(),
            busy: false,
            quit: false,
            scroll: 0,
            focus: Focus::Chat,
            prefs: MotionPrefs::from_env(),
            started: now,
            last_change: now,
            burst_at: None,
            shake_at: None,
            model_label: String::new(),
            route_label: String::new(),
            tokens_in: 0,
            tokens_out: 0,
            daemon_status: Value::Null,
            sidebar_rect: Rect::default(),
            approvals_rect: Rect::default(),
            sessions_overlay: false,
        };
        let _ = app.client.subscribe(Some(&app.session.id), 0);
        app.reload();
        Ok(app)
    }

    fn push(&mut self, role: impl Into<String>, text: impl Into<String>) {
        let idx = self.messages.len();
        let mut m = Msg::new(role.into(), text.into());
        m.delay = stagger(idx % 8, 35, 210);
        self.messages.push(m);
        self.last_change = Instant::now();
    }

    fn reload(&mut self) {
        if let Ok(v) = self
            .client
            .call(methods::SESSION_GET, json!({"session_id": self.session.id}))
        {
            let turns: Vec<TurnInfo> =
                serde_json::from_value(v["turns"].clone()).unwrap_or_default();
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
            self.approvals =
                serde_json::from_value(v["pending_approvals"].clone()).unwrap_or_default();
        }
        if let Ok(v) = self.client.call(methods::STATUS, json!({})) {
            self.daemon_status = v;
        }
        self.sessions = list_sessions(&self.client).unwrap_or_default();
    }

    fn drain_events(&mut self) -> bool {
        let mut changed = false;
        while let Some(ev) = self.client.try_event() {
            changed = true;
            self.last_change = Instant::now();
            if ev.session_id != self.session.id {
                continue;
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
                    let p = ev
                        .payload
                        .get("provider")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    let m = ev
                        .payload
                        .get("model")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    self.model_label = format!("{p}:{m}");
                }
                "routing.decided" => {
                    let r = ev
                        .payload
                        .get("route")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    let s = ev
                        .payload
                        .get("source")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    let c = ev
                        .payload
                        .get("confidence")
                        .and_then(|t| t.as_f64())
                        .unwrap_or(0.0);
                    self.route_label = format!("rota {r} ({s} {c:.0}%)");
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
                    let s = ev
                        .payload
                        .get("summary")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    let v = ev
                        .payload
                        .get("verdict")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    self.push("ação", format!("{s} ({v})"));
                }
                "tool.result" => {
                    let out = ev
                        .payload
                        .get("output")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    let err = ev
                        .payload
                        .get("is_error")
                        .and_then(|t| t.as_bool())
                        .unwrap_or(false);
                    let short: String = out.chars().take(600).collect();
                    self.push(if err { "erro" } else { "resultado" }, short);
                }
                "approval.requested" => {
                    let summary = ev
                        .payload
                        .get("summary")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    self.push("aprovação", summary.to_string());
                    self.status = "aprovação pendente — Ctrl+A".into();
                    if !self.show_approvals {
                        self.show_approvals = true;
                        self.approvals_since = Some(Instant::now());
                    }
                    self.refresh_approvals();
                }
                "notice" => {
                    if let Some(m) = ev.payload.get("message").and_then(|t| t.as_str()) {
                        self.push("aviso", m.to_string());
                    }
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
                        let mut joined = std::mem::take(&mut self.stream);
                        joined.push_str(&text);
                        joined
                    };
                    if !final_text.trim().is_empty() {
                        // Widgets do modelo viram texto no terminal.
                        self.push("assistant", kai_widgets::to_plain(&final_text));
                    }
                    self.stream.clear();
                    self.busy = false;
                    self.burst_at = Some(Instant::now());
                    self.status = "pronto".into();
                    self.refresh_approvals();
                }
                "run.error" => {
                    let e = ev
                        .payload
                        .get("error")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    self.push("erro", e.to_string());
                    self.stream.clear();
                    self.busy = false;
                    self.shake_at = Some(Instant::now());
                    self.status = format!("erro: {e}");
                }
                "provider.fallback" => {
                    self.status = "fallback de provedor".into();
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
                        self.push(
                            "aviso",
                            format!("tokens: -{saved} ({before} -> {after}, headroom)"),
                        );
                    }
                }
                _ => {}
            }
        }
        changed
    }

    fn refresh_approvals(&mut self) {
        if let Ok(v) = self.client.call(
            methods::APPROVAL_LIST,
            json!({"session_id": self.session.id}),
        ) {
            self.approvals = serde_json::from_value(v).unwrap_or_default();
            if self.approval_sel >= self.approvals.len() {
                self.approval_sel = self.approvals.len().saturating_sub(1);
            }
        }
    }

    fn send(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.input.clear();
        self.push("você", text.clone());
        self.busy = true;
        self.stream.clear();
        self.status = "pensando…".into();
        match self.client.call(
            methods::SESSION_SEND,
            json!({"session_id": self.session.id, "prompt": text}),
        ) {
            Ok(_) => {}
            Err(e) => {
                self.push("erro", e.to_string());
                self.busy = false;
                self.shake_at = Some(Instant::now());
                self.status = "erro ao enviar".into();
            }
        }
    }

    fn decide(&mut self, approve: bool) {
        let Some(a) = self.approvals.get(self.approval_sel).cloned() else {
            return;
        };
        let decision = if approve { "approve" } else { "deny" };
        let res = self.client.call(
            methods::APPROVAL_DECIDE,
            json!({"approval_id": a.id, "decision": decision, "scope": "once"}),
        );
        match res {
            Ok(_) => {
                self.status = if approve {
                    "aprovado ✓".to_string()
                } else {
                    "negado".to_string()
                };
                if approve {
                    self.burst_at = Some(Instant::now());
                }
            }
            Err(e) => {
                self.status = format!("falhou: {e}");
                self.shake_at = Some(Instant::now());
            }
        }
        self.refresh_approvals();
        if self.approvals.is_empty() {
            self.show_approvals = false;
            self.approvals_since = None;
        }
    }

    fn new_session(&mut self) {
        match create_session(&self.client, "tui") {
            Ok(s) => {
                self.session = s;
                self.messages.clear();
                self.stream.clear();
                self.approvals.clear();
                self.busy = false;
                self.sessions_overlay = false;
                self.status = "nova sessão".into();
                self.burst_at = Some(Instant::now());
                self.reload();
            }
            Err(e) => self.status = format!("erro: {e}"),
        }
    }

    fn select_session(&mut self, delta: i32) {
        if self.sessions.is_empty() {
            return;
        }
        let cur = self
            .sessions
            .iter()
            .position(|s| s.id == self.session.id)
            .unwrap_or(0) as i32;
        let next = (cur + delta).rem_euclid(self.sessions.len() as i32) as usize;
        self.session = self.sessions[next].clone();
        self.messages.clear();
        self.stream.clear();
        self.busy = false;
        self.sessions_overlay = false;
        stagger_reset(self);
        self.reload();
    }

    fn select_session_at(&mut self, row: usize) {
        if let Some(s) = self.sessions.get(row).cloned() {
            self.session = s;
            self.messages.clear();
            self.stream.clear();
            self.busy = false;
            self.sessions_overlay = false;
            self.focus = Focus::Chat;
            self.reload();
        }
    }

    fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        if self.show_help && !matches!(code, KeyCode::Char('?') | KeyCode::Esc) {
            return;
        }
        if self.show_approvals && !self.approvals.is_empty() {
            match code {
                KeyCode::Up => self.approval_sel = self.approval_sel.saturating_sub(1),
                KeyCode::Down => {
                    self.approval_sel = (self.approval_sel + 1).min(self.approvals.len() - 1)
                }
                KeyCode::Enter | KeyCode::Char('y') => self.decide(true),
                KeyCode::Char('d') | KeyCode::Char('n') => self.decide(false),
                KeyCode::Esc | KeyCode::Char('a') => {
                    self.show_approvals = false;
                    self.approvals_since = None;
                }
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Char('?') if self.input.is_empty() => {
                self.show_help = !self.show_help;
                self.help_since = if self.show_help {
                    Some(Instant::now())
                } else {
                    None
                };
            }
            KeyCode::Esc => {
                if self.show_help {
                    self.show_help = false;
                    self.help_since = None;
                } else if self.sessions_overlay {
                    self.sessions_overlay = false;
                    self.focus = Focus::Chat;
                } else if !self.input.is_empty() {
                    self.input.clear();
                } else {
                    self.quit = true;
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
            KeyCode::Backspace => {
                self.input.pop();
            }
            KeyCode::Char(c) if mods.contains(KeyModifiers::CONTROL) => match c {
                'c' => self.quit = true,
                'n' => self.new_session(),
                'r' => {
                    self.reload();
                    self.status = "recarregado".into();
                }
                'a' => {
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
                'm' => {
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
                _ => {}
            },
            KeyCode::Char(c) => self.input.push(c),
            KeyCode::Up => {
                if self.focus == Focus::Sessions {
                    self.select_session(-1);
                } else {
                    self.scroll = self.scroll.saturating_add(1);
                }
            }
            KeyCode::Down => {
                if self.focus == Focus::Sessions {
                    self.select_session(1);
                } else {
                    self.scroll = self.scroll.saturating_sub(1);
                }
            }
            KeyCode::PageUp => self.scroll = self.scroll.saturating_add(5),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(5),
            _ => {}
        }
    }

    fn handle_mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        match kind {
            MouseEventKind::ScrollUp => self.scroll = self.scroll.saturating_add(3),
            MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_sub(3),
            MouseEventKind::Down(MouseButton::Left) => {
                let r = self.sidebar_rect;
                if r.width > 2
                    && r.height > 2
                    && col >= r.x
                    && col < r.x + r.width
                    && row > r.y
                    && row + 1 < r.y + r.height
                {
                    let idx = ((row - r.y - 1) / 2) as usize;
                    self.select_session_at(idx);
                }
                let a = self.approvals_rect;
                if self.show_approvals
                    && a.width > 2
                    && a.height > 2
                    && col >= a.x
                    && col < a.x + a.width
                    && row > a.y
                    && row + 1 < a.y + a.height
                {
                    let idx = ((row - a.y - 1) / 2) as usize;
                    if idx < self.approvals.len() {
                        self.approval_sel = idx;
                    }
                }
            }
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        if self.busy || self.show_approvals || self.show_help {
            return true;
        }
        let now = Instant::now();
        if now.duration_since(self.last_change) < Duration::from_millis(500) {
            return true;
        }
        self.burst_at
            .map(|t| now.duration_since(t) < Motion::Success.duration())
            .unwrap_or(false)
            || self
                .shake_at
                .map(|t| now.duration_since(t) < Motion::Error.duration())
                .unwrap_or(false)
    }
}

fn stagger_reset(_app: &mut App) {}

fn list_sessions(c: &Client) -> Result<Vec<SessionInfo>> {
    let v = c.call(methods::SESSION_LIST, json!({}))?;
    Ok(serde_json::from_value(v)?)
}

fn create_session(c: &Client, title: &str) -> Result<SessionInfo> {
    let v = c.call(methods::SESSION_CREATE, json!({"title": title}))?;
    Ok(serde_json::from_value(v)?)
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

fn run_app(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    client: Client,
    session: Option<String>,
) -> Result<()> {
    let mut app = App::new(client, session)?;
    loop {
        if app.quit {
            break;
        }
        app.drain_events();
        terminal.draw(|f| draw(f, &mut app))?;
        let timeout = if app.animating() {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(120)
        };
        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    app.handle_key(k.code, k.modifiers)
                }
                Event::Mouse(m) => app.handle_mouse(m.kind, m.column, m.row),
                _ => {}
            }
        }
    }
    Ok(())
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
    draw_sessions(f, app, body[0], elapsed, mode);
    draw_chat(f, app, body[1], now, mode);
    if mode == LayoutMode::Wide {
        if let Some(r) = body.get(2) {
            draw_inspector(f, app, *r);
        }
    }
    draw_input(f, app, rows[3], elapsed);
    draw_hints(f, app, rows[2], mode);

    if app.sessions_overlay && mode == LayoutMode::Compact {
        let w = area.width.min(28);
        let rect = Rect {
            x: area.x,
            y: rows[1].y,
            width: w,
            height: rows[1].height,
        };
        f.render_widget(Clear, rect);
        app.sidebar_rect = rect;
        draw_sessions(f, app, rect, elapsed, mode);
    }
    if app.show_approvals && !app.approvals.is_empty() {
        draw_approvals(f, app, area, now);
    }
    if app.show_help {
        draw_help(f, app, area, now);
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
    let spin = if app.busy {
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
    let mut left = format!(
        "{spin}{} · {}  |  {}  |  {}",
        app.session.title,
        if app.busy { "ocupado" } else { "pronto" },
        pending,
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
            "{spin}{}  |  {} sessões  |  {}",
            short(&app.session.title, 18),
            app.sessions.len(),
            app.status
        );
    }
    let style = if app
        .shake_at
        .map(|t| t.elapsed() < Motion::Error.duration())
        .unwrap_or(false)
        && !app.prefs.reduced
    {
        Style::default().fg(Color::Red)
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

fn draw_sessions(f: &mut Frame, app: &App, area: Rect, elapsed: Duration, mode: LayoutMode) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let moving = if app.prefs.reduced {
        "▶"
    } else {
        SPINNER[((elapsed.as_millis() / 160) as usize) % SPINNER.len()]
    };
    let items: Vec<ListItem> = app
        .sessions
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let active = s.id == app.session.id;
            let marker = if active { moving } else { " " };
            let style = if active {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let pulse = if app.busy && active && !app.prefs.reduced {
                let p = kai_motion::pulse(elapsed, Motion::Attention.duration(), app.prefs);
                Style::default().fg(lerp_color((8, 47, 73), (251, 191, 36), p))
            } else {
                style
            };
            let _ = i;
            ListItem::new(vec![
                Line::from(Span::styled(
                    format!("{marker} {}", short(&s.title, 20)),
                    style,
                )),
                Line::from(Span::styled(format!("   {} turns", s.turn_count), pulse)),
            ])
        })
        .collect();
    let title = if mode == LayoutMode::Compact {
        "sessões (Tab)"
    } else {
        "sessões (↑↓/Tab)"
    };
    let list = List::new(items).block(Block::default().borders(Borders::ALL).title(title));
    f.render_widget(list, area);
}

fn draw_chat(f: &mut Frame, app: &mut App, area: Rect, now: Instant, _mode: LayoutMode) {
    // Error shake: shift the whole transcript for a few frames.
    let mut rect = area;
    if let Some(t) = app.shake_at {
        let off = kai_motion::shake(now.duration_since(t), Motion::Error.duration(), app.prefs);
        let shift = (off * 2.0).round() as i32;
        if shift > 0 {
            rect.x = rect.x.saturating_add(shift as u16);
            rect.width = rect.width.saturating_sub(shift as u16);
        } else if shift < 0 {
            rect.x = rect.x.saturating_sub((-shift) as u16);
            rect.width = rect
                .width
                .saturating_add((-shift) as u16)
                .min(area.x.saturating_add(area.width).saturating_sub(rect.x));
        }
    }

    let mut lines: Vec<Line> = Vec::new();
    for msg in &app.messages {
        let progress = Anim::delayed(Motion::Enter, msg.delay)
            .progress(now.duration_since(msg.born), app.prefs);
        let indent = if app.prefs.reduced {
            0
        } else {
            ((1.0 - progress) * 3.0) as usize
        };
        let pad = " ".repeat(indent);
        let target = role_color(&msg.role);
        let fade = lerp_color((71, 85, 105), target, progress);
        let body_fg = lerp_color((100, 116, 139), (226, 232, 240), progress);
        lines.push(Line::from(vec![
            Span::raw(pad.clone()),
            Span::styled(
                format!("{} {}", role_icon(&msg.role), msg.role),
                Style::default().fg(fade).add_modifier(Modifier::BOLD),
            ),
        ]));
        for raw_line in msg.text.lines() {
            let heading = raw_line.starts_with("# ");
            let mut spans = vec![Span::raw(pad.clone())];
            spans.extend(spans_for(raw_line, body_fg, heading));
            lines.push(Line::from(spans));
        }
        if msg.text.is_empty() {
            lines.push(Line::from(pad));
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
        lines.push(Line::from(vec![Span::styled(
            format!("{} assistant", role_icon("assistant")),
            Style::default()
                .fg(rgb(role_color("assistant")))
                .add_modifier(Modifier::BOLD),
        )]));
        if app.stream.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("pensando{caret}"),
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for raw_line in app.stream.lines() {
                lines.push(Line::from(spans_for(
                    raw_line,
                    Color::Rgb(226, 232, 240),
                    false,
                )));
            }
            let last_len = lines.len() - 1;
            lines[last_len].spans.push(Span::styled(
                caret.to_string(),
                Style::default().fg(Color::Cyan),
            ));
        }
        lines.push(Line::from(""));
    }

    let height = rect.height.saturating_sub(2) as usize;
    let skip_back = height.saturating_sub(1).saturating_add(app.scroll as usize);
    let start = lines.len().saturating_sub(skip_back);
    let visible: Vec<Line> = lines.into_iter().skip(start).take(height.max(1)).collect();
    let title = if app.busy {
        "conversa — executando"
    } else {
        "conversa"
    };
    let chat = Paragraph::new(visible)
        .block(Block::default().borders(Borders::ALL).title(title))
        .wrap(Wrap { trim: false });
    f.render_widget(chat, rect);
}

fn draw_inspector(f: &mut Frame, app: &App, area: Rect) {
    let s = &app.session;
    let counts = &app.daemon_status;
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            "sessão",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(format!("  id: {}", short(&s.id, 22))),
        Line::from(format!("  perfil: {}", s.profile)),
        Line::from(format!("  turns: {}", s.turn_count)),
        Line::from(format!("  cwd: {}", short(&s.cwd, 26))),
        Line::from(""),
        Line::from(Span::styled(
            "execução",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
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
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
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
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )));
    if app.approvals.is_empty() {
        lines.push(Line::from("  nenhuma".to_string()));
    } else {
        for a in app.approvals.iter().take(6) {
            lines.push(Line::from(format!("  ▲ {}", short(&a.summary, 24))));
        }
    }
    let block = Block::default().borders(Borders::ALL).title("detalhes");
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_hints(f: &mut Frame, app: &App, area: Rect, mode: LayoutMode) {
    let mut hint = if app.busy {
        format_dialog_shimmer(area.width as usize, app)
    } else {
        String::new()
    };
    if hint.is_empty() {
        hint = match mode {
            LayoutMode::Compact => "Tab sessões • Ctrl+A aprovações • ? ajuda".to_string(),
            _ => "↑↓ sessões • Ctrl+N nova • Ctrl+A aprovações • ? ajuda • Ctrl+M movimento"
                .to_string(),
        };
    }
    let _ = mode;
    f.render_widget(
        Paragraph::new(hint).style(Style::default().fg(Color::DarkGray)),
        area,
    );
}

fn format_dialog_shimmer(width: usize, app: &App) -> String {
    if !app.busy || width < 24 {
        return String::new();
    }
    let elapsed = app.started.elapsed();
    if app.prefs.reduced {
        return "executando…".to_string();
    }
    let bar_w = (width / 3).min(28);
    format!("executando {} ", shimmer_bar(bar_w, elapsed, app.prefs))
}

fn draw_input(f: &mut Frame, app: &mut App, area: Rect, elapsed: Duration) {
    let border_color = if app.busy {
        let p = kai_motion::pulse(elapsed, Motion::Attention.duration(), app.prefs);
        lerp_color((234, 179, 8), (250, 204, 21), p)
    } else {
        Color::Cyan
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color))
        .title("mensagem (Enter envia • ? ajuda • Ctrl+A aprovações)");
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.input.is_empty() {
        let placeholder = if app.busy {
            "aguarde a resposta…"
        } else {
            "digite sua mensagem…"
        };
        f.render_widget(
            Paragraph::new(placeholder).style(Style::default().fg(Color::DarkGray)),
            inner,
        );
    } else if inner.width > 0 && inner.height > 0 {
        f.render_widget(
            Paragraph::new(app.input.as_str()).wrap(Wrap { trim: false }),
            inner,
        );
        let x = inner.x + (app.input.chars().count() as u16).min(inner.width.saturating_sub(1));
        f.set_cursor_position((x, inner.y));
    }
}

fn draw_approvals(f: &mut Frame, app: &mut App, area: Rect, now: Instant) {
    let rect = centered(area, 78, 62);
    app.approvals_rect = rect;
    let since = app.approvals_since.unwrap_or(now);
    let p = Anim::new(Motion::Expand).progress(now.duration_since(since), app.prefs);
    let pulse = kai_motion::pulse(
        now.duration_since(since),
        Motion::Attention.duration(),
        app.prefs,
    );
    let border = if p < 1.0 && !app.prefs.reduced {
        BorderType::Double
    } else {
        BorderType::Plain
    };
    let pad: String = " ".repeat(((1.0 - p) * 6.0) as usize);
    f.render_widget(Clear, rect);
    let items: Vec<ListItem> = app
        .approvals
        .iter()
        .map(|a| {
            ListItem::new(vec![
                Line::from(Span::styled(
                    format!("▲ {}", short(&a.summary, 64)),
                    Style::default(),
                )),
                Line::from(format!("  {}  [{}]", a.id, a.tool)),
            ])
        })
        .collect();
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(border)
                .border_style(Style::default().fg(lerp_color((113, 63, 18), (250, 204, 21), pulse)))
                .title(format!("{pad}aprovações — Enter aprova, d nega, Esc fecha")),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    let mut state = ratatui::widgets::ListState::default();
    state.select(Some(app.approval_sel));
    f.render_stateful_widget(list, rect, &mut state);
}

fn draw_help(f: &mut Frame, app: &App, area: Rect, now: Instant) {
    let rect = centered(area, 62, 58);
    let since = app.help_since.unwrap_or(now);
    let p = Anim::new(Motion::FadeThrough).progress(now.duration_since(since), app.prefs);
    let pad: String = " ".repeat(((1.0 - p) * 4.0) as usize);
    f.render_widget(Clear, rect);
    let text = vec![
        Line::from(Span::styled(
            "atalhos",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from("  Enter        enviar mensagem"),
        Line::from("  ↑↓ / PgUp/Dn sessões (Tab) ou rolar a conversa"),
        Line::from("  Tab          alternar foco / sessões (telas estreitas)"),
        Line::from("  Ctrl+A       aprovações   •   Enter aprova, d nega"),
        Line::from("  Ctrl+N       nova sessão  •   Ctrl+R recarregar"),
        Line::from("  Ctrl+M       ligar/desligar movimento"),
        Line::from("  roda do mouse rolar  •  clique escolhe sessão/aprovação"),
        Line::from("  ?            esta ajuda    •   Esc voltar/sair"),
        Line::from(""),
        Line::from(format!(
            "  movimento: {}",
            if app.prefs.reduced {
                "reduzido"
            } else {
                "completo"
            }
        )),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(if p < 1.0 && !app.prefs.reduced {
            BorderType::Double
        } else {
            BorderType::Plain
        })
        .title(format!("{pad}ajuda — ? ou Esc fecha"));
    f.render_widget(
        Paragraph::new(text).block(block).wrap(Wrap { trim: false }),
        rect,
    );
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let v = Layout::default()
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
        .split(v[1])[1]
}

fn short(s: &str, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_breakpoints_by_width() {
        assert_eq!(layout_for(40, 24), LayoutMode::Compact);
        assert_eq!(layout_for(63, 24), LayoutMode::Compact);
        assert_eq!(layout_for(64, 24), LayoutMode::Standard);
        assert_eq!(layout_for(120, 40), LayoutMode::Standard);
        assert_eq!(layout_for(148, 40), LayoutMode::Wide);
        assert_eq!(layout_for(220, 50), LayoutMode::Wide);
    }

    #[test]
    fn spinner_and_shimmer_respect_reduced_motion() {
        let t = Duration::from_millis(320);
        assert_eq!(spinner_frame(t, MotionPrefs::reduced()), "●");
        assert_ne!(spinner_frame(t, MotionPrefs::full()), "●");
        let bar = shimmer_bar(20, t, MotionPrefs::full());
        assert_eq!(bar.chars().count(), 20);
        assert!(bar.contains('█'));
        assert_eq!(shimmer_bar(20, t, MotionPrefs::reduced()), "─".repeat(20));
        assert_eq!(shimmer_bar(0, t, MotionPrefs::full()), "");
    }

    #[test]
    fn burst_decays_and_respects_reduced_motion() {
        let full = MotionPrefs::full();
        assert!(!burst_sparkles(Duration::ZERO, full).is_empty());
        assert_eq!(burst_sparkles(Motion::Success.duration(), full), "");
        assert_eq!(burst_sparkles(Duration::ZERO, MotionPrefs::reduced()), "");
    }

    #[test]
    fn markdown_lite_parsing() {
        let spans = parse_inline("rode **cargo test** e `kai run` *agora*");
        let joined: String = spans.iter().map(|(t, _, _, _)| t.as_str()).collect();
        assert_eq!(joined, "rode cargo test e kai run agora");
        assert!(spans.iter().any(|(_, b, _, _)| *b));
        assert!(spans.iter().any(|(_, _, _, c)| *c));
        assert!(spans.iter().any(|(_, _, i, _)| *i));
        let plain = parse_inline("texto puro");
        assert_eq!(plain, vec![("texto puro".to_string(), false, false, false)]);
    }

    #[test]
    fn role_icons_and_colors_cover_the_vocabulary() {
        for role in [
            "user",
            "assistant",
            "ação",
            "resultado",
            "erro",
            "aprovação",
            "aviso",
        ] {
            assert!(!role_icon(role).is_empty(), "{role}");
            let _ = role_color(role);
        }
        assert_eq!(display_role("user"), "você");
        assert_eq!(display_role("assistant"), "assistant");
    }

    #[test]
    fn color_lerp_endpoints() {
        assert_eq!(
            lerp_color((0, 0, 0), (255, 255, 255), 0.0),
            Color::Rgb(0, 0, 0)
        );
        assert_eq!(
            lerp_color((0, 0, 0), (255, 255, 255), 1.0),
            Color::Rgb(255, 255, 255)
        );
        assert_eq!(
            lerp_color((0, 0, 0), (100, 50, 0), 0.5),
            Color::Rgb(50, 25, 0)
        );
    }

    struct MockDaemon {
        dir: std::path::PathBuf,
        sock: std::path::PathBuf,
        calls: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
        event_tx: std::sync::mpsc::Sender<kai_protocol::EventEnvelope>,
    }

    impl MockDaemon {
        fn start(turns: Vec<TurnInfo>, approvals: Vec<ApprovalInfo>) -> Self {
            use std::io::BufReader;
            use std::os::unix::net::UnixListener;
            use std::sync::atomic::{AtomicU64, Ordering};
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("kai-tui-test-{}-{id}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let sock = dir.join("daemon.sock");
            let _ = std::fs::remove_file(&sock);
            let listener = UnixListener::bind(&sock).unwrap();

            let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let calls2 = calls.clone();
            let (event_tx, event_rx) = std::sync::mpsc::channel::<kai_protocol::EventEnvelope>();

            let sessions = vec![
                SessionInfo {
                    id: "s1".into(),
                    title: "sessão alpha com título bem longo".into(),
                    cwd: "/tmp/workspace/projeto".into(),
                    profile: "interactive".into(),
                    turn_count: turns.len() as i64,
                    ..Default::default()
                },
                SessionInfo {
                    id: "s2".into(),
                    title: "sessão beta".into(),
                    cwd: "/tmp".into(),
                    profile: "interactive".into(),
                    turn_count: 1,
                    ..Default::default()
                },
            ];

            std::thread::spawn(move || {
                if let Ok((stream, _)) = listener.accept() {
                    let write_stream = stream.try_clone().unwrap();
                    let writer = std::sync::Arc::new(std::sync::Mutex::new(write_stream));
                    let writer_ev = writer.clone();
                    std::thread::spawn(move || {
                        while let Ok(ev) = event_rx.recv() {
                            let frame = kai_protocol::Frame::notification(
                                "event",
                                serde_json::to_value(ev).unwrap(),
                            );
                            let mut w = writer_ev.lock().unwrap();
                            if kai_protocol::write_frame(&mut *w, &frame).is_err() {
                                break;
                            }
                        }
                    });
                    let mut reader = BufReader::new(stream);
                    while let Ok(Some(kai_protocol::Frame::Request(req))) =
                        kai_protocol::read_frame(&mut reader)
                    {
                        calls2
                            .lock()
                            .unwrap()
                            .push((req.method.clone(), req.params.clone()));
                        let res = match req.method.as_str() {
                            methods::SESSION_LIST => serde_json::to_value(&sessions).unwrap(),
                            methods::SESSION_CREATE => json!(sessions[0]),
                            methods::EVENTS_SUBSCRIBE => json!({"backlog": [], "last_seq": 0}),
                            methods::SESSION_GET => json!({
                                "session": sessions[0],
                                "turns": turns,
                                "pending_approvals": approvals,
                                "recent_actions": []
                            }),
                            methods::STATUS => json!({
                                "counts": {"sessions": 2, "actions": 5, "jobs": 1},
                                "providers": [{"name": "mock"}]
                            }),
                            methods::APPROVAL_LIST => serde_json::to_value(&approvals).unwrap(),
                            methods::APPROVAL_DECIDE => json!({"ok": true}),
                            methods::SESSION_SEND => json!({"run_id": "r1"}),
                            _ => json!({"ok": true}),
                        };
                        let resp =
                            kai_protocol::Frame::Response(kai_protocol::Response::ok(req.id, res));
                        let mut w = writer.lock().unwrap();
                        if kai_protocol::write_frame(&mut *w, &resp).is_err() {
                            break;
                        }
                    }
                }
            });

            Self {
                dir,
                sock,
                calls,
                event_tx,
            }
        }
    }

    impl Drop for MockDaemon {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn reload_converts_assistant_widgets_to_plain_text() {
        let turns = vec![
            TurnInfo {
                role: "user".into(),
                content: "mostre métricas".into(),
                created_at: "2026-01-01".into(),
            },
            TurnInfo {
                role: "assistant".into(),
                content: "Veja:\n```kai-widget\n{\"type\":\"metric\",\"label\":\"CPU\",\"value\":42}\n```\nPronto."
                    .into(),
                created_at: "2026-01-01".into(),
            },
        ];
        let daemon = MockDaemon::start(turns, vec![]);
        let client = Client::connect(&daemon.sock).unwrap();
        let app = App::new(client, None).unwrap();
        assert_eq!(app.messages.len(), 2);
        assert!(!app.messages[1].text.contains("```kai-widget"));
        assert!(app.messages[1].text.contains("CPU"));
        assert!(app.messages[1].text.contains("42"));
    }

    #[test]
    fn draw_status_shows_burst_sparkles_right_after_run_finished() {
        let daemon = MockDaemon::start(vec![], vec![]);
        let client = Client::connect(&daemon.sock).unwrap();
        let mut app = App::new(client, None).unwrap();
        app.prefs = MotionPrefs::full();
        app.started = Instant::now() - Duration::from_secs(5);
        app.burst_at = Some(Instant::now());

        let backend = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let text = buffer_text(terminal.backend().buffer());
        let first_line = text.lines().next().unwrap_or("");
        assert!(
            first_line.contains('✦'),
            "esperava brilho de conclusão na barra de status, obteve: {first_line}"
        );
    }

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        buffer_text(terminal.backend().buffer())
    }

    #[test]
    fn test_backend_renders_compact_standard_and_wide_layouts() {
        let turns = vec![
            TurnInfo {
                role: "user".into(),
                content: "olá **kAI**".into(),
                created_at: "2026-01-01".into(),
            },
            TurnInfo {
                role: "assistant".into(),
                content: "Tudo pronto com `cargo test`.".into(),
                created_at: "2026-01-01".into(),
            },
        ];
        let daemon = MockDaemon::start(turns, vec![]);
        let client = Client::connect(&daemon.sock).unwrap();
        let mut app = App::new(client, None).unwrap();
        app.model_label = "mock:test".into();
        app.route_label = "rota default (regra 100%)".into();
        app.tokens_in = 12;
        app.tokens_out = 34;

        // Compact 50x20: sem sidebar visível, sem inspector.
        let compact = render(&mut app, 50, 20);
        assert!(compact.contains("kAI"));
        assert!(compact.contains("conversa"));
        assert!(!compact.contains("detalhes"));
        assert!(!compact.contains("sessões (↑↓/Tab)"));

        // Standard 100x30: sidebar + conversa, sem inspector.
        let standard = render(&mut app, 100, 30);
        assert!(standard.contains("sessões (↑↓/Tab)"));
        assert!(standard.contains("conversa"));
        assert!(!standard.contains("detalhes"));

        // Wide 160x40: sidebar + conversa + inspector ("detalhes").
        let wide = render(&mut app, 160, 40);
        assert!(wide.contains("sessões (↑↓/Tab)"));
        assert!(wide.contains("conversa"));
        assert!(wide.contains("detalhes"));
        assert!(wide.contains("mock:test"));
        assert!(wide.contains("12 in / 34 out"));
    }

    #[test]
    fn test_backend_streaming_caret_and_input_cursor() {
        let daemon = MockDaemon::start(vec![], vec![]);
        let client = Client::connect(&daemon.sock).unwrap();
        let mut app = App::new(client, None).unwrap();
        app.prefs = MotionPrefs::reduced();
        app.busy = true;
        app.stream = "resposta em curso".into();
        app.input = "próxima".into();

        let backend = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("conversa — executando"));
        assert!(text.contains("resposta em curso▌"));
        assert!(text.contains("executando…"));
        let cursor = terminal.get_cursor_position().unwrap();
        assert_eq!(cursor.y, 28);
        assert_eq!(cursor.x, 8); // border (1) + "próxima" (7 chars)
    }

    #[test]
    fn test_backend_approvals_modal_and_interactions() {
        let approvals = vec![
            ApprovalInfo {
                id: "ap1".into(),
                action_id: "ac1".into(),
                session_id: "s1".into(),
                tool: "shell.exec".into(),
                summary: "rodar ls -la".into(),
                state: "pending".into(),
                created_at: "2026-01-01".into(),
                decided_by: String::new(),
            },
            ApprovalInfo {
                id: "ap2".into(),
                action_id: "ac2".into(),
                session_id: "s1".into(),
                tool: "fs.write".into(),
                summary: "gravar arquivo.txt".into(),
                state: "pending".into(),
                created_at: "2026-01-01".into(),
                decided_by: String::new(),
            },
        ];
        let daemon = MockDaemon::start(vec![], approvals);
        let client = Client::connect(&daemon.sock).unwrap();
        let mut app = App::new(client, None).unwrap();

        app.handle_key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert!(app.show_approvals);
        let out = render(&mut app, 100, 30);
        assert!(out.contains("aprovações — Enter aprova, d nega, Esc fecha"));
        assert!(out.contains("rodar ls -la"));
        assert!(out.contains("gravar arquivo.txt"));

        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.approval_sel, 1);
        app.handle_key(KeyCode::Char('d'), KeyModifiers::NONE);
        assert!(daemon.calls.lock().unwrap().iter().any(|(m, p)| {
            m == methods::APPROVAL_DECIDE && p["approval_id"] == "ap2" && p["decision"] == "deny"
        }));

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.show_approvals);
    }

    #[test]
    fn test_backend_help_modal_and_compact_sessions_overlay() {
        let daemon = MockDaemon::start(vec![], vec![]);
        let client = Client::connect(&daemon.sock).unwrap();
        let mut app = App::new(client, None).unwrap();

        app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
        assert!(app.show_help);
        let help_out = render(&mut app, 100, 30);
        assert!(help_out.contains("ajuda — ? ou Esc fecha"));
        assert!(help_out.contains("enviar mensagem"));

        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.show_help);

        // Compact mode: Tab abre overlay de sessões e ↑↓ alterna sessão.
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert!(app.sessions_overlay);
        let overlay = render(&mut app, 50, 20);
        assert!(overlay.contains("sessões (Tab)"));
        assert!(overlay.contains("sessão beta"));

        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.session.id, "s2");
        assert!(!app.sessions_overlay);
    }

    #[test]
    fn test_backend_error_shake_widget_event_and_narrow_edges() {
        let daemon = MockDaemon::start(vec![], vec![]);
        let client = Client::connect(&daemon.sock).unwrap();
        let mut app = App::new(client, None).unwrap();
        app.prefs = MotionPrefs::full();

        daemon
            .event_tx
            .send(kai_protocol::EventEnvelope::new(
                1,
                "s1",
                "run.finished",
                json!({
                    "text": "Pronto:\n```kai-widget\n{\"type\":\"metric\",\"label\":\"Latência\",\"value\":\"12ms\"}\n```"
                }),
                "2026-01-01",
            ))
            .unwrap();
        daemon
            .event_tx
            .send(kai_protocol::EventEnvelope::new(
                2,
                "s1",
                "run.error",
                json!({"error": "falha simulada"}),
                "2026-01-01",
            ))
            .unwrap();
        for _ in 0..50 {
            app.drain_events();
            if app.shake_at.is_some() && app.messages.len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.messages.iter().any(|m| m.text.contains("Latência")));
        assert!(app
            .messages
            .iter()
            .all(|m| !m.text.contains("```kai-widget")));
        assert!(app.shake_at.is_some());

        // Narrow edge 20x10 and extreme tiny 2x4 must render without panic.
        let narrow = render(&mut app, 20, 10);
        assert!(narrow.contains("kAI"));
        app.input = "abc".into();
        let _ = render(&mut app, 2, 4);
    }

    #[test]
    fn mouse_sidebar_click_respects_border_offset_and_short_handles_zero() {
        assert_eq!(short("olá mundo", 0), "");
        assert_eq!(short("olá", 3), "olá");
        assert_eq!(short("ação longa", 4), "açã…");

        let daemon = MockDaemon::start(vec![], vec![]);
        let client = Client::connect(&daemon.sock).unwrap();
        let mut app = App::new(client, None).unwrap();
        let _ = render(&mut app, 100, 30);
        let r = app.sidebar_rect;
        // Row r.y is top border (ignored); r.y + 1..=2 is session 0; r.y + 3 is session 1.
        app.handle_mouse(MouseEventKind::Down(MouseButton::Left), r.x + 2, r.y + 3);
        assert_eq!(app.session.id, "s2");
        app.handle_mouse(MouseEventKind::ScrollUp, r.x + 2, r.y + 2);
        assert_eq!(app.scroll, 3);
    }
}

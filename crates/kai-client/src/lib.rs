//! Blocking IPC client used by the CLI, TUI and the MCP bridge.
//!
//! One reader thread demultiplexes responses (by request id) from server
//! notifications (session events), so callers can block on a request while
//! events keep arriving.

use anyhow::{anyhow, Result};
use kai_protocol::{methods, read_frame, write_frame, EventEnvelope, Frame, Request, Response};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Client {
    writer: Mutex<UnixStream>,
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, Sender<Response>>>>,
    events: Arc<Mutex<Receiver<EventEnvelope>>>,
    pub client_id: String,
}

impl Client {
    pub fn connect(path: &std::path::Path) -> Result<Self> {
        let stream = UnixStream::connect(path)?;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        let read_half = stream.try_clone()?;
        let pending: Arc<Mutex<HashMap<u64, Sender<Response>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (ev_tx, ev_rx) = channel();
        let pending2 = pending.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(read_half);
            loop {
                match read_frame(&mut reader) {
                    Ok(Some(Frame::Response(resp))) => {
                        if let Some(tx) = pending2.lock().unwrap().remove(&resp.id) {
                            let _ = tx.send(resp);
                        }
                    }
                    Ok(Some(Frame::Notification(n))) => {
                        if n.method == "event" {
                            if let Ok(env) = serde_json::from_value::<EventEnvelope>(n.params) {
                                let _ = ev_tx.send(env);
                            }
                        }
                    }
                    Ok(Some(Frame::Request(_))) => {}
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            writer: Mutex::new(stream),
            next_id: AtomicU64::new(1),
            pending,
            events: Arc::new(Mutex::new(ev_rx)),
            client_id: format!("client:{}:{}", std::process::id(), uuid_like()),
        })
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        {
            let mut w = self.writer.lock().unwrap();
            write_frame(&mut *w, &Frame::Request(Request::new(id, method, params)))?;
        }
        let resp = rx
            .recv_timeout(Duration::from_secs(600))
            .map_err(|_| anyhow!("daemon did not answer {method}"))?;
        match (resp.result, resp.error) {
            (Some(v), _) => Ok(v),
            (None, Some(e)) => Err(anyhow!("{} ({})", e.message, e.code)),
            _ => Err(anyhow!("empty response for {method}")),
        }
    }

    /// Blocking event receive. The client owns a single event queue; one
    /// consumer per client is the supported shape (CLI, TUI or the MCP bridge).
    pub fn next_event(&self, timeout: Duration) -> Option<EventEnvelope> {
        self.events.lock().unwrap().recv_timeout(timeout).ok()
    }

    /// Non-blocking event receive, for UI ticks.
    pub fn try_event(&self) -> Option<EventEnvelope> {
        self.events.lock().unwrap().try_recv().ok()
    }

    pub fn subscribe(&self, session_id: Option<&str>, after: i64) -> Result<Vec<EventEnvelope>> {
        let params = json!({ "session_id": session_id, "after": after });
        let v = self.call(methods::EVENTS_SUBSCRIBE, params)?;
        let backlog: Vec<EventEnvelope> =
            serde_json::from_value(v.get("backlog").cloned().unwrap_or(json!([])))?;
        Ok(backlog)
    }

    pub fn status(&self) -> Result<Value> {
        self.call(methods::STATUS, json!({}))
    }
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{n:x}")
}

/// Filesystem locations shared by the daemon, CLI and TUI.
pub mod paths {
    use std::path::PathBuf;

    pub fn home() -> PathBuf {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
    }

    pub fn config_dir() -> PathBuf {
        if let Some(v) = std::env::var_os("KAI_CONFIG_DIR") {
            return PathBuf::from(v);
        }
        xdg_config_home().join("kai")
    }

    /// Base XDG config directory (`$XDG_CONFIG_HOME` or `~/.config`).
    pub fn xdg_config_home() -> PathBuf {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".config"))
    }

    /// Global Agent Skills directory (Claude Code, Codex, skills.sh and
    /// OpenCode's `~/.agents/skills` convention).
    pub fn agents_skills_dir() -> PathBuf {
        home().join(".agents").join("skills")
    }

    /// OpenCode's global Agent Skills directory.
    pub fn opencode_skills_dir() -> PathBuf {
        xdg_config_home().join("opencode").join("skills")
    }

    /// Claude Code's global Agent Skills directory.
    pub fn claude_skills_dir() -> PathBuf {
        home().join(".claude").join("skills")
    }

    pub fn data_dir() -> PathBuf {
        if let Some(v) = std::env::var_os("KAI_DATA_DIR") {
            return PathBuf::from(v);
        }
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".local/share"))
            .join("kai")
    }

    pub fn config_path() -> PathBuf {
        if let Some(v) = std::env::var_os("KAI_CONFIG") {
            return PathBuf::from(v);
        }
        config_dir().join("config.yaml")
    }

    pub fn db_path() -> PathBuf {
        data_dir().join("kai.db")
    }

    pub fn runtime_dir() -> PathBuf {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join(format!("kai-runtime-{}", uid())));
        base.join("kai")
    }

    pub fn socket_path() -> PathBuf {
        runtime_dir().join("daemon.sock")
    }

    pub fn memory_dir() -> PathBuf {
        data_dir().join("memory")
    }

    pub fn skills_dir() -> PathBuf {
        config_dir().join("skills")
    }

    fn uid() -> u32 {
        // Avoid a libc dependency for one number.
        std::process::Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(1000)
    }
}

/// Fetch the last `n` events for a session, useful for rendering a conversation.
pub fn turns_to_text(turns: &[kai_protocol::TurnInfo]) -> String {
    let mut out = String::new();
    for t in turns {
        out.push_str(&format!("[{}] {}\n{}\n\n", t.role, t.created_at, t.content));
    }
    out
}

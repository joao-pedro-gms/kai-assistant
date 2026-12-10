//! Blocking IPC client used by the CLI, TUI and the MCP bridge.
//!
//! One reader thread demultiplexes responses (by request id) from server
//! notifications (session events), so callers can block on a request while
//! events keep arriving.

use anyhow::Result;
use kai_protocol::{methods, read_frame, write_frame, EventEnvelope, Frame, Request, Response};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Client {
    writer: Mutex<UnixStream>,
    next_id: AtomicU64,
    pending: Arc<Mutex<Connection>>,
    events: Arc<Mutex<Receiver<EventEnvelope>>>,
    path: Option<std::path::PathBuf>,
    pub client_id: String,
}

#[derive(Default)]
struct Connection {
    closed: bool,
    requests: HashMap<u64, Sender<Response>>,
}

/// Why a call failed. `Client::call` keeps returning `anyhow::Result`, so a
/// caller classifies with `error.downcast_ref::<CallError>()` instead of
/// matching message text.
///
/// Transport failures are distinct from an RPC rejection: after writing any
/// part of a request the caller cannot assume it is safe to try again.
#[derive(Debug)]
pub enum CallError {
    /// Nothing was written: the connection was already gone.
    Disconnected,
    /// The request was written but no answer arrived: it may have run.
    DeliveryUncertain,
    /// The answer did not arrive in time: it may still run.
    Timeout,
    /// The daemon answered `{ error }`: the request definitely did not run.
    Rejected { code: i64, message: String },
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Disconnected => "conexão com o daemon encerrada",
            Self::DeliveryUncertain => "conexão encerrada; entrega incerta",
            Self::Timeout => "tempo limite da resposta; entrega incerta",
            Self::Rejected { code, message } => return write!(f, "{message} ({code})"),
        })
    }
}

impl std::error::Error for CallError {}

impl CallError {
    /// Definitive answer from the daemon: the request was rejected and did not run.
    pub fn is_rejected(&self) -> bool {
        matches!(self, Self::Rejected { .. })
    }

    /// The request may have reached the daemon; never retry automatically.
    pub fn is_transport(&self) -> bool {
        !self.is_rejected()
    }
}

impl Client {
    pub fn connect(path: &std::path::Path) -> Result<Self> {
        let stream = UnixStream::connect(path)?;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        let mut client = Self::from_stream(stream)?;
        client.path = Some(path.to_owned());
        Ok(client)
    }

    fn from_stream(stream: UnixStream) -> Result<Self> {
        let read_half = stream.try_clone()?;
        let pending = Arc::new(Mutex::new(Connection::default()));
        let (ev_tx, ev_rx) = channel();
        let pending2 = pending.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(read_half);
            loop {
                match read_frame(&mut reader) {
                    Ok(Some(Frame::Response(resp))) => {
                        if let Some(tx) = pending2.lock().unwrap().requests.remove(&resp.id) {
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
            let mut state = pending2.lock().unwrap();
            state.closed = true;
            state.requests.clear();
        });
        Ok(Self {
            writer: Mutex::new(stream),
            next_id: AtomicU64::new(1),
            pending,
            events: Arc::new(Mutex::new(ev_rx)),
            path: None,
            client_id: format!("client:{}:{}", std::process::id(), uuid_like()),
        })
    }

    /// Opens a fresh connection to the same socket. The old client keeps
    /// delivering EOF to its readers; callers resume with their event cursor.
    pub fn reconnect(&self) -> Result<Self> {
        let path = self.path.as_deref().ok_or(CallError::Disconnected)?;
        Self::connect(path)
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_timeout(method, params, Duration::from_secs(600))
    }

    pub fn call_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        {
            let mut w = self.writer.lock().unwrap();
            {
                let mut state = self.pending.lock().unwrap();
                if state.closed {
                    return Err(CallError::Disconnected.into());
                }
                state.requests.insert(id, tx);
            }
            if write_frame(&mut *w, &Frame::Request(Request::new(id, method, params))).is_err() {
                let _ = w.shutdown(std::net::Shutdown::Both);
                let mut state = self.pending.lock().unwrap();
                state.closed = true;
                state.requests.clear();
                return Err(CallError::DeliveryUncertain.into());
            }
        }
        let resp = match rx.recv_timeout(timeout) {
            Ok(resp) => resp,
            Err(error) => {
                self.pending.lock().unwrap().requests.remove(&id);
                return Err(match error {
                    RecvTimeoutError::Timeout => CallError::Timeout,
                    RecvTimeoutError::Disconnected => CallError::DeliveryUncertain,
                }
                .into());
            }
        };
        match (resp.result, resp.error) {
            (Some(v), _) => Ok(v),
            (None, Some(e)) => Err(CallError::Rejected {
                code: e.code.into(),
                message: e.message,
            }
            .into()),
            _ => Err(CallError::DeliveryUncertain.into()),
        }
    }

    /// Blocking event receive. The client owns a single event queue; one
    /// consumer per client is the supported shape (CLI, TUI or the MCP bridge).
    pub fn next_event(&self, timeout: Duration) -> Option<EventEnvelope> {
        self.events.lock().unwrap().recv_timeout(timeout).ok()
    }

    /// Non-blocking event receive, for UI ticks.
    pub fn try_event(&self) -> Option<EventEnvelope> {
        self.poll_event().ok().flatten()
    }

    /// Distinguishes an empty queue (`Ok(None)`) from EOF (`Err(Disconnected)`)
    /// after all queued events have been read. `try_event` keeps the old shape.
    pub fn poll_event(&self) -> Result<Option<EventEnvelope>, CallError> {
        match self.events.lock().unwrap().try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(CallError::Disconnected),
        }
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

impl Drop for Client {
    fn drop(&mut self) {
        if let Ok(writer) = self.writer.get_mut() {
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_rejection_is_definitive_and_distinct_from_transport() {
        let (local, remote) = UnixStream::pair().unwrap();
        let client = Client::from_stream(local).unwrap();
        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(remote.try_clone().unwrap());
            let Some(Frame::Request(request)) = read_frame(&mut reader).unwrap() else {
                panic!("esperava requisição");
            };
            let frame = Frame::Response(Response::err(request.id, 42, "recusado".to_string()));
            write_frame(&mut remote.try_clone().unwrap(), &frame).unwrap();
        });
        let error = client
            .call_timeout("test", json!({}), Duration::from_secs(2))
            .unwrap_err();
        match error.downcast_ref::<CallError>() {
            Some(CallError::Rejected { code, message }) => {
                assert_eq!(*code, 42);
                assert_eq!(message, "recusado");
            }
            other => panic!("erro deveria ser Rejected, foi {other:?}"),
        }
        server.join().unwrap();
    }

    #[test]
    fn eof_releases_pending_calls_and_closes_event_queue() {
        let (local, remote) = UnixStream::pair().unwrap();
        let client = Client::from_stream(local).unwrap();
        let server = std::thread::spawn(move || {
            assert!(matches!(
                read_frame(&mut BufReader::new(remote)),
                Ok(Some(Frame::Request(_)))
            ));
        });
        let error = client
            .call_timeout("test", json!({}), Duration::from_secs(2))
            .unwrap_err();
        assert!(matches!(
            error.downcast_ref(),
            Some(CallError::DeliveryUncertain)
        ));
        server.join().unwrap();
        assert!(client.next_event(Duration::from_secs(1)).is_none());
        assert!(matches!(client.poll_event(), Err(CallError::Disconnected)));
        assert!(matches!(
            client.call("test", json!({})).unwrap_err().downcast_ref(),
            Some(CallError::Disconnected)
        ));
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
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".config"))
            .join("kai")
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

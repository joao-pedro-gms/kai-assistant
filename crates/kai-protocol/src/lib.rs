//! Wire protocol shared by the daemon and every client.
//!
//! Frames are a 4-byte little-endian length followed by one JSON document.
//! `Frame` is internally tagged so a reader can dispatch without guessing.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, Read, Write};

pub const PROTOCOL_VERSION: u32 = 1;
/// Hard ceiling for a single frame (16 MiB). Larger payloads travel as file references.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// Clip a UTF-8 string to a byte budget, including the truncation marker.
pub fn clip_text(text: &mut String, max_bytes: usize) {
    const MARKER: &str = "\n[... truncado ...]";
    if text.len() > max_bytes {
        let marker = &MARKER[..max_bytes.min(MARKER.len())];
        text.truncate(text.floor_char_boundary(max_bytes - marker.len()));
        text.push_str(marker);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Frame {
    Request(Request),
    Response(Response),
    Notification(Notification),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notification {
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl Request {
    pub fn new(id: u64, method: impl Into<String>, params: Value) -> Self {
        Self {
            id,
            method: method.into(),
            params,
        }
    }
}

impl Response {
    pub fn ok(id: u64, result: Value) -> Self {
        Self {
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, code: i32, message: impl Into<String>) -> Self {
        Self {
            id,
            result: None,
            error: Some(RpcError {
                code,
                message: message.into(),
                data: Value::Null,
            }),
        }
    }
}

impl Notification {
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            method: method.into(),
            params,
        }
    }
}

impl Frame {
    pub fn notification(method: impl Into<String>, params: Value) -> Self {
        Frame::Notification(Notification::new(method, params))
    }
}

pub fn write_frame<W: Write>(w: &mut W, frame: &Frame) -> io::Result<()> {
    let buf =
        serde_json::to_vec(frame).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if buf.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    w.write_all(&(buf.len() as u32).to_le_bytes())?;
    w.write_all(&buf)?;
    w.flush()
}

pub fn read_frame<R: Read>(r: &mut R) -> io::Result<Option<Frame>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_le_bytes(len) as usize;
    if n == 0 || n > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid frame length",
        ));
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf)?;
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Every event the daemon broadcasts carries a per-database monotonic `seq`.
/// Clients resume with `last_seq` and the daemon replays what they missed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub seq: i64,
    #[serde(default)]
    pub session_id: String,
    pub kind: String,
    #[serde(default)]
    pub payload: Value,
    #[serde(default)]
    pub ts: String,
}

impl EventEnvelope {
    pub fn new(
        seq: i64,
        session_id: impl Into<String>,
        kind: impl Into<String>,
        payload: Value,
        ts: impl Into<String>,
    ) -> Self {
        Self {
            seq,
            session_id: session_id.into(),
            kind: kind.into(),
            payload,
            ts: ts.into(),
        }
    }
}

pub mod methods {
    pub const STATUS: &str = "daemon.status";
    pub const SESSION_CREATE: &str = "session.create";
    pub const SESSION_LIST: &str = "session.list";
    pub const SESSION_GET: &str = "session.get";
    pub const SESSION_SEND: &str = "session.send";
    pub const SESSION_CANCEL: &str = "session.cancel";
    pub const SESSION_TAKE_CONTROL: &str = "session.take_control";
    pub const SESSION_RENAME: &str = "session.rename";
    pub const APPROVAL_LIST: &str = "approval.list";
    pub const APPROVAL_DECIDE: &str = "approval.decide";
    pub const EVENTS_SUBSCRIBE: &str = "events.subscribe";
    pub const JOB_LIST: &str = "job.list";
    pub const JOB_ADD: &str = "job.add";
    pub const JOB_CANCEL: &str = "job.cancel";
    pub const MEMORY_INDEX: &str = "memory.index";
    pub const MEMORY_SEARCH: &str = "memory.search";
    pub const PROVIDER_LIST: &str = "provider.list";
    pub const PROVIDER_MODELS: &str = "provider.models";
    pub const TOOL_LIST: &str = "tool.list";
    pub const RUN_GET: &str = "run.get";
    pub const DOCTOR: &str = "daemon.doctor";
    pub const ASK: &str = "session.ask";
    pub const SHUTDOWN: &str = "daemon.shutdown";
    pub const MEDIA_MODELS: &str = "media.models";
    pub const ROUTING_EXPLAIN: &str = "routing.explain";
    pub const TOKENS_STATS: &str = "tokens.stats";
    pub const TOKENS_RETRIEVE: &str = "tokens.retrieve";
    pub const TOKENS_HEADROOM_INSTALL: &str = "tokens.headroom_install";
    pub const TOKENS_PONYTAIL_INSTALL: &str = "tokens.ponytail_install";
    pub const MEDIA_IMAGE: &str = "media.image";
    pub const MEDIA_TTS: &str = "media.tts";
    pub const MEDIA_TRANSCRIBE: &str = "media.transcribe";
    pub const MEDIA_EMBED: &str = "media.embed";
    pub const MEDIA_DESCRIBE: &str = "media.describe";
    pub const MEDIA_LISTEN: &str = "media.listen";
    pub const MEDIA_DECIDE: &str = "media.decide";
    pub const MEDIA_RERANK: &str = "media.rerank";

    // ---- configuração e segredos (o daemon valida, grava, audita e recarrega) ----
    /// Configuração efetiva, sem valores de segredo (`api_key` vira `api_key_ref`).
    pub const CONFIG_GET: &str = "config.get";
    pub const PROVIDER_PRESETS: &str = "provider.presets";
    pub const CONFIG_PROVIDER_UPSERT: &str = "config.provider_upsert";
    pub const CONFIG_PROVIDER_REMOVE: &str = "config.provider_remove";
    pub const CONFIG_POLICY_SET: &str = "config.policy_set";
    /// Avalia uma ação contra regras propostas antes de salvá-las.
    pub const CONFIG_POLICY_PREVIEW: &str = "config.policy_preview";
    pub const CONFIG_SECTION_SET: &str = "config.section_set";
    pub const PROVIDER_TEST: &str = "provider.test";
    /// O valor vai direto ao Secret Service e nunca é devolvido.
    pub const SECRET_SET: &str = "secret.set";
    pub const SECRET_DELETE: &str = "secret.delete";
    pub const SECRET_STATUS: &str = "secret.status";
    pub const DAEMON_RELOAD: &str = "daemon.reload";
    pub const AUDIT_LIST: &str = "audit.list";
    // ---- projetos por pasta (ADR-0017) ----
    pub const PROJECT_LIST: &str = "project.list";
    pub const PROJECT_ADD: &str = "project.add";
    pub const PROJECT_USE: &str = "project.use";
    pub const PROJECT_SHOW: &str = "project.show";
    pub const PROJECT_REMOVE: &str = "project.remove";
    /// Assistente de configuração: entrevista e devolve propostas validadas,
    /// sem aceitar nem ecoar segredos (o backend não escreve config sozinho).
    pub const SETUP_CHAT: &str = "setup.chat";
    /// Índice de skills (nome/tarefa/descrição truncada), sem corpos.
    pub const SKILLS_LIST: &str = "skills.list";
    /// Busca de caminhos do workspace para o autocomplete de `@` nos clientes.
    pub const FILES_SEARCH: &str = "files.search";

    /// Every method the daemon answers, for parity checks in clients and tests.
    pub const ALL: &[&str] = &[
        STATUS,
        SESSION_CREATE,
        SESSION_LIST,
        SESSION_GET,
        SESSION_SEND,
        SESSION_CANCEL,
        SESSION_TAKE_CONTROL,
        SESSION_RENAME,
        APPROVAL_LIST,
        APPROVAL_DECIDE,
        EVENTS_SUBSCRIBE,
        JOB_LIST,
        JOB_ADD,
        JOB_CANCEL,
        MEMORY_INDEX,
        MEMORY_SEARCH,
        PROVIDER_LIST,
        PROVIDER_MODELS,
        TOOL_LIST,
        RUN_GET,
        DOCTOR,
        ASK,
        SHUTDOWN,
        MEDIA_MODELS,
        ROUTING_EXPLAIN,
        TOKENS_STATS,
        TOKENS_RETRIEVE,
        TOKENS_HEADROOM_INSTALL,
        TOKENS_PONYTAIL_INSTALL,
        MEDIA_IMAGE,
        MEDIA_TTS,
        MEDIA_TRANSCRIBE,
        MEDIA_EMBED,
        MEDIA_DESCRIBE,
        MEDIA_LISTEN,
        MEDIA_DECIDE,
        MEDIA_RERANK,
        CONFIG_GET,
        PROVIDER_PRESETS,
        CONFIG_PROVIDER_UPSERT,
        CONFIG_PROVIDER_REMOVE,
        CONFIG_POLICY_SET,
        CONFIG_POLICY_PREVIEW,
        CONFIG_SECTION_SET,
        PROVIDER_TEST,
        SECRET_SET,
        SECRET_DELETE,
        SECRET_STATUS,
        DAEMON_RELOAD,
        AUDIT_LIST,
        PROJECT_LIST,
        PROJECT_ADD,
        PROJECT_USE,
        PROJECT_SHOW,
        PROJECT_REMOVE,
        SETUP_CHAT,
        SKILLS_LIST,
        FILES_SEARCH,
    ];
}

/// DTOs exchanged over the wire. Kept deliberately flat strings/ints so clients
/// never need the store or core types.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub profile: String,
    #[serde(default)]
    pub controller: String,
    #[serde(default)]
    pub summary: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub turn_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TurnInfo {
    pub role: String,
    pub content: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApprovalInfo {
    pub id: String,
    pub action_id: String,
    pub session_id: String,
    pub tool: String,
    pub summary: String,
    pub state: String,
    pub created_at: String,
    #[serde(default)]
    pub decided_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunInfo {
    pub id: String,
    pub session_id: String,
    pub status: String,
    pub model: String,
    #[serde(default)]
    pub error: String,
    pub created_at: String,
    #[serde(default)]
    pub finished_at: String,
    pub tokens_in: i64,
    pub tokens_out: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JobInfo {
    pub id: String,
    pub name: String,
    pub session_id: String,
    pub interval_secs: i64,
    pub prompt: String,
    pub profile: String,
    pub next_run_at: i64,
    pub enabled: bool,
    #[serde(default)]
    pub last_run: String,
    #[serde(default)]
    pub last_attempt_at: String,
    #[serde(default)]
    pub last_attempt_status: String,
    #[serde(default)]
    pub last_attempt_error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ActionInfo {
    pub id: String,
    pub run_id: String,
    pub session_id: String,
    pub tool: String,
    pub summary: String,
    pub decision: String,
    pub status: String,
    pub created_at: String,
}

/// Tool description handed to models. Shared by the built-in tools, MCP and
/// extensions so every provider serializes the same shape.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub schema: Value,
}

pub fn to_value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

pub fn json_ok() -> Value {
    json!({"ok": true})
}

#[cfg(test)]
mod tests {
    use super::clip_text;
    use super::methods::*;

    #[test]
    fn clip_text_never_splits_a_character_and_marks_truncation() {
        let text = "ação 👩‍💻 漢字".repeat(40);
        for max in [1, 3, 15, 48, 49, 64, 100, 64 * 1024] {
            let mut clipped = text.clone();
            clip_text(&mut clipped, max);
            assert!(clipped.len() <= max, "max={max} len={}", clipped.len());
            assert!(!clipped.contains('\u{FFFD}'));
            if text.len() > max {
                assert!(
                    clipped.ends_with("[... truncado ...]") || max < 20,
                    "max={max}"
                );
            } else {
                assert_eq!(clipped, text);
            }
        }
        // Already inside the budget: untouched.
        let mut short = "aprovação".to_string();
        clip_text(&mut short, 1024);
        assert_eq!(short, "aprovação");
        // Marker alone fits: a prefix of it is used, still valid UTF-8.
        let mut tiny = "漢字かな".repeat(10);
        clip_text(&mut tiny, 4);
        assert!(tiny.len() <= 4);
    }

    #[test]
    fn method_names_are_unique_and_namespaced() {
        let mut seen = std::collections::HashSet::new();
        for m in ALL {
            assert!(m.contains('.'), "{m} sem namespace");
            assert!(seen.insert(*m), "{m} duplicado");
        }
        for m in [
            CONFIG_GET,
            PROVIDER_PRESETS,
            CONFIG_PROVIDER_UPSERT,
            CONFIG_PROVIDER_REMOVE,
            CONFIG_POLICY_SET,
            CONFIG_POLICY_PREVIEW,
            CONFIG_SECTION_SET,
            PROVIDER_TEST,
            PROVIDER_MODELS,
            FILES_SEARCH,
            SECRET_SET,
            SECRET_DELETE,
            SECRET_STATUS,
            DAEMON_RELOAD,
            AUDIT_LIST,
        ] {
            assert!(ALL.contains(&m), "{m} fora de ALL");
        }
    }
}

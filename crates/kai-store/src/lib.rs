//! SQLite owner: sessions, runs, actions, approvals, events, audit, jobs and the
//! FTS5 index over knowledge files. Only the daemon opens this database.

use anyhow::{bail, Context, Result};
use chrono::Utc;
use kai_protocol::{
    ActionInfo, ApprovalInfo, EventEnvelope, JobInfo, RunInfo, SessionInfo, TurnInfo,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Janela de turnos que o modelo deve ver: `(turn_id, role, content)` em ordem.
pub type HistoryWindow = Vec<(i64, String, String)>;

const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
PRAGMA busy_timeout=5000;

CREATE TABLE IF NOT EXISTS sessions(
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  cwd TEXT NOT NULL,
  profile TEXT NOT NULL DEFAULT 'interactive',
  controller TEXT NOT NULL DEFAULT '',
  summary TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS turns(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL,
  role TEXT NOT NULL,
  content TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_turns_session ON turns(session_id, id);
CREATE TABLE IF NOT EXISTS runs(
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  status TEXT NOT NULL,
  model TEXT NOT NULL DEFAULT '',
  error TEXT NOT NULL DEFAULT '',
  tokens_in INTEGER NOT NULL DEFAULT 0,
  tokens_out INTEGER NOT NULL DEFAULT 0,
  cost REAL NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  finished_at TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS events(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_session ON events(session_id, id);
CREATE TABLE IF NOT EXISTS actions(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  session_id TEXT NOT NULL,
  tool TEXT NOT NULL,
  summary TEXT NOT NULL DEFAULT '',
  payload TEXT NOT NULL,
  decision TEXT NOT NULL,
  reason TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL,
  result TEXT NOT NULL DEFAULT '',
  provenance TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  finished_at TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS approvals(
  id TEXT PRIMARY KEY,
  action_id TEXT NOT NULL,
  session_id TEXT NOT NULL,
  tool TEXT NOT NULL,
  summary TEXT NOT NULL,
  state TEXT NOT NULL,
  scope TEXT NOT NULL DEFAULT '',
  decided_by TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  decided_at TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_approvals_state ON approvals(state, created_at);
CREATE TABLE IF NOT EXISTS audit(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT NOT NULL,
  actor TEXT NOT NULL,
  action_id TEXT NOT NULL DEFAULT '',
  decision TEXT NOT NULL DEFAULT '',
  detail TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS jobs(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  session_id TEXT NOT NULL,
  interval_secs INTEGER NOT NULL,
  prompt TEXT NOT NULL,
  profile TEXT NOT NULL DEFAULT 'job',
  next_run_at INTEGER NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  last_run TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS remembered_rules(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  kind TEXT NOT NULL,
  pattern TEXT NOT NULL,
  decision TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS mem_chunks(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  path TEXT NOT NULL,
  heading TEXT NOT NULL,
  content TEXT NOT NULL,
  sha TEXT NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS mem_fts USING fts5(path, heading, content, tokenize='unicode61');
CREATE TABLE IF NOT EXISTS token_savings(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT NOT NULL,
  kind TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  before_tokens INTEGER NOT NULL,
  after_tokens INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS headroom_store(
  id TEXT PRIMARY KEY,
  ts TEXT NOT NULL,
  tool TEXT NOT NULL,
  original TEXT NOT NULL,
  tokens INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS embeddings(
  chunk_id INTEGER NOT NULL,
  model TEXT NOT NULL,
  dim INTEGER NOT NULL,
  vec BLOB NOT NULL,
  PRIMARY KEY(chunk_id, model)
);
CREATE INDEX IF NOT EXISTS idx_embeddings_model ON embeddings(model, chunk_id);
"#;

/// (chunk_id, path, heading, content, vector)
pub type EmbeddedChunk = (i64, String, String, String, Vec<f32>);

pub struct Store {
    conn: Connection,
    /// Fault-injection seam for the audit requirement: a write that cannot be
    /// persisted must stop the action, never let it run unaudited.
    action_fault: bool,
}

pub struct RunStart<'a> {
    pub session: &'a str,
    pub prompt: &'a str,
    pub stored_prompt: &'a str,
    pub profile: &'a str,
    pub controller: Option<&'a str>,
    pub request_id: Option<&'a str>,
    pub job_id: Option<&'a str>,
}

pub struct RunEnd<'a> {
    pub session: &'a str,
    pub run_id: &'a str,
    pub status: &'a str,
    pub error: &'a str,
    pub text: &'a str,
    pub tokens: (i64, i64),
    pub summary: Option<(&'a str, i64)>,
    pub kind: &'a str,
    pub payload: Value,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        Self::initialize(conn)
    }

    pub fn open_memory() -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?)
    }

    fn initialize(mut conn: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (table, column, definition) in [
            ("sessions", "summary_turn_id", "INTEGER NOT NULL DEFAULT 0"),
            ("runs", "request_id", "TEXT"),
            ("runs", "start_seq", "INTEGER NOT NULL DEFAULT 0"),
            ("runs", "final_text", "TEXT NOT NULL DEFAULT ''"),
            ("jobs", "last_attempt_at", "TEXT NOT NULL DEFAULT ''"),
            ("jobs", "last_attempt_status", "TEXT NOT NULL DEFAULT ''"),
            ("jobs", "last_attempt_error", "TEXT NOT NULL DEFAULT ''"),
        ] {
            let names = {
                let mut columns =
                    tx.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?;
                let rows = columns.query_map([], |row| row.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            if !names.iter().any(|name| name == column) {
                tx.execute_batch(&format!(
                    "ALTER TABLE {table} ADD COLUMN {column} {definition}"
                ))?;
            }
        }
        tx.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_runs_request
             ON runs(session_id, request_id) WHERE request_id IS NOT NULL;",
        )?;
        tx.commit()?;
        Ok(Self {
            conn,
            action_fault: false,
        })
    }

    #[doc(hidden)]
    pub fn simulate_action_persistence_fault(&mut self) {
        self.action_fault = true;
    }

    /// Called by the daemon after taking ownership of the database.
    pub fn recover_interrupted(&mut self) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let ts = now();
        let reason = "run interrompida pela parada do daemon";
        let interrupted = {
            let mut st = tx.prepare(
                "SELECT id,session_id FROM runs WHERE status IN ('running','cancelling')",
            )?;
            let rows =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (run, session) in &interrupted {
            Self::insert_event(
                &tx,
                session,
                "run.error",
                json!({"run_id": run, "status": "interrupted", "error": reason}),
            )?;
        }
        tx.execute(
            "UPDATE approvals SET state='denied',decided_by='system',decided_at=?1
             WHERE state='pending'",
            params![ts],
        )?;
        tx.execute(
            "UPDATE actions SET status='interrupted',reason=?1,finished_at=?2
             WHERE status='pending' AND run_id IN
                   (SELECT id FROM runs WHERE status IN ('running','cancelling'))",
            params![reason, ts],
        )?;
        tx.execute(
            "UPDATE runs SET status='interrupted',error=?1,finished_at=?2
             WHERE status IN ('running','cancelling')",
            params![reason, ts],
        )?;
        tx.execute(
            "UPDATE jobs SET last_attempt_status='failed',last_attempt_error='daemon reiniciado antes de iniciar a run'
             WHERE last_attempt_status='attempting'",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    // ---- sessions ---------------------------------------------------------
    pub fn create_session(&mut self, title: &str, cwd: &str, profile: &str) -> Result<SessionInfo> {
        let id = format!("ses_{}", uuid::Uuid::new_v4().simple());
        let ts = now();
        self.conn.execute(
            "INSERT INTO sessions(id,title,cwd,profile,controller,summary,created_at,updated_at) VALUES(?,?,?,?,'','',?,?)",
            params![id, title, cwd, profile, ts, ts],
        )?;
        self.get_session(&id)?
            .context("session vanished after insert")
    }

    pub fn get_session(&self, id: &str) -> Result<Option<SessionInfo>> {
        let row = self
            .conn
            .query_row(
                "SELECT id,title,cwd,profile,controller,summary,created_at,updated_at,
                        (SELECT COUNT(*) FROM turns t WHERE t.session_id = sessions.id)
                 FROM sessions WHERE id=?",
                params![id],
                |r| {
                    Ok(SessionInfo {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        cwd: r.get(2)?,
                        profile: r.get(3)?,
                        controller: r.get(4)?,
                        summary: r.get(5)?,
                        created_at: r.get(6)?,
                        updated_at: r.get(7)?,
                        turn_count: r.get(8)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionInfo>> {
        let mut st = self.conn.prepare(
            "SELECT id,title,cwd,profile,controller,summary,created_at,updated_at,
                    (SELECT COUNT(*) FROM turns t WHERE t.session_id = sessions.id)
             FROM sessions ORDER BY updated_at DESC LIMIT 200",
        )?;
        let rows = st.query_map([], |r| {
            Ok(SessionInfo {
                id: r.get(0)?,
                title: r.get(1)?,
                cwd: r.get(2)?,
                profile: r.get(3)?,
                controller: r.get(4)?,
                summary: r.get(5)?,
                created_at: r.get(6)?,
                updated_at: r.get(7)?,
                turn_count: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_controller(&mut self, session: &str, client: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE sessions SET controller=?, updated_at=? WHERE id=?",
            params![client, now(), session],
        )?;
        Ok(())
    }

    pub fn rename_session(&mut self, session: &str, title: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE sessions SET title=?, updated_at=? WHERE id=?",
            params![title, now(), session],
        )?;
        Ok(())
    }

    pub fn set_summary(&mut self, session: &str, summary: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE sessions SET summary=?, summary_turn_id=0, updated_at=? WHERE id=?",
            params![summary, now(), session],
        )?;
        Ok(())
    }

    pub fn append_turn(&mut self, session: &str, role: &str, content: &str) -> Result<()> {
        Self::insert_turn(&self.conn, session, role, content)?;
        Ok(())
    }

    fn insert_turn(conn: &Connection, session: &str, role: &str, content: &str) -> Result<i64> {
        let ts = now();
        conn.execute(
            "INSERT INTO turns(session_id,role,content,created_at) VALUES(?,?,?,?)",
            params![session, role, content, ts],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "UPDATE sessions SET updated_at=? WHERE id=?",
            params![ts, session],
        )?;
        Ok(id)
    }

    pub fn model_history(&self, session: &str, before: i64) -> Result<(String, HistoryWindow)> {
        let (summary, cutoff): (String, i64) = self.conn.query_row(
            "SELECT summary,summary_turn_id FROM sessions WHERE id=?",
            params![session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut query = self.conn.prepare(
            "SELECT id,role,content FROM turns WHERE session_id=? AND id>? AND id<?
             AND role IN ('user','assistant') ORDER BY id",
        )?;
        let rows = query.query_map(params![session, cutoff, before], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        // Legacy summaries have no known cutoff. Keep the original turns rather
        // than guessing what they cover or passing both the summary and history.
        Ok((
            if cutoff > 0 { summary } else { String::new() },
            rows.collect::<rusqlite::Result<_>>()?,
        ))
    }

    pub fn turns(&self, session: &str) -> Result<Vec<TurnInfo>> {
        let mut st = self.conn.prepare(
            "SELECT role,content,created_at FROM turns WHERE session_id=? ORDER BY id ASC",
        )?;
        let rows = st.query_map(params![session], |r| {
            Ok(TurnInfo {
                role: r.get(0)?,
                content: r.get(1)?,
                created_at: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- runs -------------------------------------------------------------
    pub fn begin_run(&mut self, start: RunStart<'_>) -> Result<(String, i64, EventEnvelope)> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx
            .query_row("SELECT 1 FROM sessions WHERE id=?", [start.session], |_| {
                Ok(())
            })
            .optional()?
            .is_none()
        {
            bail!("sessão não encontrada: {}", start.session);
        }
        if let Some(request_id) = start.request_id {
            if let Some(id) = tx
                .query_row(
                    "SELECT id FROM runs WHERE session_id=? AND request_id=?",
                    params![start.session, request_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                bail!("request_id já utilizado nesta sessão (run {id})");
            }
        }
        if let Some(id) = Self::find_running(&tx, start.session)? {
            bail!("sessão ocupada: run {id} em andamento");
        }
        let id = format!("run_{}", uuid::Uuid::new_v4().simple());
        let ts = now();
        tx.execute(
            "INSERT INTO runs(id,session_id,status,created_at,request_id) VALUES(?,?,'running',?,?)",
            params![id, start.session, ts, start.request_id],
        )?;
        let turn = Self::insert_turn(&tx, start.session, "user", start.stored_prompt)?;
        if let Some(controller) = start.controller {
            tx.execute(
                "UPDATE sessions SET controller=? WHERE id=?",
                params![controller, start.session],
            )?;
        }
        if let Some(job) = start.job_id {
            if tx.execute(
                "UPDATE jobs SET last_run=?,last_attempt_status='started',last_attempt_error=''
                 WHERE id=? AND enabled=1 AND last_attempt_status='attempting'",
                params![ts, job],
            )? != 1
            {
                bail!("job desativado ou tentativa já encerrada");
            }
        }
        let payload = json!({"run_id": &id, "profile": start.profile, "prompt": start.prompt, "request_id": start.request_id});
        let event = Self::insert_event(&tx, start.session, "run.started", payload)?;
        tx.execute(
            "UPDATE runs SET start_seq=? WHERE id=?",
            params![event.seq, id],
        )?;
        tx.commit()?;
        Ok((id, turn, event))
    }

    pub fn create_run(&mut self, session: &str, model: &str) -> Result<String> {
        let id = format!("run_{}", uuid::Uuid::new_v4().simple());
        self.conn.execute(
            "INSERT INTO runs(id,session_id,status,model,created_at) VALUES(?,?,?,?,?)",
            params![id, session, "running", model, now()],
        )?;
        Ok(id)
    }

    pub fn running_run(&self, session: &str) -> Result<Option<String>> {
        Self::find_running(&self.conn, session)
    }

    fn find_running(conn: &Connection, session: &str) -> Result<Option<String>> {
        Ok(conn
            .query_row(
                "SELECT id FROM runs WHERE session_id=? AND status IN ('running','cancelling') ORDER BY rowid DESC LIMIT 1",
                params![session],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn latest_run(&self, session: &str) -> Result<Option<Value>> {
        Ok(self.conn.query_row(
            "SELECT id,status,request_id FROM runs WHERE session_id=? ORDER BY rowid DESC LIMIT 1",
            [session],
            |r| Ok(json!({
                "run_id": r.get::<_, String>(0)?,
                "status": r.get::<_, String>(1)?,
                "request_id": r.get::<_, Option<String>>(2)?,
            })),
        ).optional()?)
    }

    pub fn mark_cancelling(&mut self, session: &str, run_id: &str) -> Result<EventEnvelope> {
        let tx = self.conn.transaction()?;
        if tx.execute(
            "UPDATE runs SET status='cancelling' WHERE id=? AND session_id=? AND status='running'",
            params![run_id, session],
        )? != 1
        {
            bail!("run não está ativa nesta sessão: {run_id}");
        }
        let event = Self::insert_event(
            &tx,
            session,
            "run.cancelling",
            json!({"run_id": run_id, "status": "cancelling"}),
        )?;
        tx.commit()?;
        Ok(event)
    }

    pub fn complete_run(&mut self, end: RunEnd<'_>) -> Result<EventEnvelope> {
        let tx = self.conn.transaction()?;
        if !end.text.trim().is_empty() {
            Self::insert_turn(&tx, end.session, "assistant", end.text)?;
        }
        if let Some((summary, cutoff)) = end.summary {
            tx.execute(
                "UPDATE sessions SET summary=?,summary_turn_id=?,updated_at=? WHERE id=?",
                params![summary, cutoff, now(), end.session],
            )?;
        }
        tx.execute(
            "UPDATE runs SET status=?,error=?,tokens_in=?,tokens_out=?,finished_at=?,final_text=? WHERE id=?",
            params![end.status, end.error, end.tokens.0, end.tokens.1, now(), end.text, end.run_id],
        )?;
        let event = Self::insert_event(&tx, end.session, end.kind, end.payload)?;
        tx.commit()?;
        Ok(event)
    }

    pub fn run_text(&self, run_id: &str) -> Result<String> {
        Ok(self
            .conn
            .query_row("SELECT final_text FROM runs WHERE id=?", [run_id], |r| {
                r.get(0)
            })?)
    }

    pub fn finish_run(
        &mut self,
        id: &str,
        status: &str,
        error: &str,
        tin: i64,
        tout: i64,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET status=?, error=?, tokens_in=?, tokens_out=?, finished_at=? WHERE id=?",
            params![status, error, tin, tout, now(), id],
        )?;
        Ok(())
    }

    pub fn get_run(&self, id: &str) -> Result<Option<RunInfo>> {
        let row = self
            .conn
            .query_row(
                "SELECT id,session_id,status,model,error,created_at,finished_at,tokens_in,tokens_out FROM runs WHERE id=?",
                params![id],
                |r| {
                    Ok(RunInfo {
                        id: r.get(0)?,
                        session_id: r.get(1)?,
                        status: r.get(2)?,
                        model: r.get(3)?,
                        error: r.get(4)?,
                        created_at: r.get(5)?,
                        finished_at: r.get(6)?,
                        tokens_in: r.get(7)?,
                        tokens_out: r.get(8)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    // ---- events -----------------------------------------------------------
    pub fn append_event(&mut self, session: &str, kind: &str, payload: &Value) -> Result<i64> {
        Ok(self.record_event(session, kind, payload.clone())?.seq)
    }

    pub fn record_event(
        &mut self,
        session: &str,
        kind: &str,
        payload: Value,
    ) -> Result<EventEnvelope> {
        Self::insert_event(&self.conn, session, kind, payload)
    }

    fn insert_event(
        conn: &Connection,
        session: &str,
        kind: &str,
        payload: Value,
    ) -> Result<EventEnvelope> {
        let ts = now();
        conn.execute(
            "INSERT INTO events(session_id,kind,payload,created_at) VALUES(?,?,?,?)",
            params![session, kind, payload.to_string(), ts],
        )?;
        Ok(EventEnvelope::new(
            conn.last_insert_rowid(),
            session,
            kind,
            payload,
            ts,
        ))
    }

    pub fn event_cursor(&self, session: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(id),0) FROM events WHERE session_id=?",
            [session],
            |r| r.get(0),
        )?)
    }

    pub fn events_since(
        &self,
        session: Option<&str>,
        after: i64,
        limit: usize,
    ) -> Result<Vec<EventEnvelope>> {
        let map = |r: &rusqlite::Row<'_>| -> rusqlite::Result<EventEnvelope> {
            let payload: String = r.get(3)?;
            Ok(EventEnvelope {
                seq: r.get(0)?,
                session_id: r.get(1)?,
                kind: r.get(2)?,
                payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
                ts: r.get(4)?,
            })
        };
        let out = match session {
            Some(sid) => {
                let mut st = self.conn.prepare(
                    "SELECT id,session_id,kind,payload,created_at FROM events
                     WHERE id > ? AND session_id = ? ORDER BY id ASC LIMIT ?",
                )?;
                let rows = st.query_map(params![after, sid, limit as i64], map)?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            }
            None => {
                let mut st = self.conn.prepare(
                    "SELECT id,session_id,kind,payload,created_at FROM events
                     WHERE id > ? ORDER BY id ASC LIMIT ?",
                )?;
                let rows = st.query_map(params![after, limit as i64], map)?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            }
        };
        Ok(out)
    }

    pub fn last_seq(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(id),0) FROM events", [], |r| r.get(0))?)
    }

    // ---- actions ----------------------------------------------------------
    #[allow(clippy::too_many_arguments)]
    pub fn create_action(
        &mut self,
        run: &str,
        session: &str,
        tool: &str,
        summary: &str,
        payload: &Value,
        decision: &str,
        reason: &str,
        provenance: &str,
    ) -> Result<String> {
        if self.action_fault {
            self.action_fault = false;
            bail!("falha simulada ao gravar a ação");
        }
        let id = format!("act_{}", uuid::Uuid::new_v4().simple());
        self.conn.execute(
            "INSERT INTO actions(id,run_id,session_id,tool,summary,payload,decision,reason,status,provenance,created_at)
             VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            params![id, run, session, tool, summary, payload.to_string(), decision, reason, "pending", provenance, now()],
        )?;
        Ok(id)
    }

    pub fn update_action_decision(&mut self, id: &str, decision: &str, reason: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE actions SET decision=?, reason=? WHERE id=?",
            params![decision, reason, id],
        )?;
        Ok(())
    }

    pub fn finish_action(&mut self, id: &str, status: &str, result: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE actions SET status=?, result=?, finished_at=? WHERE id=?",
            params![status, result, now(), id],
        )?;
        Ok(())
    }

    pub fn action(&self, id: &str) -> Result<Option<ActionInfo>> {
        let row = self
            .conn
            .query_row(
                "SELECT id,run_id,session_id,tool,summary,decision,status,created_at FROM actions WHERE id=?",
                params![id],
                |r| {
                    Ok(ActionInfo {
                        id: r.get(0)?,
                        run_id: r.get(1)?,
                        session_id: r.get(2)?,
                        tool: r.get(3)?,
                        summary: r.get(4)?,
                        decision: r.get(5)?,
                        status: r.get(6)?,
                        created_at: r.get(7)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn recent_actions(&self, session: &str, limit: usize) -> Result<Vec<ActionInfo>> {
        let mut st = self.conn.prepare(
            "SELECT id,run_id,session_id,tool,summary,decision,status,created_at FROM actions
             WHERE session_id=? ORDER BY created_at DESC LIMIT ?",
        )?;
        let rows = st.query_map(params![session, limit as i64], |r| {
            Ok(ActionInfo {
                id: r.get(0)?,
                run_id: r.get(1)?,
                session_id: r.get(2)?,
                tool: r.get(3)?,
                summary: r.get(4)?,
                decision: r.get(5)?,
                status: r.get(6)?,
                created_at: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- approvals --------------------------------------------------------
    pub fn create_approval(
        &mut self,
        action: &str,
        session: &str,
        tool: &str,
        summary: &str,
    ) -> Result<ApprovalInfo> {
        let id = format!("apr_{}", uuid::Uuid::new_v4().simple());
        self.conn.execute(
            "INSERT INTO approvals(id,action_id,session_id,tool,summary,state,created_at) VALUES(?,?,?,?,?,?,?)",
            params![id, action, session, tool, summary, "pending", now()],
        )?;
        Ok(ApprovalInfo {
            id,
            action_id: action.into(),
            session_id: session.into(),
            tool: tool.into(),
            summary: summary.into(),
            state: "pending".into(),
            created_at: now(),
            decided_by: String::new(),
        })
    }

    pub fn decide_approval(
        &mut self,
        id: &str,
        decision: &str,
        by: &str,
        scope: &str,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE approvals SET state=?, decided_by=?, scope=?, decided_at=? WHERE id=? AND state='pending'",
            params![decision, by, scope, now(), id],
        )?;
        Ok(n > 0)
    }

    pub fn approval(&self, id: &str) -> Result<Option<ApprovalInfo>> {
        let row = self
            .conn
            .query_row(
                "SELECT id,action_id,session_id,tool,summary,state,created_at,decided_by FROM approvals WHERE id=?",
                params![id],
                |r| {
                    Ok(ApprovalInfo {
                        id: r.get(0)?,
                        action_id: r.get(1)?,
                        session_id: r.get(2)?,
                        tool: r.get(3)?,
                        summary: r.get(4)?,
                        state: r.get(5)?,
                        created_at: r.get(6)?,
                        decided_by: r.get(7)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn pending_approvals(&self, session: Option<&str>) -> Result<Vec<ApprovalInfo>> {
        let sql = match session {
            Some(_) => "SELECT id,action_id,session_id,tool,summary,state,created_at,decided_by FROM approvals WHERE state='pending' AND session_id=? ORDER BY created_at ASC",
            None => "SELECT id,action_id,session_id,tool,summary,state,created_at,decided_by FROM approvals WHERE state='pending' ORDER BY created_at ASC",
        };
        let mut st = self.conn.prepare(sql)?;
        let map = |r: &rusqlite::Row<'_>| {
            Ok(ApprovalInfo {
                id: r.get(0)?,
                action_id: r.get(1)?,
                session_id: r.get(2)?,
                tool: r.get(3)?,
                summary: r.get(4)?,
                state: r.get(5)?,
                created_at: r.get(6)?,
                decided_by: r.get(7)?,
            })
        };
        let rows = match session {
            Some(sid) => st
                .query_map(params![sid], map)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => st
                .query_map([], map)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(rows)
    }

    pub fn session_scope_rules(&self, session: &str) -> Result<Vec<(String, String, String)>> {
        let mut st = self.conn.prepare(
            "SELECT a.tool, a.summary, ap.scope FROM approvals ap
             JOIN actions a ON a.id = ap.action_id
             WHERE ap.session_id=? AND ap.state='approved' AND ap.scope='session'",
        )?;
        let rows = st.query_map(params![session], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- audit ------------------------------------------------------------
    pub fn audit(
        &mut self,
        actor: &str,
        action: &str,
        decision: &str,
        detail: &Value,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO audit(ts,actor,action_id,decision,detail) VALUES(?,?,?,?,?)",
            params![now(), actor, action, decision, detail.to_string()],
        )?;
        Ok(())
    }

    pub fn audit_tail(&self, limit: usize) -> Result<Vec<Value>> {
        let mut st = self.conn.prepare(
            "SELECT ts,actor,action_id,decision,detail FROM audit ORDER BY id DESC LIMIT ?",
        )?;
        let rows = st.query_map(params![limit as i64], |r| {
            let detail: String = r.get(4)?;
            Ok(json!({
                "ts": r.get::<_, String>(0)?,
                "actor": r.get::<_, String>(1)?,
                "action_id": r.get::<_, String>(2)?,
                "decision": r.get::<_, String>(3)?,
                "detail": serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- jobs -------------------------------------------------------------
    pub fn add_job(
        &mut self,
        name: &str,
        session: &str,
        interval: i64,
        prompt: &str,
        profile: &str,
    ) -> Result<JobInfo> {
        let id = format!("job_{}", uuid::Uuid::new_v4().simple());
        let next = chrono::Utc::now().timestamp() + interval;
        self.conn.execute(
            "INSERT INTO jobs(id,name,session_id,interval_secs,prompt,profile,next_run_at,enabled) VALUES(?,?,?,?,?,?,?,1)",
            params![id, name, session, interval, prompt, profile, next],
        )?;
        Ok(JobInfo {
            id,
            name: name.into(),
            session_id: session.into(),
            interval_secs: interval,
            prompt: prompt.into(),
            profile: profile.into(),
            next_run_at: next,
            enabled: true,
            last_run: String::new(),
            last_attempt_at: String::new(),
            last_attempt_status: String::new(),
            last_attempt_error: String::new(),
        })
    }

    pub fn list_jobs(&self) -> Result<Vec<JobInfo>> {
        let mut st = self.conn.prepare(
            "SELECT id,name,session_id,interval_secs,prompt,profile,next_run_at,enabled,last_run,
                    last_attempt_at,last_attempt_status,last_attempt_error FROM jobs ORDER BY name",
        )?;
        let rows = st.query_map([], Self::job_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn job_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<JobInfo> {
        Ok(JobInfo {
            id: r.get(0)?,
            name: r.get(1)?,
            session_id: r.get(2)?,
            interval_secs: r.get(3)?,
            prompt: r.get(4)?,
            profile: r.get(5)?,
            next_run_at: r.get(6)?,
            enabled: r.get::<_, i64>(7)? != 0,
            last_run: r.get(8)?,
            last_attempt_at: r.get(9)?,
            last_attempt_status: r.get(10)?,
            last_attempt_error: r.get(11)?,
        })
    }

    pub fn due_jobs(&mut self, now_ts: i64) -> Result<Vec<JobInfo>> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut jobs: Vec<JobInfo> = {
            let mut st = tx.prepare(
                "SELECT id,name,session_id,interval_secs,prompt,profile,next_run_at,enabled,last_run,
                        last_attempt_at,last_attempt_status,last_attempt_error FROM jobs
                 WHERE enabled=1 AND next_run_at <= ? ORDER BY next_run_at ASC",
            )?;
            let rows = st.query_map(params![now_ts], Self::job_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let attempt_at = now();
        for j in &mut jobs {
            let next = now_ts.saturating_add(j.interval_secs.max(5));
            tx.execute(
                "UPDATE jobs SET next_run_at=?,last_attempt_at=?,last_attempt_status='attempting',
                                 last_attempt_error='' WHERE id=?",
                params![next, &attempt_at, j.id],
            )?;
            // The caller sees the state this attempt owns, not the pre-update row.
            j.next_run_at = next;
            j.last_attempt_at = attempt_at.clone();
            j.last_attempt_status = "attempting".into();
            j.last_attempt_error.clear();
        }
        tx.commit()?;
        Ok(jobs)
    }

    pub fn job_start_failed(&mut self, id: &str, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE jobs SET last_attempt_status='failed',last_attempt_error=?
             WHERE id=? AND last_attempt_status='attempting'",
            params![error, id],
        )?;
        Ok(())
    }

    pub fn cancel_job(&mut self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("UPDATE jobs SET enabled=0 WHERE id=?", params![id])?
            > 0)
    }

    // ---- memory -----------------------------------------------------------
    pub fn clear_memory(&mut self) -> Result<()> {
        self.conn.execute("DELETE FROM embeddings", [])?;
        self.conn.execute("DELETE FROM mem_chunks", [])?;
        self.conn.execute("DELETE FROM mem_fts", [])?;
        Ok(())
    }

    pub fn insert_memory_chunk(
        &mut self,
        path: &str,
        heading: &str,
        content: &str,
        sha: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO mem_chunks(path,heading,content,sha) VALUES(?,?,?,?)",
            params![path, heading, content, sha],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "INSERT INTO mem_fts(path,heading,content) VALUES(?,?,?)",
            params![path, heading, content],
        )?;
        Ok(id)
    }

    pub fn store_embedding(&mut self, chunk_id: i64, model: &str, vec: &[f32]) -> Result<()> {
        let mut blob = Vec::with_capacity(vec.len() * 4);
        for v in vec {
            blob.extend_from_slice(&v.to_le_bytes());
        }
        self.conn.execute(
            "INSERT OR REPLACE INTO embeddings(chunk_id,model,dim,vec) VALUES(?,?,?,?)",
            params![chunk_id, model, vec.len() as i64, blob],
        )?;
        Ok(())
    }

    /// All embeddings for a model, joined with their chunk text.
    pub fn embeddings(&self, model: &str, limit: usize) -> Result<Vec<EmbeddedChunk>> {
        let mut st = self.conn.prepare(
            "SELECT e.chunk_id, c.path, c.heading, c.content, e.vec
             FROM embeddings e JOIN mem_chunks c ON c.id = e.chunk_id
             WHERE e.model = ? ORDER BY e.chunk_id ASC LIMIT ?",
        )?;
        let rows = st.query_map(params![model, limit as i64], |r| {
            let blob: Vec<u8> = r.get(4)?;
            let vec: Vec<f32> = blob
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect();
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, vec))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn embedding_count(&self, model: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM embeddings WHERE model = ?",
            params![model],
            |r| r.get(0),
        )?)
    }

    pub fn search_memory(&self, query: &str, limit: usize) -> Result<Vec<Value>> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|t| {
                t.chars()
                    .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                    .collect::<String>()
            })
            .filter(|t| !t.is_empty())
            .collect();
        if terms.is_empty() {
            return Ok(vec![]);
        }
        let expr = terms
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let mut st = self.conn.prepare(
            "SELECT path, heading, snippet(mem_fts, 2, '[', ']', '…', 16), rank
             FROM mem_fts WHERE mem_fts MATCH ? ORDER BY rank LIMIT ?",
        )?;
        let rows = st.query_map(params![expr, limit as i64], |r| {
            Ok(json!({
                "path": r.get::<_, String>(0)?,
                "heading": r.get::<_, String>(1)?,
                "snippet": r.get::<_, String>(2)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn memory_stats(&self) -> Result<(i64, i64)> {
        let chunks: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM mem_chunks", [], |r| r.get(0))?;
        let files: i64 =
            self.conn
                .query_row("SELECT COUNT(DISTINCT path) FROM mem_chunks", [], |r| {
                    r.get(0)
                })?;
        Ok((files, chunks))
    }

    pub fn counts(&self) -> Result<Value> {
        let sessions: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?;
        let runs: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))?;
        let actions: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM actions", [], |r| r.get(0))?;
        let pending: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM approvals WHERE state='pending'",
            [],
            |r| r.get(0),
        )?;
        let jobs: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM jobs WHERE enabled=1", [], |r| {
                    r.get(0)
                })?;
        Ok(json!({
            "sessions": sessions, "runs": runs, "actions": actions,
            "pending_approvals": pending, "jobs": jobs
        }))
    }

    // ---- token optimization ledger + CCR ----------------------------------
    pub fn record_saving(
        &mut self,
        kind: &str,
        detail: &str,
        before: u64,
        after: u64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO token_savings(ts,kind,detail,before_tokens,after_tokens) VALUES(?,?,?,?,?)",
            params![now(), kind, detail, before as i64, after as i64],
        )?;
        Ok(())
    }

    pub fn savings_stats(&self) -> Result<Value> {
        let (total_before, total_after, total_events): (i64, i64, i64) = self.conn.query_row(
            "SELECT COALESCE(SUM(before_tokens),0), COALESCE(SUM(after_tokens),0), COUNT(*) FROM token_savings",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut st = self.conn.prepare(
            "SELECT kind, COALESCE(SUM(before_tokens-after_tokens),0), COUNT(*) FROM token_savings GROUP BY kind ORDER BY 2 DESC",
        )?;
        let mut by_kind = serde_json::Map::new();
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (kind, saved, n) = row?;
            by_kind.insert(kind, json!({"saved": saved, "events": n}));
        }
        let mut st2 = self.conn.prepare(
            "SELECT ts,kind,detail,before_tokens,after_tokens FROM token_savings ORDER BY id DESC LIMIT 20",
        )?;
        let recent_rows = st2.query_map([], |r| {
            Ok(json!({
                "ts": r.get::<_, String>(0)?,
                "kind": r.get::<_, String>(1)?,
                "detail": r.get::<_, String>(2)?,
                "before": r.get::<_, i64>(3)?,
                "after": r.get::<_, i64>(4)?,
            }))
        })?;
        let recent: Vec<Value> = recent_rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let stored: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM headroom_store", [], |r| r.get(0))?;
        Ok(json!({
            "total_before": total_before,
            "total_after": total_after,
            "total_saved": total_before - total_after,
            "events": total_events,
            "by_kind": Value::Object(by_kind),
            "recent": recent,
            "ccr_stored": stored,
        }))
    }

    /// Store an original tool output for later retrieval; returns its id.
    /// Ids are content-hash based, so identical outputs share one entry.
    pub fn store_original(&mut self, tool: &str, original: &str) -> Result<String> {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(original.as_bytes());
        let digest = format!("{:x}", h.finalize());
        let id = format!("hr_{}", &digest[..10]);
        let tokens = ((original.len() as i64) + 3) / 4;
        self.conn.execute(
            "INSERT OR REPLACE INTO headroom_store(id,ts,tool,original,tokens) VALUES(?,?,?,?,?)",
            params![id, now(), tool, original, tokens],
        )?;
        // Bound the store: drop the oldest beyond 200 entries.
        self.conn.execute(
            "DELETE FROM headroom_store WHERE id IN (SELECT id FROM headroom_store ORDER BY ts ASC LIMIT -1 OFFSET 200)",
            [],
        )?;
        Ok(id)
    }

    pub fn retrieve_original(&self, id: &str) -> Result<Option<(String, String, String)>> {
        // Só o formato gerado pelo store (`hr_` + alfanuméricos) pode casar;
        // wildcard, substring, vazio ou qualquer outro formato nem toca o banco.
        let valid = id.strip_prefix("hr_").is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        if !valid {
            return Ok(None);
        }
        let row = self
            .conn
            .query_row(
                "SELECT tool, original, ts FROM headroom_store WHERE id = ?",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row)
    }

    // ---- remembered policy ------------------------------------------------
    pub fn remember_rule(&mut self, kind: &str, pattern: &str, decision: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO remembered_rules(kind,pattern,decision,created_at) VALUES(?,?,?,?)",
            params![kind, pattern, decision, now()],
        )?;
        Ok(())
    }

    pub fn remembered_rules(&self) -> Result<Vec<(String, String, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT kind,pattern,decision FROM remembered_rules ORDER BY id ASC")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn session_roundtrip_and_events() {
        let mut s = Store::open_memory().unwrap();
        let ses = s.create_session("test", "/tmp", "interactive").unwrap();
        s.append_turn(&ses.id, "user", "hello").unwrap();
        s.append_turn(&ses.id, "assistant", "hi").unwrap();
        let t = s.turns(&ses.id).unwrap();
        assert_eq!(t.len(), 2);
        let seq = s
            .append_event(&ses.id, "text.delta", &json!({"text":"x"}))
            .unwrap();
        let ev = s.events_since(Some(&ses.id), seq - 1, 10).unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "text.delta");
        assert_eq!(s.get_session(&ses.id).unwrap().unwrap().turn_count, 2);
    }

    #[test]
    fn approval_is_idempotent() {
        let mut s = Store::open_memory().unwrap();
        let ses = s.create_session("t", "/tmp", "interactive").unwrap();
        let act = s
            .create_action(
                "run_1",
                &ses.id,
                "shell.exec",
                "echo hi",
                &json!({}),
                "ask",
                "",
                "test",
            )
            .unwrap();
        let ap = s
            .create_approval(&act, &ses.id, "shell.exec", "echo hi")
            .unwrap();
        assert!(s
            .decide_approval(&ap.id, "approved", "cli", "once")
            .unwrap());
        assert!(!s.decide_approval(&ap.id, "denied", "cli", "once").unwrap());
        assert_eq!(s.approval(&ap.id).unwrap().unwrap().state, "approved");
    }

    #[test]
    fn memory_search_finds_chunk() {
        let mut s = Store::open_memory().unwrap();
        s.insert_memory_chunk(
            "notes.md",
            "Café",
            "o assistente prefere café forte",
            "sha1",
        )
        .unwrap();
        let hits = s.search_memory("café", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0]["snippet"].as_str().unwrap().contains("café"));
    }

    #[test]
    fn embeddings_roundtrip() {
        let mut s = Store::open_memory().unwrap();
        let id = s
            .insert_memory_chunk("n.md", "H", "conteúdo", "sha")
            .unwrap();
        s.store_embedding(id, "mock-embed", &[0.5, -1.25, 3.0])
            .unwrap();
        s.store_embedding(id, "other", &[9.0]).unwrap();
        let rows = s.embeddings("mock-embed", 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].3, "conteúdo");
        assert_eq!(rows[0].4, vec![0.5, -1.25, 3.0]);
        assert_eq!(s.embedding_count("mock-embed").unwrap(), 1);
        s.clear_memory().unwrap();
        assert_eq!(s.embedding_count("mock-embed").unwrap(), 0);
    }

    #[test]
    fn savings_ledger_and_ccr_roundtrip() {
        let mut s = Store::open_memory().unwrap();
        s.record_saving("headroom-native", "shell.exec", 10000, 250)
            .unwrap();
        s.record_saving("headroom-native", "fs.search", 4000, 1000)
            .unwrap();
        let stats = s.savings_stats().unwrap();
        assert_eq!(stats["total_saved"], 12750);
        assert_eq!(stats["events"], 2);
        assert_eq!(stats["by_kind"]["headroom-native"]["events"], 2);
        let id = s
            .store_original("shell.exec", "INFO x\n".repeat(100).as_str())
            .unwrap();
        assert!(id.starts_with("hr_"));
        let (tool, original, _ts) = s.retrieve_original(&id).unwrap().unwrap();
        assert_eq!(tool, "shell.exec");
        assert!(original.contains("INFO x"));
        // Same content -> same id (dedup).
        assert_eq!(s.store_original("shell.exec", &original).unwrap(), id);
        assert!(s.retrieve_original("hr_naoexiste").unwrap().is_none());
    }

    #[test]
    fn retrieve_original_rejeita_wildcard_e_substring() {
        let mut s = Store::open_memory().unwrap();
        let id = s
            .store_original("shell.exec", "segredo\n".repeat(50).as_str())
            .unwrap();
        let mut wildcard = id.clone();
        wildcard.replace_range(3..4, "_");
        // Substrings do id real (com e sem o prefixo) e wildcards do LIKE.
        let probes: Vec<String> = vec![
            "%".into(),
            "_".into(),
            "".into(),
            "hr_".into(),
            "hr_%".into(),
            format!("%{id}%"),
            format!("{id}%"),
            format!("{id}_"),
            wildcard,
            id[3..7].to_string(),
            id[..8].to_string(),
            id[3..].to_string(),
        ];
        for probe in &probes {
            assert!(
                s.retrieve_original(probe).unwrap().is_none(),
                "{probe:?} não deveria casar"
            );
        }
        // O id exato continua funcionando depois das sondas.
        let (tool, original, _) = s.retrieve_original(&id).unwrap().unwrap();
        assert_eq!(tool, "shell.exec");
        assert!(original.contains("segredo"));
    }

    #[test]
    fn jobs_become_due_once_and_reschedule() {
        let mut s = Store::open_memory().unwrap();
        let ses = s.create_session("t", "/tmp", "job").unwrap();
        s.add_job("nightly", &ses.id, 60, "summarize", "job")
            .unwrap();
        assert!(s.due_jobs(0).unwrap().is_empty());
        let due = s.due_jobs(chrono::Utc::now().timestamp() + 10_000).unwrap();
        assert_eq!(due.len(), 1);
        let due2 = s.due_jobs(chrono::Utc::now().timestamp() + 10_000).unwrap();
        assert!(due2.is_empty());
    }

    fn start(s: &mut Store, session: &str, request_id: Option<&str>) -> Result<String> {
        let (run, _, _) = s.begin_run(RunStart {
            session,
            prompt: "oi",
            stored_prompt: "oi",
            profile: "interactive",
            controller: Some("conn:1"),
            request_id,
            job_id: None,
        })?;
        Ok(run)
    }

    #[test]
    fn one_run_per_session_is_reserved_atomically() {
        let mut s = Store::open_memory().unwrap();
        let a = s.create_session("a", "/tmp", "interactive").unwrap();
        let b = s.create_session("b", "/tmp", "interactive").unwrap();
        let first = start(&mut s, &a.id, None).unwrap();
        let err = start(&mut s, &a.id, None).unwrap_err().to_string();
        assert!(err.contains("sessão ocupada"), "{err}");
        // A different session stays independent.
        let other = start(&mut s, &b.id, None).unwrap();
        assert_ne!(first, other);
        assert_eq!(
            s.running_run(&a.id).unwrap().as_deref(),
            Some(first.as_str())
        );
        assert_eq!(
            s.turns(&a.id).unwrap().len(),
            1,
            "one turn per accepted run"
        );
    }

    #[test]
    fn request_id_is_persisted_and_reused_ids_are_refused() {
        let mut s = Store::open_memory().unwrap();
        let ses = s.create_session("t", "/tmp", "interactive").unwrap();
        let run = start(&mut s, &ses.id, Some("req-1")).unwrap();
        let latest = s.latest_run(&ses.id).unwrap().unwrap();
        assert_eq!(latest["run_id"], json!(run));
        assert_eq!(latest["request_id"], json!("req-1"));
        s.finish_run(&run, "completed", "", 1, 1).unwrap();
        let err = start(&mut s, &ses.id, Some("req-1"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("request_id"), "{err}");
        assert!(start(&mut s, &ses.id, Some("req-2")).is_ok());
    }

    #[test]
    fn restart_reconciles_interrupted_runs_and_approvals() {
        let mut s = Store::open_memory().unwrap();
        let ses = s.create_session("t", "/tmp", "interactive").unwrap();
        let run = start(&mut s, &ses.id, None).unwrap();
        let action = s
            .create_action(
                &run,
                &ses.id,
                "shell.exec",
                "echo hi",
                &json!({}),
                "ask",
                "",
                "test",
            )
            .unwrap();
        let approval = s
            .create_approval(&action, &ses.id, "shell.exec", "echo hi")
            .unwrap();

        s.recover_interrupted().unwrap();

        assert_eq!(s.get_run(&run).unwrap().unwrap().status, "interrupted");
        assert!(s.pending_approvals(Some(&ses.id)).unwrap().is_empty());
        assert_eq!(s.approval(&approval.id).unwrap().unwrap().state, "denied");
        assert_eq!(s.action(&action).unwrap().unwrap().status, "interrupted");
        let events = s.events_since(Some(&ses.id), 0, 100).unwrap();
        assert!(events
            .iter()
            .any(|e| e.kind == "run.error" && e.payload["status"] == "interrupted"));
        // The session is free again for a new run.
        assert!(s.running_run(&ses.id).unwrap().is_none());
        assert!(start(&mut s, &ses.id, None).is_ok());
    }

    #[test]
    fn job_attempt_state_tracks_start_and_failure() {
        let mut s = Store::open_memory().unwrap();
        let ses = s.create_session("t", "/tmp", "job").unwrap();
        let job = s.add_job("nightly", &ses.id, 60, "p", "job").unwrap();
        let due = s.due_jobs(chrono::Utc::now().timestamp() + 10_000).unwrap();
        assert_eq!(due[0].last_attempt_status, "attempting");
        assert_eq!(due[0].last_run, "", "a due job is not a run");
        let job_id = due[0].id.clone();
        s.job_start_failed(&job_id, "sessão ocupada").unwrap();
        let listed = s.list_jobs().unwrap();
        assert_eq!(listed[0].last_attempt_status, "failed");
        assert!(listed[0].last_attempt_error.contains("ocupada"));
        assert!(listed[0].last_run.is_empty());

        // A real start records the attempt and the run.
        let due = s.due_jobs(chrono::Utc::now().timestamp() + 20_000).unwrap();
        assert_eq!(due.len(), 1);
        let run = s
            .begin_run(RunStart {
                session: &ses.id,
                prompt: "p",
                stored_prompt: "p",
                profile: "job",
                controller: None,
                request_id: None,
                job_id: Some(&job_id),
            })
            .unwrap()
            .0;
        let listed = s.list_jobs().unwrap();
        assert_eq!(listed[0].last_attempt_status, "started");
        assert!(!listed[0].last_run.is_empty());
        assert_eq!(job.id, listed[0].id);
        assert!(s.get_run(&run).unwrap().is_some());
    }

    #[test]
    fn compaction_cutoff_limits_the_next_window() {
        let mut s = Store::open_memory().unwrap();
        let ses = s.create_session("t", "/tmp", "interactive").unwrap();
        for i in 0..5 {
            s.append_turn(&ses.id, "user", &format!("u{i}")).unwrap();
            s.append_turn(&ses.id, "assistant", &format!("a{i}"))
                .unwrap();
        }
        let (run, turn, _) = s
            .begin_run(RunStart {
                session: &ses.id,
                prompt: "novo",
                stored_prompt: "novo",
                profile: "interactive",
                controller: None,
                request_id: None,
                job_id: None,
            })
            .unwrap();
        let (summary, window) = s.model_history(&ses.id, turn).unwrap();
        assert!(summary.is_empty());
        assert_eq!(window.len(), 10);
        // A legacy summary (no cutoff) is ignored rather than duplicated with the
        // full history the next run would send.
        s.set_summary(&ses.id, "resumo antigo").unwrap();
        let (summary, window) = s.model_history(&ses.id, turn).unwrap();
        assert!(summary.is_empty(), "legacy summary has no cutoff");
        assert_eq!(window.len(), 10);
        // A summary with a cutoff covers exactly the turns before it.
        s.complete_run(RunEnd {
            session: &ses.id,
            run_id: &run,
            status: "completed",
            error: "",
            text: "a5",
            tokens: (0, 0),
            summary: Some(("resumo", 6)),
            kind: "run.finished",
            payload: json!({}),
        })
        .unwrap();
        let (summary, window) = s.model_history(&ses.id, turn).unwrap();
        assert_eq!(summary, "resumo");
        assert_eq!(window.len(), 4, "turns 7..=10 only");
        assert_eq!(window[0].2, "u3");
    }
}

//! SQLite owner: sessions, runs, actions, approvals, events, audit, jobs and the
//! FTS5 index over knowledge files. Only the daemon opens this database.

use anyhow::{Context, Result};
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
CREATE TABLE IF NOT EXISTS mcp_tool_schemas(
  server TEXT NOT NULL,
  tool TEXT NOT NULL,
  schema_hash TEXT NOT NULL,
  schema_json TEXT NOT NULL,
  approved_at TEXT NOT NULL,
  PRIMARY KEY(server, tool)
);
"#;

/// (chunk_id, path, heading, content, vector)
pub type EmbeddedChunk = (i64, String, String, String, Vec<f32>);

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        let s = Self { conn };
        s.conn.execute_batch(SCHEMA)?;
        Ok(s)
    }

    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let s = Self { conn };
        s.conn.execute_batch(SCHEMA)?;
        Ok(s)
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
            "UPDATE sessions SET summary=?, updated_at=? WHERE id=?",
            params![summary, now(), session],
        )?;
        Ok(())
    }

    pub fn append_turn(&mut self, session: &str, role: &str, content: &str) -> Result<()> {
        let ts = now();
        self.conn.execute(
            "INSERT INTO turns(session_id,role,content,created_at) VALUES(?,?,?,?)",
            params![session, role, content, ts],
        )?;
        self.conn.execute(
            "UPDATE sessions SET updated_at=? WHERE id=?",
            params![ts, session],
        )?;
        Ok(())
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
    pub fn create_run(&mut self, session: &str, model: &str) -> Result<String> {
        let id = format!("run_{}", uuid::Uuid::new_v4().simple());
        self.conn.execute(
            "INSERT INTO runs(id,session_id,status,model,created_at) VALUES(?,?,?,?,?)",
            params![id, session, "running", model, now()],
        )?;
        Ok(id)
    }

    pub fn running_run(&self, session: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM runs WHERE session_id=? AND status='running' ORDER BY created_at DESC LIMIT 1",
                params![session],
                |r| r.get(0),
            )
            .optional()?)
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
        let ts = now();
        self.conn.execute(
            "INSERT INTO events(session_id,kind,payload,created_at) VALUES(?,?,?,?)",
            params![session, kind, payload.to_string(), ts],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(id)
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

    // ---- MCP schema review gate -------------------------------------------
    /// Marca `(server, tool)` com o hash do esquema revisado/aprovado pelo
    /// operador. Só a aprovação explícita (CLI/RPC) grava aqui; descoberta
    /// em `tools/list` nunca grava.
    pub fn mcp_approve_tool_schema(
        &mut self,
        server: &str,
        tool: &str,
        schema_hash: &str,
        schema: &Value,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO mcp_tool_schemas(server,tool,schema_hash,schema_json,approved_at) VALUES(?,?,?,?,?) \
             ON CONFLICT(server,tool) DO UPDATE SET schema_hash=excluded.schema_hash, schema_json=excluded.schema_json, approved_at=excluded.approved_at",
            params![server, tool, schema_hash, schema.to_string(), now()],
        )?;
        Ok(())
    }

    /// `(server, tool) -> schema_hash` aprovado mais recentemente.
    pub fn mcp_approved_schemas(&self) -> Result<std::collections::HashMap<(String, String), String>> {
        let mut st = self
            .conn
            .prepare("SELECT server,tool,schema_hash FROM mcp_tool_schemas")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (s, t, h) = row?;
            out.insert((s, t), h);
        }
        Ok(out)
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
        })
    }

    pub fn list_jobs(&self) -> Result<Vec<JobInfo>> {
        let mut st = self.conn.prepare(
            "SELECT id,name,session_id,interval_secs,prompt,profile,next_run_at,enabled,last_run FROM jobs ORDER BY name",
        )?;
        let rows = st.query_map([], |r| {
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
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn due_jobs(&mut self, now_ts: i64) -> Result<Vec<JobInfo>> {
        let jobs: Vec<JobInfo> = {
            let mut st = self.conn.prepare(
                "SELECT id,name,session_id,interval_secs,prompt,profile,next_run_at,enabled,last_run FROM jobs
                 WHERE enabled=1 AND next_run_at <= ? ORDER BY next_run_at ASC",
            )?;
            let rows = st.query_map(params![now_ts], |r| {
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
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for j in &jobs {
            let next = now_ts + j.interval_secs.max(5);
            self.conn.execute(
                "UPDATE jobs SET next_run_at=?, last_run=? WHERE id=?",
                params![next, now(), j.id],
            )?;
        }
        Ok(jobs)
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
        let row = self
            .conn
            .query_row(
                "SELECT tool, original, ts FROM headroom_store WHERE id = ? OR id LIKE ?",
                params![id, format!("%{id}%")],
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
}

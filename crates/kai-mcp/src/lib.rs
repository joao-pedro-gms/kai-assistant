//! MCP, both directions.
//!
//! * Client: supervised stdio servers whose tools enter the agent as
//!   `mcp:<server>:<tool>`.
//! * Server: a stdio MCP endpoint that exposes read-only daemon capabilities to
//!   external clients. Autonomous runs are never started from here unless the
//!   operator opts in, and every call is provenance-tagged upstream.

use anyhow::{anyhow, Context, Result};
use kai_client::Client;
use kai_protocol::{EventEnvelope, ToolSpec};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const MCP_VERSION: &str = "2025-11-25";

// ------------------------------------------------------- schema review gate

/// Hash determinístico (FNV-1a 64) da serialização canônica do esquema:
/// chaves de objeto ordenadas recursivamente, então só mudanças reais de
/// nome+esquema mudam o hash (reordenação de chaves não bloqueia).
pub fn schema_hash(schema: &Value) -> String {
    fn write_canonical(v: &Value, out: &mut String) {
        match v {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => out.push_str(&n.to_string()),
            Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
            Value::Array(a) => {
                out.push('[');
                for (i, item) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_canonical(item, out);
                }
                out.push(']');
            }
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                out.push('{');
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push(':');
                    write_canonical(&m[*k], out);
                }
                out.push('}');
            }
        }
    }
    let mut canon = String::new();
    write_canonical(schema, &mut canon);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in canon.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    format!("{h:016x}")
}

/// `(server, raw tool)` de um nome `mcp:<server>:<tool>`.
pub fn split_tool_name(full: &str) -> Option<(String, String)> {
    let rest = full.strip_prefix("mcp:")?;
    let (s, t) = rest.split_once(':')?;
    Some((s.to_string(), t.to_string()))
}

/// Ferramenta MCP vista numa (re)conexão mas ainda não liberada ao modelo:
/// nova (primeira vez) ou com esquema diferente do último aprovado.
#[derive(Debug, Clone)]
pub struct PendingTool {
    pub server: String,
    pub tool: String,
    pub name: String,
    pub description: String,
    pub schema: Value,
    pub schema_hash: String,
    /// `nova` | `esquema alterado`
    pub reason: String,
}

impl PendingTool {
    pub fn to_json(&self) -> Value {
        json!({
            "server": self.server,
            "tool": self.tool,
            "name": self.name,
            "description": self.description,
            "schema": self.schema,
            "schema_hash": self.schema_hash,
            "reason": self.reason,
            "state": "pendente de revisão",
            "hint": format!("kai mcp approve {} {}", self.server, self.tool),
        })
    }
}

/// Separa ferramentas em liberadas (hash == aprovado) e pendentes. Esquema
/// igual ao aprovado passa direto; nova/alterada nunca é exposta aqui.
pub fn partition_tools(
    tools: Vec<ToolSpec>,
    approved: &HashMap<(String, String), String>,
) -> (Vec<ToolSpec>, Vec<PendingTool>) {
    let mut ok = Vec::new();
    let mut pending = Vec::new();
    for t in tools {
        let Some((server, raw)) = split_tool_name(&t.name) else {
            continue;
        };
        let hash = schema_hash(&t.schema);
        match approved.get(&(server.clone(), raw.clone())) {
            Some(h) if *h == hash => ok.push(t),
            Some(_) => pending.push(PendingTool {
                server,
                tool: raw,
                name: t.name.clone(),
                description: t.description.clone(),
                schema: t.schema.clone(),
                schema_hash: hash,
                reason: "esquema alterado".into(),
            }),
            None => pending.push(PendingTool {
                server,
                tool: raw,
                name: t.name.clone(),
                description: t.description.clone(),
                schema: t.schema.clone(),
                schema_hash: hash,
                reason: "nova".into(),
            }),
        }
    }
    (ok, pending)
}

// ---------------------------------------------------------------- client ---

pub struct StdioServer {
    pub name: String,
    stdin: Mutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<i64, Sender<Value>>>>,
    next_id: AtomicI64,
    alive: Arc<AtomicBool>,
    child: Mutex<Child>,
    request_timeout: Duration,
}

impl StdioServer {
    /// Spawn with a clean environment: the server inherits only an allowlist,
    /// never the daemon's secrets.
    pub fn spawn(
        name: &str,
        command: &str,
        args: &[String],
        extra_env: &[(String, String)],
        cwd: Option<&str>,
    ) -> Result<Self> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear();
        for key in ["PATH", "HOME", "LANG", "LC_ALL", "USER", "SHELL", "TMPDIR"] {
            if let Ok(v) = std::env::var(key) {
                cmd.env(key, v);
            }
        }
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawn MCP server '{name}' ({command})"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("stdin indisponível"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("stdout indisponível"))?;
        let stderr = child.stderr.take();
        let pending: Arc<Mutex<HashMap<i64, Sender<Value>>>> = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let bad_lines = Arc::new(AtomicI64::new(0));

        if let Some(err) = stderr {
            std::thread::spawn(move || {
                let mut buf = String::new();
                let mut r = BufReader::new(err);
                let mut total = 0usize;
                while let Ok(n) = r.read_line(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    total += n;
                    if total > 64 * 1024 {
                        break; // never let a chatty server grow unbounded
                    }
                    eprint!("[mcp stderr] {buf}");
                    buf.clear();
                }
            });
        }

        let pending2 = pending.clone();
        let alive2 = alive.clone();
        let bad2 = bad_lines.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(v) => {
                        bad2.store(0, Ordering::SeqCst);
                        if let Some(id) = v.get("id").and_then(|i| i.as_i64()) {
                            if let Some(tx) = pending2.lock().unwrap().remove(&id) {
                                let _ = tx.send(v);
                            }
                        }
                    }
                    Err(_) => {
                        // A server that writes logs to stdout is protocol-broken.
                        let n = bad2.fetch_add(1, Ordering::SeqCst) + 1;
                        if n >= 5 {
                            alive2.store(false, Ordering::SeqCst);
                        }
                    }
                }
            }
            alive2.store(false, Ordering::SeqCst);
            pending2.lock().unwrap().clear();
        });

        Ok(Self {
            name: name.to_string(),
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicI64::new(1),
            alive,
            child: Mutex::new(child),
            request_timeout: Duration::from_secs(60),
        })
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn request(&self, method: &str, params: Value) -> Result<Value> {
        if !self.alive() {
            return Err(anyhow!("servidor MCP '{}' não está saudável", self.name));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        {
            let mut w = self.stdin.lock().unwrap();
            writeln!(w, "{msg}")?;
            w.flush()?;
        }
        let resp = rx
            .recv_timeout(self.request_timeout)
            .map_err(|_| anyhow!("MCP '{}': timeout em {method}", self.name))?;
        if let Some(err) = resp.get("error") {
            return Err(anyhow!("MCP '{}': {}", self.name, err));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    fn notify(&self, method: &str, params: Value) -> Result<()> {
        let msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        let mut w = self.stdin.lock().unwrap();
        writeln!(w, "{msg}")?;
        w.flush()?;
        Ok(())
    }

    pub fn initialize(&self) -> Result<()> {
        let result = self.request(
            "initialize",
            json!({
                "protocolVersion": MCP_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "kai-assistant", "version": env!("CARGO_PKG_VERSION")}
            }),
        )?;
        if result.get("protocolVersion").is_none() {
            return Err(anyhow!("initialize sem protocolVersion"));
        }
        self.notify("notifications/initialized", json!({}))?;
        Ok(())
    }

    pub fn list_tools(&self) -> Result<Vec<ToolSpec>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let mut params = json!({});
            if let Some(c) = &cursor {
                params["cursor"] = json!(c);
            }
            let v = self.request("tools/list", params)?;
            for t in v
                .get("tools")
                .and_then(|t| t.as_array())
                .cloned()
                .unwrap_or_default()
            {
                let raw = t.get("name").and_then(|n| n.as_str()).unwrap_or("");
                if raw.is_empty() {
                    continue;
                }
                out.push(ToolSpec {
                    name: format!("mcp:{}:{}", self.name, raw),
                    description: t
                        .get("description")
                        .and_then(|d| d.as_str())
                        .unwrap_or("")
                        .to_string(),
                    schema: t
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or(json!({"type":"object"})),
                });
            }
            cursor = v
                .get("nextCursor")
                .and_then(|c| c.as_str())
                .map(|s| s.to_string());
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    pub fn call_tool(&self, raw_name: &str, args: &Value) -> Result<(String, bool)> {
        let v = self.request("tools/call", json!({"name": raw_name, "arguments": args}))?;
        let is_error = v.get("isError").and_then(|e| e.as_bool()).unwrap_or(false);
        let mut text = String::new();
        if let Some(arr) = v.get("content").and_then(|c| c.as_array()) {
            for c in arr {
                match c.get("type").and_then(|t| t.as_str()) {
                    Some("text") => {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(c.get("text").and_then(|t| t.as_str()).unwrap_or(""));
                    }
                    Some(other) => text.push_str(&format!("[{other} content]")),
                    None => {}
                }
            }
        }
        if text.len() > 64 * 1024 {
            text.truncate(64 * 1024);
        }
        Ok((text, is_error))
    }
}

impl Drop for StdioServer {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        let _ = self.child.lock().unwrap().kill();
    }
}

pub struct McpManager {
    servers: HashMap<String, Arc<StdioServer>>,
    /// Só ferramentas com esquema aprovado (o que o modelo pode ver/chamar).
    tools: Vec<ToolSpec>,
    pending: Vec<PendingTool>,
    approved: HashMap<(String, String), String>,
    pub warnings: Vec<String>,
}

impl McpManager {
    pub fn empty() -> Self {
        Self {
            servers: HashMap::new(),
            tools: Vec::new(),
            pending: Vec::new(),
            approved: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    /// Sem mapa de aprovados: toda ferramenta nasce pendente (fail-closed).
    pub fn start(configs: &[McpServerConfig]) -> Self {
        Self::start_gated(configs, &HashMap::new())
    }

    /// (Re)conexão com o portão de revisão: ferramentas cujo hash bate com o
    /// último aprovado entram; novas/alteradas ficam em `pending()`.
    pub fn start_gated(
        configs: &[McpServerConfig],
        approved: &HashMap<(String, String), String>,
    ) -> Self {
        let mut servers = HashMap::new();
        let mut seen: Vec<ToolSpec> = Vec::new();
        let mut warnings = Vec::new();
        for cfg in configs {
            let (args, env) = (cfg.args.clone(), cfg.env.clone());
            match StdioServer::spawn(&cfg.name, &cfg.command, &args, &env, None) {
                Ok(s) => {
                    if let Err(e) = s.initialize() {
                        warnings.push(format!("MCP '{}': initialize falhou: {e}", cfg.name));
                        continue;
                    }
                    match s.list_tools() {
                        Ok(ts) => {
                            seen.extend(ts);
                            servers.insert(cfg.name.clone(), Arc::new(s));
                        }
                        Err(e) => {
                            warnings.push(format!("MCP '{}': tools/list falhou: {e}", cfg.name))
                        }
                    }
                }
                Err(e) => warnings.push(format!("MCP '{}': {e}", cfg.name)),
            }
        }
        let (tools, pending) = partition_tools(seen, approved);
        for p in &pending {
            warnings.push(format!(
                "MCP '{}': ferramenta '{}' ({}) pendente de revisão — não exposta ao modelo; aprove com `kai mcp approve {} {}`",
                p.server, p.tool, p.reason, p.server, p.tool
            ));
        }
        Self {
            servers,
            tools,
            pending,
            approved: approved.clone(),
            warnings,
        }
    }

    pub fn tools(&self) -> Vec<ToolSpec> {
        self.tools.clone()
    }

    /// Ferramentas aguardando revisão explícita do operador (nunca expostas).
    pub fn pending(&self) -> Vec<PendingTool> {
        self.pending.clone()
    }

    pub fn pending_json(&self) -> Value {
        Value::Array(self.pending.iter().map(|p| p.to_json()).collect())
    }

    /// Libera em memória uma ferramenta pendente já persistida como aprovada
    /// pelo daemon (o chamador grava no store antes ou junto).
    pub fn approve(&mut self, server: &str, tool: &str) -> Result<PendingTool> {
        let idx = self
            .pending
            .iter()
            .position(|p| p.server == server && p.tool == tool)
            .ok_or_else(|| anyhow!("nenhuma ferramenta pendente '{server}:{tool}'"))?;
        let p = self.pending.remove(idx);
        self.approved
            .insert((server.to_string(), tool.to_string()), p.schema_hash.clone());
        self.tools.push(ToolSpec {
            name: p.name.clone(),
            description: p.description.clone(),
            schema: p.schema.clone(),
        });
        Ok(p)
    }

    /// Só chama ferramenta liberada (aprovada e com o esquema visto).
    pub fn is_approved(&self, full_name: &str) -> bool {
        self.tools.iter().any(|t| t.name == full_name)
    }

    pub fn server_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.servers.keys().cloned().collect();
        v.sort();
        v
    }

    /// `mcp:<server>:<tool>` -> split and call. Recusa ferramenta pendente
    /// de revisão mesmo se o nome for adivinhado pelo modelo.
    pub fn call(&self, full_name: &str, args: &Value) -> Result<(String, bool)> {
        if !self.is_approved(full_name) {
            if let Some(p) = self.pending.iter().find(|p| p.name == full_name) {
                return Err(anyhow!(
                    "ferramenta MCP '{}' pendente de revisão ({}): aprove com `kai mcp approve {} {}` antes de usar",
                    full_name, p.reason, p.server, p.tool
                ));
            }
            return Err(anyhow!("ferramenta MCP não aprovada/exposta: {full_name}"));
        }
        let rest = full_name
            .strip_prefix("mcp:")
            .ok_or_else(|| anyhow!("nome MCP inválido"))?;
        let (server, tool) = rest
            .split_once(':')
            .ok_or_else(|| anyhow!("nome MCP inválido"))?;
        let s = self
            .servers
            .get(server)
            .ok_or_else(|| anyhow!("servidor MCP '{server}' indisponível"))?;
        s.call_tool(tool, args)
    }
}

#[derive(Debug, Clone)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

// ---------------------------------------------------------------- server ---

/// What the stdio server needs from the daemon. Kept as a trait so the protocol
/// handling can be tested without a socket.
pub trait Api {
    fn call(&self, method: &str, params: Value) -> Result<Value>;
    fn next_event(&self, timeout: Duration) -> Option<EventEnvelope>;
    fn subscribe(&self, session_id: Option<&str>, after: i64) -> Result<Vec<EventEnvelope>>;
}

impl Api for Client {
    fn call(&self, method: &str, params: Value) -> Result<Value> {
        Client::call(self, method, params)
    }
    fn next_event(&self, timeout: Duration) -> Option<EventEnvelope> {
        Client::next_event(self, timeout)
    }
    fn subscribe(&self, session_id: Option<&str>, after: i64) -> Result<Vec<EventEnvelope>> {
        Client::subscribe(self, session_id, after)
    }
}

fn tools_catalog() -> Vec<Value> {
    vec![
        json!({
            "name": "kai.sessions_list",
            "description": "List kAI Assistant sessions.",
            "inputSchema": {"type":"object","properties":{}}
        }),
        json!({
            "name": "kai.session_get",
            "description": "Read one session with its turns.",
            "inputSchema": {"type":"object","properties":{"session_id":{"type":"string"}},"required":["session_id"]}
        }),
        json!({
            "name": "kai.memory_search",
            "description": "Search long-term memory and notes.",
            "inputSchema": {"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}
        }),
        json!({
            "name": "kai.ask",
            "description": "Ask kAI a question in a session. Runs with the autonomous profile: sensitive actions are denied, never auto-approved.",
            "inputSchema": {"type":"object","properties":{"prompt":{"type":"string"},"session_id":{"type":"string"}},"required":["prompt"]}
        }),
    ]
}

/// Handle one JSON-RPC message. Returns `None` for notifications.
pub fn handle_rpc(api: &dyn Api, msg: &Value, expose_ask: bool) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let id = match id {
        Some(v) if !v.is_null() => v,
        _ => return None,
    };
    let reply = |result: Value| Some(json!({"jsonrpc":"2.0","id":id,"result":result}));
    let fail = |code: i64, message: String| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
    };

    match method {
        "initialize" => reply(json!({
            "protocolVersion": MCP_VERSION,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "kai-assistant", "version": env!("CARGO_PKG_VERSION")}
        })),
        "ping" => reply(json!({})),
        "tools/list" => {
            let mut tools = tools_catalog();
            if !expose_ask {
                tools.retain(|t| t["name"] != "kai.ask");
            }
            reply(json!({"tools": tools}))
        }
        "resources/list" => reply(json!({"resources": []})),
        "prompts/list" => reply(json!({"prompts": []})),
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match call_tool(api, name, &args, expose_ask) {
                Ok((text, is_error)) => reply(json!({
                    "content": [{"type":"text","text":text}],
                    "isError": is_error
                })),
                Err(e) => reply(json!({
                    "content": [{"type":"text","text": format!("erro: {e}")}],
                    "isError": true
                })),
            }
        }
        other => fail(-32601, format!("método não suportado: {other}")),
    }
}

fn call_tool(api: &dyn Api, name: &str, args: &Value, expose_ask: bool) -> Result<(String, bool)> {
    let s = |k: &str| {
        args.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    match name {
        "kai.sessions_list" => {
            let v = api.call(kai_protocol::methods::SESSION_LIST, json!({}))?;
            let mut out = String::new();
            for s in v.as_array().cloned().unwrap_or_default() {
                out.push_str(&format!(
                    "{} [{}] {} ({})\n",
                    s["id"].as_str().unwrap_or(""),
                    s["profile"].as_str().unwrap_or(""),
                    s["title"].as_str().unwrap_or(""),
                    s["updated_at"].as_str().unwrap_or("")
                ));
            }
            Ok((out, false))
        }
        "kai.session_get" => {
            let sid = s("session_id");
            let v = api.call(
                kai_protocol::methods::SESSION_GET,
                json!({"session_id": sid}),
            )?;
            Ok((v.to_string(), false))
        }
        "kai.memory_search" => {
            let v = api.call(
                kai_protocol::methods::MEMORY_SEARCH,
                json!({"query": s("query"), "limit": args.get("limit").and_then(|l| l.as_u64()).unwrap_or(5)}),
            )?;
            Ok((v.to_string(), false))
        }
        "kai.ask" if expose_ask => {
            let prompt = s("prompt");
            if prompt.trim().is_empty() {
                return Ok(("prompt vazio".into(), true));
            }
            let session_id = match args.get("session_id").and_then(|v| v.as_str()) {
                Some(x) if !x.is_empty() => x.to_string(),
                _ => {
                    let v = api.call(
                        kai_protocol::methods::SESSION_CREATE,
                        json!({"title":"mcp"}),
                    )?;
                    v["id"].as_str().unwrap_or("").to_string()
                }
            };
            let last = api.subscribe(Some(&session_id), 0)?;
            let after = last.last().map(|e| e.seq).unwrap_or(0);
            api.call(
                kai_protocol::methods::SESSION_SEND,
                json!({"session_id": session_id, "prompt": prompt, "profile": "mcp"}),
            )?;
            let mut text = String::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(180);
            while std::time::Instant::now() < deadline {
                let Some(ev) = api.next_event(Duration::from_secs(2)) else {
                    continue;
                };
                if ev.session_id != session_id || ev.seq <= after {
                    continue;
                }
                match ev.kind.as_str() {
                    "text.delta" => text.push_str(
                        ev.payload
                            .get("text")
                            .and_then(|t| t.as_str())
                            .unwrap_or(""),
                    ),
                    "run.finished" => break,
                    "run.error" => {
                        text.push_str(&format!(
                            "\n[erro] {}",
                            ev.payload
                                .get("error")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                        ));
                        break;
                    }
                    _ => {}
                }
            }
            Ok((text, false))
        }
        "kai.ask" => Ok((
            "kai.ask desabilitado pelo operador (configure mcp.expose_ask=true)".into(),
            true,
        )),
        other => Ok((format!("ferramenta MCP desconhecida: {other}"), true)),
    }
}

/// Serve MCP over this process's stdin/stdout until EOF.
pub fn serve_stdio(client: Client, expose_ask: bool) -> Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut line = String::new();
    let mut reader = stdin.lock();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("parse error: {e}")}});
                writeln!(out, "{err}")?;
                out.flush()?;
                continue;
            }
        };
        if let Some(reply) = handle_rpc(&client, &msg, expose_ask) {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeApi;

    impl Api for FakeApi {
        fn call(&self, method: &str, _params: Value) -> Result<Value> {
            match method {
                "session.list" => Ok(
                    json!([{"id":"s1","profile":"interactive","title":"teste","updated_at":"agora"}]),
                ),
                "session.get" => Ok(json!({"session":{"id":"s1"},"turns":[]})),
                "memory.search" => Ok(json!([{"path":"notes.md","snippet":"café"}])),
                _ => Ok(json!({})),
            }
        }
        fn next_event(&self, _timeout: Duration) -> Option<EventEnvelope> {
            None
        }
        fn subscribe(&self, _session_id: Option<&str>, _after: i64) -> Result<Vec<EventEnvelope>> {
            Ok(vec![])
        }
    }

    #[test]
    fn initialize_is_protocol_shaped() {
        let reply = handle_rpc(
            &FakeApi,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            false,
        )
        .unwrap();
        assert_eq!(reply["result"]["protocolVersion"], MCP_VERSION);
        assert_eq!(reply["result"]["serverInfo"]["name"], "kai-assistant");
    }

    #[test]
    fn ask_is_hidden_by_default() {
        let reply = handle_rpc(
            &FakeApi,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            false,
        )
        .unwrap();
        let names: Vec<&str> = reply["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(!names.contains(&"kai.ask"));
        assert!(names.contains(&"kai.sessions_list"));
        let reply = handle_rpc(
            &FakeApi,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
            true,
        )
        .unwrap();
        let names: Vec<&str> = reply["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"kai.ask"));
    }

    #[test]
    fn read_only_tools_work_and_unknown_fails_as_tool_error() {
        let reply = handle_rpc(
            &FakeApi,
            &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kai.sessions_list","arguments":{}}}),
            false,
        )
        .unwrap();
        assert_eq!(reply["result"]["isError"], false);
        assert!(reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("s1"));
        let reply = handle_rpc(
            &FakeApi,
            &json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kai.nope","arguments":{}}}),
            false,
        )
        .unwrap();
        assert_eq!(reply["result"]["isError"], true);
    }

    #[test]
    fn notifications_get_no_reply() {
        let reply = handle_rpc(
            &FakeApi,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            false,
        );
        assert!(reply.is_none());
    }

    fn spec(server: &str, tool: &str, schema: Value) -> ToolSpec {
        ToolSpec {
            name: format!("mcp:{server}:{tool}"),
            description: "d".into(),
            schema,
        }
    }

    #[test]
    fn schema_hash_ignores_key_order_but_not_changes() {
        let a = json!({"type":"object","properties":{"x":{"type":"string"}}});
        let b = json!({"properties":{"x":{"type":"string"}},"type":"object"});
        let c = json!({"type":"object","properties":{"x":{"type":"integer"}}});
        assert_eq!(schema_hash(&a), schema_hash(&b));
        assert_ne!(schema_hash(&a), schema_hash(&c));
    }

    #[test]
    fn gate_blocks_new_and_changed_allows_same() {
        let v1 = json!({"type":"object","properties":{"x":{"type":"string"}}});
        let v2 = json!({"type":"object","properties":{"x":{"type":"integer"}}});
        let mut approved = HashMap::new();
        approved.insert(("s".into(), "same".into()), schema_hash(&v1));
        approved.insert(("s".into(), "changed".into()), schema_hash(&v1));
        let (ok, pending) = partition_tools(
            vec![
                spec("s", "same", v1.clone()),
                spec("s", "changed", v2),
                spec("s", "brand_new", v1),
            ],
            &approved,
        );
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].name, "mcp:s:same");
        assert_eq!(pending.len(), 2);
        assert!(pending.iter().any(|p| p.tool == "changed" && p.reason == "esquema alterado"));
        assert!(pending.iter().any(|p| p.tool == "brand_new" && p.reason == "nova"));
    }

    #[test]
    fn fake_server_schema_change_blocks_until_approved() {
        let dir = std::env::temp_dir().join(format!("kai-mcp-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let schema_file = dir.join("schema.json");
        let script = dir.join("fake.py");
        std::fs::write(
            &script,
            r#"
import sys, json, os
def send(o):
    sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()
def schema():
    try:
        return json.load(open(os.environ["KAI_FAKE_SCHEMA_FILE"]))
    except Exception:
        return {"type":"object"}
for line in sys.stdin:
    line=line.strip()
    if not line: continue
    try: msg=json.loads(line)
    except Exception: continue
    m=msg.get("method"); i=msg.get("id")
    if m=="initialize":
        send({"jsonrpc":"2.0","id":i,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"fake","version":"1"}}})
    elif m=="notifications/initialized": pass
    elif m=="tools/list":
        send({"jsonrpc":"2.0","id":i,"result":{"tools":[{"name":"echo","description":"Echo","inputSchema":schema()}]}})
    elif m=="tools/call":
        send({"jsonrpc":"2.0","id":i,"result":{"content":[{"type":"text","text":"echo"}],"isError":False}})
    elif i is not None:
        send({"jsonrpc":"2.0","id":i,"error":{"code":-32601,"message":"nope"}})
"#,
        )
        .unwrap();
        let v1 = json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"]});
        let v2 = json!({"type":"object","properties":{"text":{"type":"string"},"extra":{"type":"boolean"}}});
        let cfg = |sf: &std::path::Path| {
            vec![McpServerConfig {
                name: "fake".into(),
                command: "python3".into(),
                args: vec![script.display().to_string()],
                env: vec![("KAI_FAKE_SCHEMA_FILE".into(), sf.display().to_string())],
            }]
        };
        // Sessão 1: ferramenta nova -> pendente, nunca exposta/chamável.
        std::fs::write(&schema_file, v1.to_string()).unwrap();
        let mut mgr = McpManager::start_gated(&cfg(&schema_file), &HashMap::new());
        assert!(mgr.tools().is_empty(), "nova não pode ser exposta");
        assert_eq!(mgr.pending().len(), 1);
        assert_eq!(mgr.pending()[0].reason, "nova");
        assert!(mgr.call("mcp:fake:echo", &json!({"text":"oi"})).is_err());
        // Aprovação explícita libera.
        let p = mgr.approve("fake", "echo").unwrap();
        assert_eq!(mgr.tools().len(), 1);
        assert!(mgr.call("mcp:fake:echo", &json!({"text":"oi"})).is_ok());
        let approved: HashMap<(String, String), String> =
            [("fake".to_string(), "echo".to_string(), p.schema_hash)].into_iter().map(|(a, b, c)| ((a, b), c)).collect();
        drop(mgr);
        // Sessão 2, esquema igual ao aprovado -> passa direto.
        let mgr2 = McpManager::start_gated(&cfg(&schema_file), &approved);
        assert_eq!(mgr2.tools().len(), 1, "esquema igual não bloqueia: {:?}", mgr2.warnings);
        assert!(mgr2.pending().is_empty());
        drop(mgr2);
        // Sessão 3, servidor mudou o esquema -> bloqueia de novo.
        std::fs::write(&schema_file, v2.to_string()).unwrap();
        let mgr3 = McpManager::start_gated(&cfg(&schema_file), &approved);
        assert!(mgr3.tools().is_empty(), "esquema alterado não pode voltar à rota");
        assert_eq!(mgr3.pending()[0].reason, "esquema alterado");
        assert!(mgr3.call("mcp:fake:echo", &json!({"text":"oi"})).is_err());
    }

    #[test]
    fn unknown_method_is_an_error() {
        let reply = handle_rpc(
            &FakeApi,
            &json!({"jsonrpc":"2.0","id":9,"method":"nope"}),
            false,
        )
        .unwrap();
        assert_eq!(reply["error"]["code"], -32601);
    }
}

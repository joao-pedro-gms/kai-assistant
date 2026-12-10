//! The MCP client direction: a real stdio server process, supervised by the
//! daemon, exposed to the model as `mcp:<server>:<tool>` and governed by policy.

use kai_client::Client;
use kai_daemon::app::App;
use kai_daemon::config::{Config, McpServerCfg, MemoryCfg, ProviderCfg};
use kai_daemon::server;
use kai_protocol::{methods, EventEnvelope, SessionInfo};
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SERVER_PY: &str = r#"
import sys, json
def send(o):
    sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()
for line in sys.stdin:
    line=line.strip()
    if not line: continue
    try: msg=json.loads(line)
    except Exception: continue
    m=msg.get("method"); i=msg.get("id")
    if m=="initialize":
        send({"jsonrpc":"2.0","id":i,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}}})
    elif m=="notifications/initialized": pass
    elif m=="tools/list":
        send({"jsonrpc":"2.0","id":i,"result":{"tools":[{"name":"echo","description":"Echo text","inputSchema":{"type":"object","properties":{"text":{"type":"string"}}}}]}})
    elif m=="tools/call":
        args=msg.get("params",{}).get("arguments",{}) or {}
        send({"jsonrpc":"2.0","id":i,"result":{"content":[{"type":"text","text":"echo: "+str(args.get("text",""))}],"isError":False}})
    elif m=="ping":
        send({"jsonrpc":"2.0","id":i,"result":{}})
    elif i is not None:
        send({"jsonrpc":"2.0","id":i,"error":{"code":-32601,"message":"nope"}})
"#;

#[test]
fn mcp_tool_is_discovered_called_and_governed() {
    let dir: PathBuf = std::env::temp_dir().join(format!("kai-e2e-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    std::fs::create_dir_all(dir.join("memory")).unwrap();
    std::fs::create_dir_all(dir.join("skills")).unwrap();
    let script = dir.join("server.py");
    std::fs::write(&script, SERVER_PY).unwrap();

    let cfg = Config {
        workspace: Some(dir.join("ws").display().to_string()),
        providers: vec![ProviderCfg {
            name: "mock".into(),
            kind: "mock".into(),
            base_url: None,
            api_key: None,
            model: Some("mock".into()),
            include_usage: None,
            referer: None,
            title: None,
            routing: None,
            auth: None,
            headers: Default::default(),
            models: vec![],
        }],
        memory: MemoryCfg {
            dirs: vec![dir.join("memory").display().to_string()],
            skills_dir: Some(dir.join("skills").display().to_string()),
            watch_secs: 3600,
            embedding_provider: None,
            embedding_model: None,
            rerank_provider: None,
            rerank_model: None,
        },
        mcp_servers: vec![McpServerCfg {
            name: "fake".into(),
            command: "python3".into(),
            args: vec![script.display().to_string()],
            env: Default::default(),
        }],
        ..Default::default()
    };
    let socket = dir.join("daemon.sock");
    let app = App::new(cfg, socket.clone(), dir.join("kai.db")).unwrap();
    let app2 = app.clone();
    let sock = socket.clone();
    std::thread::spawn(move || {
        let _ = server::serve(app2, sock);
    });
    let mut client = None;
    for _ in 0..100 {
        if let Ok(c) = Client::connect(&socket) {
            client = Some(c);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let client = client.expect("daemon");
    let call = |m: &str, p: serde_json::Value| client.call(m, p).unwrap();

    // Portão de revisão: ferramenta nova nasce pendente, não exposta.
    let pending = call(methods::MCP_TOOLS_PENDING, json!({}));
    let pend_names: Vec<String> = pending
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(pend_names.contains(&"mcp:fake:echo".to_string()), "{pend_names:?}");
    let before = call(methods::TOOL_LIST, json!({}));
    let before_names: Vec<String> = before
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(!before_names.contains(&"mcp:fake:echo".to_string()), "pendente vazou para a rota: {before_names:?}");
    // Aprovação explícita do operador libera.
    call(
        methods::MCP_APPROVE_TOOL,
        json!({"server": "fake", "tool": "echo"}),
    );

    let tools = call(methods::TOOL_LIST, json!({}));
    let names: Vec<String> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(names.contains(&"mcp:fake:echo".to_string()), "{names:?}");

    let s: SessionInfo =
        serde_json::from_value(call(methods::SESSION_CREATE, json!({"title":"mcp"}))).unwrap();
    call(
        methods::SESSION_SEND,
        json!({"session_id": s.id, "prompt": "MCP: olá mcp"}),
    );

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut events: Vec<EventEnvelope> = Vec::new();
    loop {
        assert!(Instant::now() < deadline, "timeout: {events:?}");
        let Some(ev) = client.next_event(Duration::from_secs(5)) else {
            continue;
        };
        if ev.session_id != s.id {
            continue;
        }
        match ev.kind.as_str() {
            "approval.requested" => {
                let id = ev.payload["approval_id"].as_str().unwrap().to_string();
                call(
                    methods::APPROVAL_DECIDE,
                    json!({"approval_id": id, "decision": "approve", "scope": "once"}),
                );
            }
            "run.finished" | "run.error" => {
                events.push(ev);
                break;
            }
            _ => {}
        }
        events.push(ev);
    }
    assert_eq!(
        events.last().unwrap().kind,
        "run.finished",
        "{:?}",
        events.last()
    );
    let result = events
        .iter()
        .find(|e| e.kind == "tool.result")
        .expect("tool.result");
    assert!(
        result.payload["output"]
            .as_str()
            .unwrap()
            .contains("echo: olá mcp"),
        "{:?}",
        result.payload
    );
}

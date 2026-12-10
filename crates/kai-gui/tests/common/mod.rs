//! Utilitários compartilhados pelos testes de comportamento da GUI.
#![allow(dead_code)]

use i_slint_backend_testing::ElementHandle;
use slint::ComponentHandle;

thread_local! {
    static READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static NEXT_SEQ: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// Inicia o backend de testes do Slint uma vez por thread.
pub fn init() {
    READY.with(|r| {
        if !r.get() {
            i_slint_backend_testing::init_no_event_loop();
            r.set(true);
        }
    });
}

/// Aciona o controle com esse rótulo acessível (como o Orca ou um clique faria).
pub fn press(ui: &impl i_slint_backend_testing::ElementRoot, label: &str) {
    let found: Vec<_> = ElementHandle::find_by_accessible_label(ui, label).collect();
    assert!(!found.is_empty(), "controle '{label}' não encontrado");
    found[0].invoke_accessible_default_action();
}

pub fn exists(ui: &impl i_slint_backend_testing::ElementRoot, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .is_some()
}

/// Preenche o campo com esse rótulo acessível.
pub fn type_into(ui: &impl i_slint_backend_testing::ElementRoot, label: &str, text: &str) {
    let found: Vec<_> = ElementHandle::find_by_accessible_label(ui, label)
        .filter(|e| e.accessible_value().is_some())
        .collect();
    assert!(!found.is_empty(), "campo '{label}' não encontrado");
    found[0].set_accessible_value(text);
}

pub fn sized<T: ComponentHandle>(ui: &T, width: f32) {
    ui.window().set_size(slint::LogicalSize::new(width, 800.0));
}

// ---------------------------------------------------------------- harness --

use kai_gui::backend::{FakeBackend, Inbound};
use kai_gui::sound::{RecordingSound, Sfx};
use kai_gui::ui::AppWindow;
use kai_gui::Ctx;
use serde_json::{json, Value};
use std::rc::Rc;

/// Janela real + controlador real + daemon falso.
pub struct H {
    pub ui: AppWindow,
    pub ctx: Rc<Ctx>,
    pub fake: Rc<FakeBackend>,
    pub sounds: Rc<RecordingSound>,
}

impl H {
    pub fn new() -> Self {
        init();
        let ui = AppWindow::new().unwrap();
        sized(&ui, 1300.0);
        let fake = Rc::new(FakeBackend::default());
        let sounds = Rc::new(RecordingSound::default());
        let ctx = Ctx::new(
            &ui,
            Box::new(fake.clone()),
            Box::new(sounds.clone()),
            kai_gui::prefs::Prefs::ephemeral(),
        );
        kai_gui::wire(&ctx);
        Self {
            ui,
            ctx,
            fake,
            sounds,
        }
    }

    /// Responde todas as chamadas pendentes (inclusive as que as respostas geram).
    pub fn settle(&self) {
        let mut guard = 0;
        while let Some(reply) = self.fake.next_reply() {
            self.ctx.handle(reply);
            guard += 1;
            assert!(guard < 500, "laço de chamadas sem fim");
        }
    }

    pub fn connect(&self) {
        self.ctx.handle(Inbound::Connected);
        self.settle();
    }

    /// Evento ao vivo; `seq` cresce como no daemon, para a deduplicação funcionar.
    pub fn event(&self, session: &str, kind: &str, payload: Value) {
        let seq = NEXT_SEQ.with(|s| {
            s.set(s.get() + 1);
            s.get()
        });
        self.ctx
            .handle(Inbound::Event(kai_protocol::EventEnvelope::new(
                seq,
                session,
                kind,
                payload,
                "2026-12-09T10:00:00Z",
            )));
    }

    /// Resposta pronta do daemon, para simular atraso/ordem fora do normal.
    pub fn reply(&self, tag: &str, result: Result<Value, String>) {
        self.ctx.handle(Inbound::Reply {
            tag: tag.to_string(),
            result,
        });
    }

    pub fn played(&self) -> Vec<Sfx> {
        self.sounds.played.borrow().clone()
    }
}

/// Respostas plausíveis do daemon para as chamadas de inicialização.
pub fn daemon_with_session() -> impl Fn(&kai_gui::backend::Call) -> Result<Value, String> {
    |c| {
        Ok(match c.method.as_str() {
            "session.list" => json!([{
                "id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
                "created_at": "2026-12-09T09:00:00Z", "updated_at": "2026-12-09T09:30:00Z"
            }]),
            "session.get" => json!({
                "session": {"id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
                            "controller": "conn:9", "created_at": "", "updated_at": ""},
                "turns": [{"role": "user", "content": "oi", "created_at": "2026-12-09T09:00:00Z"},
                          {"role": "assistant", "content": "olá!", "created_at": "2026-12-09T09:00:01Z"}],
                "pending_approvals": [], "recent_actions": []
            }),
            "session.create" => {
                json!({"id": "s2", "title": "nova sessão", "cwd": "/w", "profile": "interactive",
                                         "created_at": "", "updated_at": ""})
            }
            "session.send" => json!({"run_id": "r1"}),
            "approval.list" => json!([]),
            "daemon.status" => json!({"version": "0.1.0", "providers": [{"name": "mock"}]}),
            _ => json!({"ok": true}),
        })
    }
}

/// Respostas populadas para testar todas as telas com dados reais em `layout.rs`.
pub fn populated_daemon() -> impl Fn(&kai_gui::backend::Call) -> Result<Value, String> {
    |c| {
        Ok(match c.method.as_str() {
            "session.list" => json!([
                {"id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
                 "created_at": "2026-12-09T09:00:00Z", "updated_at": "2026-12-09T09:30:00Z", "turn_count": 2},
                {"id": "s2", "title": "Relatório", "cwd": "/w/rel", "profile": "job",
                 "created_at": "2026-12-08T09:00:00Z", "updated_at": "2026-12-08T10:00:00Z", "turn_count": 1}
            ]),
            "session.get" => json!({
                "session": {"id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
                            "controller": "conn:9", "created_at": "2026-12-09T09:00:00Z", "updated_at": "2026-12-09T09:30:00Z"},
                "turns": [
                    {"role": "user", "content": "oi", "created_at": "2026-12-09T09:00:00Z"},
                    {"role": "assistant", "content": "olá!", "created_at": "2026-12-09T09:00:01Z"}
                ],
                "pending_approvals": [{"id": "a1", "action_id": "x1", "session_id": "s1", "tool": "shell.exec",
                                       "summary": "ls -la", "state": "pending", "created_at": "2026-12-09T09:10:00Z"}],
                "recent_actions": [{"id": "x1", "run_id": "r1", "session_id": "s1", "tool": "fs.read",
                                    "summary": "ler README.md", "decision": "allow", "status": "done",
                                    "created_at": "2026-12-09T09:05:00Z"}]
            }),
            "approval.list" => json!([
                {"id": "a1", "action_id": "x1", "session_id": "s1", "tool": "shell.exec",
                 "summary": "git status", "state": "pending", "created_at": "2026-12-09T09:10:00Z"}
            ]),
            "job.list" => json!([
                {"id": "j1", "name": "backup", "session_id": "s1", "interval_secs": 3600,
                 "prompt": "resumir alterações", "profile": "job", "next_run_at": 0, "enabled": true,
                 "last_run": "2026-12-09T08:00:00Z"}
            ]),
            "memory.search" => json!([
                {"path": "/m/notas.md", "heading": "Backup", "snippet": "rodar backup diário",
                 "score": 0.91, "via": "embedding+fts"}
            ]),
            "config.get" => json!({
                "path": "/c/config.yaml",
                "workspace": "/w",
                "workspace_path": "/w",
                "providers": [
                    {"name": "openai", "kind": "openai", "base_url": null, "model": "gpt-4o-mini",
                     "api_key_ref": "secret://openai", "auth": null, "header_names": [], "models": []},
                    {"name": "local", "kind": "ollama", "base_url": "http://127.0.0.1:11434",
                     "model": null, "api_key_ref": "", "auth": null, "header_names": [], "models": []}
                ],
                "policy": {"rules": [
                    {"tool": "shell.exec", "contains": "sudo", "effect": "deny", "reason": "sem sudo"}
                ]},
                "routing": {
                    "default": [{"provider": "openai", "model": "gpt-4o-mini"}],
                    "local_only": [{"provider": "local", "model": "llama3.2"}],
                    "rules": [],
                    "decision": null
                },
                "limits": {"max_steps": 16, "compact_at_tokens": 24000, "max_tokens_per_call": 4096,
                           "budget_tokens": 200000, "max_repeats": 3, "keep_after_compaction": 4},
                "media": {"provider": null},
                "memory": {"dirs": [], "skills_dir": null, "watch_secs": 10},
                "token_opt": {"ponytail": "full", "rtk": "auto", "rtk_binary": null,
                              "headroom": "native", "headroom_python": null, "headroom_model": null,
                              "headroom_min_tokens": 800},
                "daemon": {"approval_timeout_secs": 180, "notify": true, "socket": "/run/kai.sock"},
                "mcp": {},
                "mcp_servers": []
            }),
            "provider.presets" => json!([
                {"id": "openai", "protocol": "openai", "base_url": "https://api.openai.com/v1",
                 "key_envs": ["OPENAI_API_KEY"], "auth": "bearer", "secret_name": "openai",
                 "secret_configured": true},
                {"id": "mock", "protocol": "mock", "base_url": "", "key_envs": [], "auth": "none",
                 "secret_name": "", "secret_configured": false}
            ]),
            "secret.status" => json!({"openai": true}),
            "tool.list" => json!([
                {"name": "fs.read", "description": "Lê um arquivo", "schema": {}},
                {"name": "shell.exec", "description": "Executa um comando", "schema": {}}
            ]),
            "tokens.stats" => json!({
                "ponytail": "full",
                "rtk": {"mode": "auto", "found": true, "binary": "/usr/bin/rtk", "version": "rtk 0.9",
                        "gain": {"summary": {"total_saved": 5000, "total_commands": 12, "avg_savings_pct": 61.2}}},
                "headroom": {"mode": "native", "min_tokens": 800, "external_available": false},
                "savings": {
                    "total_before": 12000, "total_after": 4000, "total_saved": 8000, "events": 7,
                    "by_kind": {"headroom": {"saved": 6000, "events": 4}},
                    "recent": [{"ts": "2026-12-09T10:04:05Z", "kind": "headroom", "detail": "fs.read",
                                "before": 3000, "after": 900}],
                    "ccr_stored": 3
                }
            }),
            "audit.list" => json!([
                {"ts": "2026-12-09T10:00:00Z", "actor": "client:1", "action_id": "a1",
                 "decision": "approve", "detail": {"tool": "fs.read"}},
                {"ts": "2026-12-09T10:01:00Z", "actor": "client:2", "action_id": "",
                 "decision": "config.reload", "detail": {"path": "/c/config.yaml"}}
            ]),
            "daemon.status" => json!({
                "version": "0.1.0", "protocol": 1, "pid": 4242, "socket": "/run/kai.sock",
                "workspace": "/w", "uptime_secs": 120,
                "counts": {"sessions": 2, "pending_approvals": 1},
                "providers": [{"name": "openai", "kind": "openai"}], "mcp_servers": []
            }),
            "daemon.doctor" => json!({
                "version": "0.1.0", "socket": "/run/kai.sock", "socket_exists": true,
                "workspace": "/w", "workspace_exists": true, "db": "/d/kai.db",
                "memory": {"files": 2, "chunks": 10, "embedding_model": null},
                "skills": 4, "policy_rules": 1,
                "providers": [{"name": "openai", "kind": "openai", "configured_secret": true}],
                "mcp_servers": [], "warnings": []
            }),
            _ => daemon_with_session()(c)?,
        })
    }
}

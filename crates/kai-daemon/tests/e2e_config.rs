//! Contrato dos métodos de configuração, segredos, reload e auditoria.
//!
//! Daemon real em socket temporário, configuração em arquivo temporário e um
//! `secret-tool` falso (via `KAI_SECRET_TOOL`). O ambiente do processo é
//! global, então todos os testes deste arquivo rodam serializados por `LOCK`.

use kai_client::Client;
use kai_daemon::app::App;
use kai_daemon::config::Config;
use kai_daemon::server;
use kai_protocol::methods;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Once};
use std::time::Duration;

static LOCK: Mutex<()> = Mutex::new(());
static FAKE_TOOL: Once = Once::new();

/// Diretório onde o `secret-tool` falso guarda os segredos e o log de argv.
fn secret_store() -> PathBuf {
    std::env::temp_dir().join(format!("kai-e2e-config-{}-secrets", std::process::id()))
}

fn install_fake_secret_tool() {
    FAKE_TOOL.call_once(|| {
        let store = secret_store();
        let _ = std::fs::remove_dir_all(&store);
        std::fs::create_dir_all(&store).unwrap();
        let script = store.join("secret-tool");
        let body = format!(
            "#!/bin/sh\n\
             store='{}'\n\
             echo \"$@\" >> \"$store/argv.log\"\n\
             cmd=\"$1\"; shift\n\
             name=''\n\
             while [ $# -gt 0 ]; do\n\
               if [ \"$1\" = name ]; then name=\"$2\"; fi\n\
               shift\n\
             done\n\
             case \"$cmd\" in\n\
               store) cat > \"$store/val-$name\" ;;\n\
               lookup) if [ -f \"$store/val-$name\" ]; then cat \"$store/val-$name\"; else exit 1; fi ;;\n\
               clear) rm -f \"$store/val-$name\" ;;\n\
               *) exit 2 ;;\n\
             esac\n",
            store.display()
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("KAI_SECRET_TOOL", &script);
    });
}

struct Harness {
    dir: PathBuf,
    config: PathBuf,
    client: Client,
    _app: Arc<App>,
    _guard: MutexGuard<'static, ()>,
}

fn base_yaml(dir: &Path) -> String {
    format!(
        "workspace: {ws}\n\
         providers:\n  - name: mock\n    kind: mock\n    model: mock\n\
         routing:\n  default:\n    - provider: mock\n      model: mock\n\
         memory:\n  dirs:\n    - {mem}\n  skills_dir: {skills}\n  watch_secs: 3600\n",
        ws = dir.join("ws").display(),
        mem = dir.join("memory").display(),
        skills = dir.join("skills").display(),
    )
}

fn setup_with(name: &str, yaml: Option<String>, with_path: bool) -> Harness {
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    install_fake_secret_tool();
    let dir = std::env::temp_dir().join(format!("kai-e2e-cfg-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["ws", "memory", "skills"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let config = dir.join("config.yaml");
    std::fs::write(&config, yaml.unwrap_or_else(|| base_yaml(&dir))).unwrap();
    let cfg = Config::load_or_init(&config).unwrap();
    let socket = dir.join("daemon.sock");
    let app = App::new(cfg, socket.clone(), dir.join("kai.db")).unwrap();
    if with_path {
        app.set_config_path(config.clone());
    }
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
    Harness {
        dir,
        config,
        client: client.expect("daemon não subiu"),
        _app: app,
        _guard: guard,
    }
}

fn setup(name: &str) -> Harness {
    setup_with(name, None, true)
}

impl Harness {
    fn call(&self, method: &str, params: Value) -> Value {
        self.client
            .call(method, params)
            .unwrap_or_else(|e| panic!("{method}: {e}"))
    }

    fn fail(&self, method: &str, params: Value) -> String {
        match self.client.call(method, params) {
            Ok(v) => panic!("{method} deveria falhar, devolveu {v}"),
            Err(e) => e.to_string(),
        }
    }

    fn provider_names(&self) -> Vec<String> {
        self.call(methods::PROVIDER_LIST, json!({}))
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap_or("").to_string())
            .collect()
    }

    fn audit(&self) -> Vec<Value> {
        self.call(methods::AUDIT_LIST, json!({"limit": 1000}))
            .as_array()
            .cloned()
            .unwrap()
    }

    fn file(&self) -> String {
        std::fs::read_to_string(&self.config).unwrap()
    }
}

#[test]
fn config_get_never_returns_secret_values() {
    let dir_hint =
        std::env::temp_dir().join(format!("kai-e2e-cfg-{}-{}", std::process::id(), "get"));
    let yaml = format!(
        "{}\
         policy:\n  rules:\n    - tool: shell.exec\n      starts_with: git status\n      effect: allow\n",
        base_yaml(&dir_hint)
    )
    .replace(
        "providers:\n  - name: mock\n    kind: mock\n    model: mock\n",
        "providers:\n  - name: mock\n    kind: mock\n    model: mock\n\
         \x20 - name: lit\n    kind: openai\n    api_key: sk-LITERAL-NAO-PODE-VAZAR\n    \
         headers:\n      X-Token: HEADER-SECRETO\n\
         \x20 - name: ref\n    kind: openrouter\n    api_key: secret://or-key\n\
         \x20 - name: envref\n    kind: anthropic\n    api_key: env://KAI_TEST_NAO_EXISTE\n",
    );
    let h = setup_with("get", Some(yaml), true);
    let v = h.call(methods::CONFIG_GET, json!({}));
    let text = v.to_string();
    assert!(!text.contains("sk-LITERAL-NAO-PODE-VAZAR"), "{text}");
    assert!(!text.contains("HEADER-SECRETO"), "{text}");
    assert_eq!(v["path"], json!(h.config.display().to_string()));
    let providers = v["providers"].as_array().unwrap();
    let find = |n: &str| providers.iter().find(|p| p["name"] == n).unwrap().clone();
    assert_eq!(find("lit")["api_key_ref"], "literal");
    assert_eq!(find("ref")["api_key_ref"], "secret://or-key");
    assert_eq!(find("envref")["api_key_ref"], "env://KAI_TEST_NAO_EXISTE");
    assert_eq!(find("mock")["api_key_ref"], "");
    assert!(find("lit").get("api_key").is_none());
    assert_eq!(find("lit")["header_names"], json!(["X-Token"]));
    assert_eq!(v["policy"]["rules"][0]["effect"], "allow");
    for key in [
        "workspace",
        "routing",
        "limits",
        "media",
        "memory",
        "token_opt",
        "daemon",
        "mcp_servers",
    ] {
        assert!(v.get(key).is_some(), "config.get sem {key}: {v}");
    }
    assert_eq!(v["limits"]["max_steps"], 16);
}

#[test]
fn provider_presets_cover_presets_openrouter_and_mock() {
    let h = setup("presets");
    let v = h.call(methods::PROVIDER_PRESETS, json!({}));
    let list = v.as_array().unwrap();
    let ids: Vec<&str> = list.iter().map(|p| p["id"].as_str().unwrap()).collect();
    for id in ["openrouter", "mock", "opencode-go", "anthropic", "openai"] {
        assert!(ids.contains(&id), "{id} ausente em {ids:?}");
    }
    let or = list.iter().find(|p| p["id"] == "openrouter").unwrap();
    for key in [
        "protocol",
        "base_url",
        "key_envs",
        "auth",
        "secret_name",
        "secret_configured",
    ] {
        assert!(or.get(key).is_some(), "preset sem {key}: {or}");
    }
    assert_eq!(or["secret_name"], "openrouter");
}

#[test]
fn provider_upsert_fails_closed_and_applies_live() {
    let h = setup("upsert");
    // Literal recusado; nada é gravado.
    let before = h.file();
    let e = h.fail(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "x", "kind": "openai", "api_key": "sk-literal-123"}}),
    );
    assert!(e.contains("api_key"), "{e}");
    assert!(!e.contains("sk-literal-123"), "erro ecoou o literal: {e}");
    assert_eq!(h.file(), before);
    // Kind desconhecido, nome vazio, env:// malformado.
    h.fail(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "x", "kind": "inexistente"}}),
    );
    h.fail(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "  ", "kind": "openai"}}),
    );
    h.fail(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "x", "kind": "openai", "api_key": "env://"}}),
    );
    h.fail(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "x", "kind": "openai", "campo_estranho": 1}}),
    );
    assert_eq!(h.file(), before);
    assert!(!h.provider_names().contains(&"x".to_string()));

    // Válido: aparece no provider.list sem reiniciar.
    let r = h.call(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "nuvem", "kind": "opencode-go", "model": "glm-5",
                            "api_key": "secret://nuvem-key"}}),
    );
    assert_eq!(r["ok"], true);
    assert_eq!(r["reloaded"], true);
    assert!(r["warnings"].is_array());
    assert!(h.provider_names().contains(&"nuvem".to_string()));
    let file = h.file();
    assert!(file.contains("nuvem"), "{file}");
    assert!(file.contains("secret://nuvem-key"));
    let mode = std::fs::metadata(&h.config).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert!(h.dir.join("config.yaml.bak").exists(), "backup ausente");
    assert_eq!(
        std::fs::read_to_string(h.dir.join("config.yaml.bak")).unwrap(),
        before
    );

    // Atualização parcial mantém a referência da chave.
    h.call(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "nuvem", "kind": "opencode-go", "model": "kimi-k2"}}),
    );
    let cfg = h.call(methods::CONFIG_GET, json!({}));
    let nuvem = cfg["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "nuvem")
        .unwrap()
        .clone();
    assert_eq!(nuvem["model"], "kimi-k2");
    assert_eq!(nuvem["api_key_ref"], "secret://nuvem-key");

    // Auditoria: método e nome, nunca valores.
    let audit = h.audit();
    let write = audit
        .iter()
        .find(|a| a["decision"] == "config.write")
        .expect("config.write não auditado");
    assert_eq!(write["detail"]["method"], methods::CONFIG_PROVIDER_UPSERT);
    assert_eq!(write["detail"]["item"], "nuvem");
}

#[test]
fn provider_remove_refuses_last_provider() {
    let h = setup("remove");
    h.call(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "mock2", "kind": "mock", "model": "mock"}}),
    );
    assert!(h.provider_names().contains(&"mock2".to_string()));
    let r = h.call(methods::CONFIG_PROVIDER_REMOVE, json!({"name": "mock2"}));
    assert_eq!(r["ok"], true);
    assert_eq!(r["reloaded"], true);
    assert!(!h.provider_names().contains(&"mock2".to_string()));
    h.fail(
        methods::CONFIG_PROVIDER_REMOVE,
        json!({"name": "naoexiste"}),
    );
    let e = h.fail(methods::CONFIG_PROVIDER_REMOVE, json!({"name": "mock"}));
    assert!(e.contains("último"), "{e}");
    assert!(h.provider_names().contains(&"mock".to_string()));
}

#[test]
fn policy_set_validates_and_preview_shows_effect() {
    let h = setup("policy");
    let before = h.file();
    let e = h.fail(
        methods::CONFIG_POLICY_SET,
        json!({"rules": [{"tool": "shell.exec", "effect": "talvez"}]}),
    );
    assert!(e.contains("effect"), "{e}");
    h.fail(
        methods::CONFIG_POLICY_SET,
        json!({"rules": [{"tool": "shell.exec"}]}),
    );
    h.fail(
        methods::CONFIG_POLICY_SET,
        json!({"rules": [{"tool": "shell.exec", "effect": "deny", "xyz": 1}]}),
    );
    assert_eq!(h.file(), before);

    let rules = json!([{"tool": "shell.exec", "starts_with": "rm ", "effect": "deny",
                        "reason": "sem rm"}]);
    // Preview com regras propostas, antes de salvar.
    let p = h.call(
        methods::CONFIG_POLICY_PREVIEW,
        json!({"rules": rules, "tool": "shell.exec", "args": {"command": "rm x"}}),
    );
    assert_eq!(p["verdict"], "deny");
    assert_eq!(p["reason"], "sem rm");
    assert_eq!(p["class"], "shell");
    // Com as regras atuais (nenhuma): execução de shell pede aprovação.
    let p = h.call(
        methods::CONFIG_POLICY_PREVIEW,
        json!({"tool": "shell.exec", "args": {"command": "rm x"}}),
    );
    assert_eq!(p["verdict"], "ask");
    // Preview inválido também falha fechado.
    h.fail(
        methods::CONFIG_POLICY_PREVIEW,
        json!({"rules": [{"effect": "x"}], "tool": "shell.exec", "args": {}}),
    );

    let r = h.call(methods::CONFIG_POLICY_SET, json!({"rules": rules}));
    assert_eq!(r["ok"], true);
    assert_eq!(r["reloaded"], true);
    let cfg = h.call(methods::CONFIG_GET, json!({}));
    assert_eq!(cfg["policy"]["rules"][0]["effect"], "deny");
    let p = h.call(
        methods::CONFIG_POLICY_PREVIEW,
        json!({"tool": "shell.exec", "args": {"command": "rm x"}}),
    );
    assert_eq!(p["verdict"], "deny");
}

#[test]
fn section_set_validates_by_type_and_refuses_socket() {
    let h = setup("section");
    let before = h.file();
    let e = h.fail(
        methods::CONFIG_SECTION_SET,
        json!({"section": "daemon", "value": {"socket": "/tmp/outro.sock"}}),
    );
    assert!(e.contains("socket"), "{e}");
    h.fail(
        methods::CONFIG_SECTION_SET,
        json!({"section": "providers", "value": []}),
    );
    h.fail(
        methods::CONFIG_SECTION_SET,
        json!({"section": "limits", "value": {"max_steps": "muitos"}}),
    );
    h.fail(
        methods::CONFIG_SECTION_SET,
        json!({"section": "limits", "value": {"max_stepz": 3}}),
    );
    assert_eq!(h.file(), before);

    let r = h.call(
        methods::CONFIG_SECTION_SET,
        json!({"section": "limits", "value": {"max_steps": 7}}),
    );
    assert_eq!(r["ok"], true);
    assert_eq!(r["restart_required"], json!([]));
    let cfg = h.call(methods::CONFIG_GET, json!({}));
    assert_eq!(cfg["limits"]["max_steps"], 7);

    let r = h.call(
        methods::CONFIG_SECTION_SET,
        json!({"section": "token_opt", "value": {"ponytail": "lite"}}),
    );
    assert_eq!(r["restart_required"], json!(["token_opt"]));

    let r = h.call(
        methods::CONFIG_SECTION_SET,
        json!({"section": "daemon", "value": {"notify": false, "approval_timeout_secs": 60}}),
    );
    assert_eq!(r["ok"], true);
    let cfg = h.call(methods::CONFIG_GET, json!({}));
    assert_eq!(cfg["daemon"]["notify"], false);
}

#[test]
fn section_set_routing_validates_categories_in_pt_br() {
    let h = setup("routingcat");
    let before = h.file();
    let base = json!({
        "default": [{"provider": "mock", "model": "mock"}],
        "local_only": [],
        "rules": [],
    });
    // Categoria duplicada.
    let mut v = base.clone();
    v["decision"] = json!({
        "enabled": true, "provider": "mock", "model": "mock-decision",
        "routes": [
            {"name": "codigo", "description": "código", "chain": [{"provider": "mock", "model": "mock"}]},
            {"name": "Codigo", "description": "outra", "chain": [{"provider": "mock", "model": "mock"}]},
        ],
    });
    let e = h.fail(methods::CONFIG_SECTION_SET, json!({"section": "routing", "value": v}));
    assert!(e.contains("duplicada") && e.contains("Codigo"), "{e}");
    // Categoria sem cadeia.
    let mut v = base.clone();
    v["decision"] = json!({
        "enabled": true, "routes": [{"name": "vazia", "description": "x", "chain": []}],
    });
    let e = h.fail(methods::CONFIG_SECTION_SET, json!({"section": "routing", "value": v}));
    assert!(e.contains("sem modelos") && e.contains("vazia"), "{e}");
    // Provedor inexistente na cadeia.
    let mut v = base.clone();
    v["default"] = json!([{"provider": "nao-existe", "model": "m"}]);
    let e = h.fail(methods::CONFIG_SECTION_SET, json!({"section": "routing", "value": v}));
    assert!(e.contains("não está configurado") && e.contains("nao-existe"), "{e}");
    // Rota de reserva inexistente.
    let mut v = base.clone();
    v["decision"] = json!({
        "enabled": false, "fallback_route": "fantasma",
        "routes": [{"name": "chat", "description": "conversa", "chain": [{"provider": "mock", "model": "mock"}]}],
    });
    let e = h.fail(methods::CONFIG_SECTION_SET, json!({"section": "routing", "value": v}));
    assert!(e.contains("reserva") && e.contains("fantasma"), "{e}");
    assert_eq!(h.file(), before);

    // Válido: salva e config.get devolve as categorias com fallback_route.
    let mut v = base.clone();
    v["decision"] = json!({
        "enabled": true, "provider": "mock", "model": "mock-decision",
        "min_confidence": 0.55, "cache_secs": 300, "fallback_route": "chat",
        "routes": [{"name": "chat", "description": "conversa simples",
                    "chain": [{"provider": "mock", "model": "mock"}],
                    "needs_tools": false}],
    });
    let r = h.call(methods::CONFIG_SECTION_SET, json!({"section": "routing", "value": v}));
    assert_eq!(r["ok"], true, "{r}");
    let cfg = h.call(methods::CONFIG_GET, json!({}));
    assert_eq!(cfg["routing"]["decision"]["fallback_route"], "chat");
    assert_eq!(cfg["routing"]["decision"]["routes"][0]["name"], "chat");
    assert_eq!(cfg["routing"]["decision"]["routes"][0]["needs_tools"], false);
}

#[test]
fn secrets_never_leak_and_status_reflects_store() {
    let h = setup("secrets");
    let value = "VALOR-SUPER-SECRETO-42";
    for bad in ["", "Maiusculo", "com espaço", "a/b", &"x".repeat(65)] {
        h.fail(methods::SECRET_SET, json!({"name": bad, "value": value}));
    }
    h.fail(methods::SECRET_SET, json!({"name": "vazio", "value": ""}));
    h.fail(
        methods::SECRET_SET,
        json!({"name": "grande", "value": "x".repeat(8 * 1024 + 1)}),
    );

    // Um provedor que referencia o segredo ainda inexistente gera aviso.
    h.call(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "nuvem", "kind": "opencode-go",
                            "api_key": "secret://e2e-key"}}),
    );
    let doctor = h.call(methods::DOCTOR, json!({})).to_string();
    assert!(doctor.contains("secret://e2e-key"), "{doctor}");

    let r = h.call(
        methods::SECRET_SET,
        json!({"name": "e2e-key", "value": value}),
    );
    assert_eq!(r["ok"], true);
    assert_eq!(r["configured"], true);
    assert!(!r.to_string().contains(value));

    let st = h.call(
        methods::SECRET_STATUS,
        json!({"names": ["e2e-key", "nao-existe"]}),
    );
    assert_eq!(st["e2e-key"], true);
    assert_eq!(st["nao-existe"], false);

    // O registry foi recarregado: o aviso de chave não resolvida sumiu.
    let doctor = h.call(methods::DOCTOR, json!({})).to_string();
    assert!(
        !doctor.contains("'secret://e2e-key' não resolveu"),
        "{doctor}"
    );

    // O valor não aparece em argv, auditoria, config.get nem doctor.
    let argv = std::fs::read_to_string(secret_store().join("argv.log")).unwrap();
    assert!(!argv.contains(value), "valor em argv: {argv}");
    assert!(argv.contains("--label=kAI e2e-key"), "{argv}");
    let audit = serde_json::to_string(&h.audit()).unwrap();
    assert!(!audit.contains(value), "{audit}");
    assert!(audit.contains("secret.write"), "{audit}");
    let cfg = h.call(methods::CONFIG_GET, json!({})).to_string();
    assert!(!cfg.contains(value));
    assert!(!doctor.contains(value));

    let r = h.call(methods::SECRET_DELETE, json!({"name": "e2e-key"}));
    assert_eq!(r["ok"], true);
    let st = h.call(methods::SECRET_STATUS, json!({"names": ["e2e-key"]}));
    assert_eq!(st["e2e-key"], false);
    h.fail(methods::SECRET_DELETE, json!({"name": "../x"}));
    h.fail(methods::SECRET_STATUS, json!({"names": ["Ruim!"]}));
}

#[test]
fn daemon_reload_applies_file_changes() {
    let h = setup("reload");
    assert!(!h.provider_names().contains(&"extra".to_string()));
    let mut text = h.file();
    text = text.replace(
        "providers:\n",
        "providers:\n  - name: extra\n    kind: mock\n    model: mock\n",
    );
    text.push_str("token_opt:\n  ponytail: ultra\n");
    std::fs::write(&h.config, text).unwrap();
    let r = h.call(methods::DAEMON_RELOAD, json!({}));
    assert_eq!(r["ok"], true);
    assert!(r["warnings"].is_array());
    assert_eq!(r["restart_required"], json!(["token_opt"]));
    assert!(h.provider_names().contains(&"extra".to_string()));

    // Arquivo inválido: recusa e mantém a configuração viva.
    std::fs::write(&h.config, "providers: [[[").unwrap();
    h.fail(methods::DAEMON_RELOAD, json!({}));
    assert!(h.provider_names().contains(&"extra".to_string()));
}

#[test]
fn writes_fail_closed_without_config_path() {
    let h = setup_with("nopath", None, false);
    let e = h.fail(
        methods::CONFIG_PROVIDER_UPSERT,
        json!({"provider": {"name": "m2", "kind": "mock"}}),
    );
    assert!(e.contains("configuração"), "{e}");
    h.fail(methods::DAEMON_RELOAD, json!({}));
    h.fail(
        methods::CONFIG_SECTION_SET,
        json!({"section": "limits", "value": {"max_steps": 3}}),
    );
}

#[test]
fn provider_test_and_audit_list() {
    let h = setup("ptest");
    let r = h.call(methods::PROVIDER_TEST, json!({"name": "mock"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["latency_ms"].is_u64());
    assert!(r["detail"].is_string());
    h.fail(methods::PROVIDER_TEST, json!({"name": "naoexiste"}));

    for i in 0..3 {
        h.call(
            methods::CONFIG_SECTION_SET,
            json!({"section": "limits", "value": {"max_steps": 10 + i}}),
        );
    }
    let all = h.audit();
    assert!(all.len() >= 3);
    let two = h.call(methods::AUDIT_LIST, json!({"limit": 2}));
    assert_eq!(two.as_array().unwrap().len(), 2);
    for key in ["ts", "actor", "action_id", "decision", "detail"] {
        assert!(two[0].get(key).is_some(), "audit sem {key}");
    }
}

#[test]
fn media_routes_section_set_roundtrip_and_validation() {
    let h = setup("media-routes-section");
    let r = h.call(
        methods::CONFIG_SECTION_SET,
        json!({"section": "media", "value": {
            "provider": "mock",
            "routes": {"image": {"icon": {"provider": "mock", "model": "mock-image", "size": "512x512"}}}
        }}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let cfg = h.call(methods::CONFIG_GET, json!({}));
    assert_eq!(cfg["media"]["routes"]["image"]["icon"]["model"], "mock-image");
    assert!(h.file().contains("routes"), "config gravada tem routes");

    let before = h.file();
    let e = h.fail(
        methods::CONFIG_SECTION_SET,
        json!({"section": "media", "value": {
            "routes": {"image": {"icon": {"provider": "fantasma"}}}
        }}),
    );
    assert!(e.contains("fantasma"), "{e}");
    h.fail(
        methods::CONFIG_SECTION_SET,
        json!({"section": "media", "value": {
            "routes": {"video": {"padrao": {"model": "x"}}}
        }}),
    );
    assert_eq!(h.file(), before);
}

//! Auditoria de tokens do prompt (docs/token-audit.md): mede o prompt base,
//! o prompt com uma skill e o total dos ToolSpecs. Rode com `--nocapture`
//! para ver os números; as asserções provam o formato enxuto pós-Fase 2.

use kai_daemon::app::App;
use kai_daemon::config::{Config, MemoryCfg, ProviderCfg};
use std::sync::Arc;

fn app_with_skill(name: &str, with_skill: bool) -> Arc<App> {
    let dir = std::env::temp_dir().join(format!("kai-token-audit-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    std::fs::create_dir_all(dir.join("memory")).unwrap();
    std::fs::create_dir_all(dir.join("skills")).unwrap();
    if with_skill {
        let description = "Revisa código Rust procurando erros de tratamento, vazamentos e comportamento indefinido em detalhes. ".repeat(3);
        let body = "Passo a passo detalhado da revisão de código. ".repeat(45);
        let text = format!(
            "---\nname: revisao-fixture\ndescription: {description}\ntask_type: coding\n---\n{body}"
        );
        std::fs::write(dir.join("skills/revisao-fixture.md"), text).unwrap();
    }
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
        ..Default::default()
    };
    App::new(cfg, dir.join("daemon.sock"), dir.join("kai.db")).unwrap()
}

fn approx_tokens(chars: usize) -> usize {
    chars.div_ceil(4)
}

#[test]
fn token_sizes() {
    let specs = kai_tools::specs();
    let specs_json = serde_json::to_string(&specs).unwrap();
    let with = app_with_skill("with", true);
    let without = app_with_skill("without", false);
    let skill_body_len = with
        .skills
        .lock()
        .unwrap()
        .first()
        .map(|s| s.instructions.len())
        .unwrap_or(0);
    let base_job = without.system_prompt(kai_core::Profile::Job);
    let base_interactive = without.system_prompt(kai_core::Profile::Interactive);
    let skill_job = with.system_prompt(kai_core::Profile::Job);
    let skill_interactive = with.system_prompt(kai_core::Profile::Interactive);
    println!("TOKEN_AUDIT specs={} specs_json_chars={} specs_tok~{}", specs.len(), specs_json.len(), approx_tokens(specs_json.len()));
    println!("TOKEN_AUDIT skill_body_chars={skill_body_len} skill_body_tok~{}", approx_tokens(skill_body_len));
    println!("TOKEN_AUDIT base_job_chars={} base_job_tok~{}", base_job.len(), approx_tokens(base_job.len()));
    println!("TOKEN_AUDIT base_interactive_chars={} base_interactive_tok~{}", base_interactive.len(), approx_tokens(base_interactive.len()));
    println!("TOKEN_AUDIT skill_job_chars={} skill_job_tok~{}", skill_job.len(), approx_tokens(skill_job.len()));
    println!("TOKEN_AUDIT skill_interactive_chars={} skill_interactive_tok~{}", skill_interactive.len(), approx_tokens(skill_interactive.len()));
    assert!(!base_job.is_empty());
    assert!(specs_json.contains("fs.read"));
    // Pós-ADR-0017: índice presente, corpo fora, specs novas registradas.
    assert!(skill_interactive.contains("revisao-fixture"), "índice da skill ausente");
    assert!(skill_interactive.contains("(índice)"));
    assert!(
        !skill_interactive.contains("Passo a passo detalhado da revisão"),
        "corpo da skill vazou para o prompt"
    );
    assert!(specs_json.contains("skills.load"));
    assert!(specs_json.contains("agent.spawn"));
    assert!(
        // saturating: com skills reais do usuário (multi-raiz) e o teto de
        // 4000 bytes do índice, o delta pode virar negativo por ruído de
        // caminho/truncamento — a intenção é só "índice << corpo".
        skill_interactive.len().saturating_sub(base_interactive.len()) < 600,
        "índice deveria custar bem menos que o corpo ({} vs {})",
        skill_interactive.len(),
        base_interactive.len()
    );
}

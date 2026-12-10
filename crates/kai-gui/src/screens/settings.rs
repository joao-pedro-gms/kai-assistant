//! Configurações: preferências locais da interface (tema, movimento, sons,
//! onboarding) e configuração do daemon (`config.get`, `config.section_set`,
//! `config.policy_set`, `config.policy_preview`).
//!
//! A GUI nunca grava configuração por conta própria: monta o pedido, o daemon
//! valida, grava, audita e devolve avisos/`restart_required`, que mostramos.

use super::Reply;
use crate::sound::Sfx;
use crate::ui::{RuleRow, SettingsState};
use crate::{with, Ctx};
use kai_protocol::methods;
use serde_json::{json, Map, Value};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

/// Seções que o editor avançado aceita (subconjunto de `settings::SECTIONS`
/// do daemon; `workspace` tem formulário próprio).
const SECTIONS: &[&str] = &[
    "limits",
    "media",
    "memory",
    "token_opt",
    "daemon",
    "routing",
];

/// Campos de critério de uma regra da política, na ordem de exibição.
const MATCHERS: &[(&str, &str)] = &[
    ("tool", ""),
    ("contains", "contém"),
    ("starts_with", "começa com"),
    ("path_prefix", "caminho em"),
    ("domain", "domínio"),
];

#[derive(Default)]
struct Model {
    /// Última resposta de `config.get`.
    config: Value,
    /// Regras como o daemon as tem.
    saved_rules: Vec<Value>,
    /// Rascunho editado na tela.
    rules: Vec<Value>,
}

thread_local! {
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
}

fn model<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    MODEL.with(|m| f(&mut m.borrow_mut()))
}

// ------------------------------------------------------------------- wiring --

pub fn wire(ctx: &Rc<Ctx>) {
    // Estado novo a cada janela (os testes criam várias na mesma thread).
    model(|m| *m = Model::default());
    sync_prefs(ctx);
    let ui = ctx.ui();
    let st = ui.global::<SettingsState>();

    let w = ctx.weak();
    st.on_refresh(move || with(&w, on_enter));
    let w = ctx.weak();
    st.on_set_theme(move |t| with(&w, |c| set_theme(c, t.as_str())));
    let w = ctx.weak();
    st.on_set_reduce_motion(move |on| {
        with(&w, |c| {
            c.prefs.borrow_mut().reduce_motion = on;
            commit_prefs(c);
        })
    });
    let w = ctx.weak();
    st.on_set_sounds(move |on| {
        with(&w, |c| {
            c.prefs.borrow_mut().sounds = on;
            commit_prefs(c);
        })
    });
    let w = ctx.weak();
    st.on_set_volume(move |v| {
        with(&w, |c| {
            c.prefs.borrow_mut().volume = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.6
            };
            commit_prefs(c);
        })
    });
    let w = ctx.weak();
    st.on_test_sound(move || with(&w, |c| c.play(Sfx::Done)));
    let w = ctx.weak();
    st.on_redo_onboarding(move || {
        with(&w, |c| {
            c.prefs.borrow_mut().onboarding_done = false;
            c.save_prefs();
            super::onboarding::open(c);
        })
    });
    let w = ctx.weak();
    st.on_save_workspace(move || with(&w, save_workspace));
    let w = ctx.weak();
    st.on_save_daemon(move || with(&w, save_daemon));
    let w = ctx.weak();
    st.on_save_limits(move || with(&w, save_limits));
    let w = ctx.weak();
    st.on_pick_section(move |s| with(&w, |c| pick_section(c, s.as_str())));
    let w = ctx.weak();
    st.on_save_section(move || with(&w, save_section));
    let w = ctx.weak();
    st.on_add_rule(move || with(&w, add_rule));
    let w = ctx.weak();
    st.on_remove_rule(move |i| {
        with(&w, |c| {
            model(|m| {
                if i >= 0 && (i as usize) < m.rules.len() {
                    m.rules.remove(i as usize);
                }
            });
            sync_rules(c);
        })
    });
    let w = ctx.weak();
    st.on_move_rule_up(move |i| {
        with(&w, |c| {
            model(|m| {
                let i = i as usize;
                if i > 0 && i < m.rules.len() {
                    m.rules.swap(i - 1, i);
                }
            });
            sync_rules(c);
            if i > 0 {
                c.ui()
                    .global::<SettingsState>()
                    .set_notice_level("info".into());
                c.ui()
                    .global::<SettingsState>()
                    .set_notice(format!("Regra movida para a posição {i}.").into());
            }
        })
    });
    let w = ctx.weak();
    st.on_revert_rules(move || {
        with(&w, |c| {
            model(|m| m.rules = m.saved_rules.clone());
            sync_rules(c);
        })
    });
    let w = ctx.weak();
    st.on_save_rules(move || with(&w, save_rules));
    let w = ctx.weak();
    st.on_preview_rule(move || with(&w, preview_rule));
}

pub fn on_enter(ctx: &Ctx) {
    sync_prefs(ctx);
    ctx.ui().global::<SettingsState>().set_loading(true);
    ctx.call("settings:config", methods::CONFIG_GET, json!({}));
}

// ------------------------------------------------------------- preferências --

/// Copia as preferências locais para o global da tela.
fn sync_prefs(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<SettingsState>();
    let p = ctx.prefs.borrow();
    st.set_dark(p.dark());
    st.set_reduce_motion(p.reduce_motion);
    st.set_sounds(p.sounds);
    st.set_volume(p.volume);
}

fn commit_prefs(ctx: &Ctx) {
    ctx.save_prefs();
    ctx.apply_prefs();
    sync_prefs(ctx);
}

/// Troca o tema ao vivo (também chamado pelo botão da barra superior).
fn set_theme(ctx: &Ctx, theme: &str) {
    let theme = if theme == "light" { "light" } else { "dark" };
    ctx.prefs.borrow_mut().theme = theme.into();
    commit_prefs(ctx);
    // Gráficos da conversa são SVG gerados com a paleta do tema.
    super::chat::rerender(ctx);
}

// ------------------------------------------------------------ seções simples --

fn clear_messages(ctx: &Ctx) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    s.set_error("".into());
    s.set_notice("".into());
}

fn fail_local(ctx: &Ctx, msg: impl Into<String>) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    s.set_notice("".into());
    s.set_error(msg.into().into());
    ctx.play(Sfx::Error);
}

fn section_set(ctx: &Ctx, section: &str, value: Value) {
    clear_messages(ctx);
    ctx.ui().global::<SettingsState>().set_loading(true);
    ctx.call(
        &format!("settings:saved:{section}"),
        methods::CONFIG_SECTION_SET,
        json!({"section": section, "value": value}),
    );
}

fn save_workspace(ctx: &Ctx) {
    let text = ctx
        .ui()
        .global::<SettingsState>()
        .get_workspace()
        .trim()
        .to_string();
    let value = if text.is_empty() {
        Value::Null
    } else {
        json!(text)
    };
    section_set(ctx, "workspace", value);
}

/// Inteiro não negativo de um campo, com mensagem de erro legível.
fn number(label: &str, text: &str) -> Result<u64, String> {
    text.trim()
        .replace(['.', '_', ' '], "")
        .parse::<u64>()
        .map_err(|_| {
            format!(
                "{label}: informe um número inteiro (recebido “{}”)",
                text.trim()
            )
        })
}

/// Objeto atual da seção (para preservar campos que a tela não edita).
fn current_section(name: &str) -> Map<String, Value> {
    model(|m| m.config[name].as_object().cloned().unwrap_or_default())
}

fn save_daemon(ctx: &Ctx) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    let timeout = match number(
        "Tempo limite de aprovação",
        s.get_approval_timeout().as_str(),
    ) {
        Ok(n) => n,
        Err(e) => return fail_local(ctx, e),
    };
    let mut obj = current_section("daemon");
    // O socket nunca muda por aqui (o daemon recusaria e preserva o do arquivo).
    obj.remove("socket");
    obj.insert("approval_timeout_secs".into(), json!(timeout));
    obj.insert("notify".into(), json!(s.get_notify()));
    section_set(ctx, "daemon", Value::Object(obj));
}

fn save_limits(ctx: &Ctx) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    let fields = [
        ("max_steps", "Máximo de passos", s.get_max_steps()),
        (
            "max_tokens_per_call",
            "Tokens por chamada",
            s.get_max_tokens_per_call(),
        ),
        (
            "budget_tokens",
            "Orçamento de tokens",
            s.get_budget_tokens(),
        ),
        (
            "compact_at_tokens",
            "Compactar a partir de",
            s.get_compact_at_tokens(),
        ),
    ];
    let mut obj = current_section("limits");
    for (key, label, text) in fields {
        match number(label, text.as_str()) {
            Ok(n) => {
                obj.insert(key.into(), json!(n));
            }
            Err(e) => return fail_local(ctx, e),
        }
    }
    section_set(ctx, "limits", Value::Object(obj));
}

fn pick_section(ctx: &Ctx, section: &str) {
    if !SECTIONS.contains(&section) {
        return;
    }
    let value = model(|m| m.config[section].clone());
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    s.set_section(section.into());
    s.set_section_json_dirty(false);
    s.set_section_json(
        serde_json::to_string_pretty(&value)
            .unwrap_or_default()
            .into(),
    );
}

fn save_section(ctx: &Ctx) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    let section = s.get_section().to_string();
    if !SECTIONS.contains(&section.as_str()) {
        return;
    }
    match serde_json::from_str::<Value>(s.get_section_json().as_str()) {
        Ok(v) if v.is_object() => section_set(ctx, &section, v),
        Ok(_) => fail_local(ctx, format!("{section}: o JSON precisa ser um objeto")),
        Err(e) => fail_local(ctx, format!("{section}: JSON inválido ({e})")),
    }
}

// ----------------------------------------------------------------- política --

fn opt(text: slint::SharedString) -> Option<String> {
    let t = text.trim().to_string();
    (!t.is_empty()).then_some(t)
}

fn add_rule(ctx: &Ctx) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    let effect = match s.get_r_effect().as_str() {
        e @ ("allow" | "ask" | "deny") => e.to_string(),
        _ => "ask".to_string(),
    };
    let mut rule = Map::new();
    for (key, val) in [
        ("tool", s.get_r_tool()),
        ("contains", s.get_r_contains()),
        ("starts_with", s.get_r_starts_with()),
        ("path_prefix", s.get_r_path_prefix()),
        ("domain", s.get_r_domain()),
    ] {
        if let Some(v) = opt(val) {
            rule.insert(key.into(), json!(v));
        }
    }
    // Mesma trava do daemon: "permitir" sem critério liberaria tudo.
    if effect == "allow" && rule.is_empty() {
        return fail_local(
            ctx,
            "Uma regra “permitir” precisa de ao menos um critério (ferramenta, contém, \
             começa com, caminho ou domínio).",
        );
    }
    rule.insert("effect".into(), json!(effect));
    if let Some(r) = opt(s.get_r_reason()) {
        rule.insert("reason".into(), json!(r));
    }
    model(|m| m.rules.push(Value::Object(rule)));
    s.set_r_tool("".into());
    s.set_r_contains("".into());
    s.set_r_starts_with("".into());
    s.set_r_path_prefix("".into());
    s.set_r_domain("".into());
    s.set_r_reason("".into());
    s.set_error("".into());
    sync_rules(ctx);
}

fn save_rules(ctx: &Ctx) {
    clear_messages(ctx);
    let rules = model(|m| m.rules.clone());
    ctx.ui().global::<SettingsState>().set_loading(true);
    ctx.call(
        "settings:rules_saved",
        methods::CONFIG_POLICY_SET,
        json!({"rules": rules}),
    );
}

fn preview_rule(ctx: &Ctx) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    let tool = s.get_p_tool().trim().to_string();
    if tool.is_empty() {
        return fail_local(ctx, "Informe a ferramenta a testar (ex.: shell.exec).");
    }
    let raw = s.get_p_args().trim().to_string();
    let args = if raw.is_empty() {
        json!({})
    } else {
        match serde_json::from_str::<Value>(&raw) {
            Ok(v) if v.is_object() => v,
            Ok(_) => return fail_local(ctx, "Argumentos: o JSON precisa ser um objeto."),
            Err(e) => return fail_local(ctx, format!("Argumentos: JSON inválido ({e}).")),
        }
    };
    s.set_error("".into());
    let rules = model(|m| m.rules.clone());
    ctx.call(
        "settings:preview",
        methods::CONFIG_POLICY_PREVIEW,
        json!({"tool": tool, "args": args, "rules": rules}),
    );
}

fn matchers_text(rule: &Value) -> String {
    let parts: Vec<String> = MATCHERS
        .iter()
        .filter_map(|(k, label)| {
            let v = rule[*k].as_str()?;
            Some(if label.is_empty() {
                v.to_string()
            } else {
                format!("{label} “{v}”")
            })
        })
        .collect();
    if parts.is_empty() {
        "qualquer ação".into()
    } else {
        parts.join(" · ")
    }
}

fn sync_rules(ctx: &Ctx) {
    let (rows, dirty) = model(|m| {
        let rows: Vec<RuleRow> = m
            .rules
            .iter()
            .map(|r| RuleRow {
                matchers: matchers_text(r).into(),
                effect: r["effect"].as_str().unwrap_or("ask").into(),
                reason: r["reason"].as_str().unwrap_or("").into(),
            })
            .collect();
        (rows, m.rules != m.saved_rules)
    });
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    s.set_rules(ModelRc::new(VecModel::from(rows)));
    s.set_rules_dirty(dirty);
}

fn verdict_label(v: &str) -> (&'static str, &'static str) {
    match v {
        "allow" => ("Permitir", "success"),
        "deny" => ("Negar", "error"),
        _ => ("Perguntar", "warning"),
    }
}

// ------------------------------------------------------------------ replies --

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(as_text).collect())
        .unwrap_or_default()
}

fn apply_config(ctx: &Ctx, cfg: Value) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    s.set_loading(false);
    let num = |sec: &str, k: &str| -> slint::SharedString {
        cfg[sec][k]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_default()
            .into()
    };
    s.set_config_path(cfg["path"].as_str().unwrap_or("").into());
    s.set_workspace_path(cfg["workspace_path"].as_str().unwrap_or("").into());
    s.set_workspace(cfg["workspace"].as_str().unwrap_or("").into());
    s.set_approval_timeout(num("daemon", "approval_timeout_secs"));
    s.set_notify(cfg["daemon"]["notify"].as_bool().unwrap_or(true));
    s.set_max_steps(num("limits", "max_steps"));
    s.set_max_tokens_per_call(num("limits", "max_tokens_per_call"));
    s.set_budget_tokens(num("limits", "budget_tokens"));
    s.set_compact_at_tokens(num("limits", "compact_at_tokens"));
    let rules: Vec<Value> = cfg["policy"]["rules"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let section = s.get_section().to_string();
    let keep_draft = s.get_rules_dirty();
    let keep_json = s.get_section_json_dirty();
    model(|m| {
        m.saved_rules = rules.clone();
        if !keep_draft {
            m.rules = rules;
        }
        m.config = cfg;
    });
    sync_rules(ctx);
    if keep_draft || keep_json {
        s.set_notice_level("warning".into());
        s.set_notice(
            "Configuração recarregada. Suas alterações não salvas nas regras e no editor de seção foram mantidas; salve-as ou use “Descartar alterações” para voltar ao arquivo."
                .into(),
        );
    }
    if !section.is_empty() && !keep_json {
        pick_section(ctx, &section);
    }
}

/// Mensagem de sucesso de uma gravação, com avisos e reinício pendente.
fn saved_notice(ctx: &Ctx, section: &str, v: &Value) {
    let warnings = list(&v["warnings"]);
    let restart = list(&v["restart_required"]);
    let mut msg = if section.is_empty() {
        String::from("Salvo e recarregado pelo daemon.")
    } else {
        format!("Salvo e recarregado pelo daemon. Seção “{section}”.")
    };
    if !warnings.is_empty() {
        msg.push_str(&format!(" Avisos: {}.", warnings.join("; ")));
    }
    if !restart.is_empty() {
        msg.push_str(&format!(
            " Reinicie o daemon para aplicar: {}.",
            restart.join(", ")
        ));
    }
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    s.set_error("".into());
    s.set_notice_level(
        if warnings.is_empty() && restart.is_empty() {
            "success"
        } else {
            "warning"
        }
        .into(),
    );
    s.set_notice(msg.into());
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let s = ui.global::<SettingsState>();
    let (action, saved_section) = action.split_once(':').unwrap_or((action, ""));
    match (action, result) {
        ("config", Ok(v)) => apply_config(ctx, v),
        ("saved" | "rules_saved", Ok(v)) => {
            s.set_loading(false);
            if !saved_section.is_empty() && saved_section == s.get_section().as_str() {
                s.set_section_json_dirty(false);
            }
            if action == "rules_saved" {
                // O daemon aceitou exatamente este rascunho: ele deixa de estar pendente.
                model(|m| m.saved_rules = m.rules.clone());
                sync_rules(ctx);
            }
            saved_notice(ctx, saved_section, &v);
            // Relê para mostrar o que ficou gravado de fato.
            ctx.call("settings:config", methods::CONFIG_GET, json!({}));
        }
        ("preview", Ok(v)) => {
            let (label, level) = verdict_label(v["verdict"].as_str().unwrap_or(""));
            let reason = v["reason"].as_str().unwrap_or("");
            let summary = v["summary"].as_str().unwrap_or("");
            let mut text = format!("Efeito: {label}");
            if !reason.is_empty() {
                text.push_str(&format!(" — {reason}"));
            }
            if !summary.is_empty() {
                text.push_str(&format!(" ({summary})"));
            }
            s.set_preview_level(level.into());
            s.set_preview(text.into());
        }
        (action, Err(e)) => {
            s.set_loading(false);
            s.set_notice("".into());
            let what = match action {
                "config" => "ler a configuração",
                "preview" => "pré-visualizar",
                "rules_saved" => "salvar as regras",
                _ if !saved_section.is_empty() => "salvar a seção",
                _ => "salvar",
            };
            let what = if saved_section.is_empty() {
                what.to_string()
            } else {
                format!("{what} “{saved_section}”")
            };
            s.set_error(format!("Não foi possível {what}: {e}").into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}

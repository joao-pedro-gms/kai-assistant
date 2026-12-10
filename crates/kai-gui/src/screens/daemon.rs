//! Daemon e diagnóstico: daemon.status, daemon.doctor, daemon.reload e
//! daemon.shutdown (dois passos). Desconectado, inicia o daemon pela ação local.

use super::Reply;
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{DaemonKv, DaemonState};
use crate::{with, Ctx};
use kai_protocol::methods;
use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;

pub fn wire(ctx: &Rc<Ctx>) {
    let ui = ctx.ui();
    let st = ui.global::<DaemonState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, refresh));
    let w = ctx.weak();
    st.on_run_doctor(move || with(&w, doctor));
    let w = ctx.weak();
    st.on_reload(move || {
        with(&w, |c| {
            let ui = c.ui();
            let st = ui.global::<DaemonState>();
            st.set_reloading(true);
            st.set_error("".into());
            c.call("daemon:reload", methods::DAEMON_RELOAD, json!({}));
        })
    });
    let w = ctx.weak();
    st.on_ask_shutdown(move || {
        with(&w, |c| {
            c.ui().global::<DaemonState>().set_confirm_shutdown(true)
        })
    });
    let w = ctx.weak();
    st.on_cancel_shutdown(move || {
        with(&w, |c| {
            c.ui().global::<DaemonState>().set_confirm_shutdown(false)
        })
    });
    let w = ctx.weak();
    st.on_shutdown(move || {
        with(&w, |c| {
            // Só depois do primeiro passo.
            if !c.ui().global::<DaemonState>().get_confirm_shutdown() {
                return;
            }
            c.ui().global::<DaemonState>().set_confirm_shutdown(false);
            c.call("daemon:shutdown", methods::SHUTDOWN, json!({}));
        })
    });
    let w = ctx.weak();
    st.on_start(move || with(&w, |c| c.start_daemon()));
}

/// A conexão caiu: encerra fases pendentes e deixa a causa e a saída visíveis.
pub fn on_disconnected(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<DaemonState>();
    let mut note = String::from("A conexão com o daemon caiu.");
    if ui.global::<crate::ui::AppState>().get_daemon_starting() {
        note = "Aguardando o daemon responder no socket mostrado. Se não subir, veja a alternativa manual."
            .into();
    } else if st.get_shutdown_requested() {
        note = "O daemon foi desligado a pedido. Use Iniciar o daemon para voltar.".into();
    } else if st.get_loading() {
        note = "A conexão caiu ao ler o estado do daemon. Os dados abaixo podem estar incompletos."
            .into();
    } else if st.get_doctor_loading() {
        note = "A conexão caiu durante o diagnóstico. Execute-o de novo quando o daemon voltar."
            .into();
    } else if st.get_reloading() {
        note = "A conexão caiu durante a recarga; não é possível afirmar que a configuração foi aplicada.".into();
    }
    st.set_loading(false);
    st.set_doctor_loading(false);
    st.set_reloading(false);
    st.set_pending_phase("".into());
    st.set_unreachable_note(note.into());
}

pub fn on_enter(ctx: &Ctx) {
    refresh(ctx);
    doctor(ctx);
}

fn refresh(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<DaemonState>();
    st.set_loading(true);
    st.set_pending_phase("Lendo o estado do daemon…".into());
    st.set_error("".into());
    ctx.call("daemon:status", methods::STATUS, json!({}));
}

fn doctor(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<DaemonState>();
    st.set_doctor_loading(true);
    st.set_pending_phase("Executando o diagnóstico…".into());
    ctx.call("daemon:doctor", methods::DOCTOR, json!({}));
}

fn kv(key: &str, value: impl Into<String>) -> DaemonKv {
    DaemonKv {
        key: key.into(),
        value: value.into().into(),
    }
}

fn rows(v: Vec<DaemonKv>) -> ModelRc<DaemonKv> {
    ModelRc::new(VecModel::from(v))
}

fn strings(v: &Value) -> ModelRc<SharedString> {
    let list: Vec<SharedString> = v
        .as_array()
        .map(|a| a.iter().map(|x| fmt::text(x).into()).collect())
        .unwrap_or_default();
    ModelRc::new(VecModel::from(list))
}

fn join(v: &Value) -> String {
    let s: Vec<String> = v
        .as_array()
        .map(|a| a.iter().map(fmt::text).collect())
        .unwrap_or_default();
    if s.is_empty() {
        "nenhum".into()
    } else {
        s.join(", ")
    }
}

fn providers(v: &Value, with_key: bool) -> String {
    let list: Vec<String> = v
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| {
                    let mut s = format!(
                        "{} ({})",
                        p["name"].as_str().unwrap_or("?"),
                        p["kind"].as_str().unwrap_or("?")
                    );
                    if with_key {
                        s.push_str(match p["configured_secret"].as_bool() {
                            Some(true) => " — chave configurada",
                            Some(false) => " — sem chave",
                            None => "",
                        });
                    }
                    s
                })
                .collect()
        })
        .unwrap_or_default();
    if list.is_empty() {
        "nenhum".into()
    } else {
        list.join("\n")
    }
}

fn count_label(k: &str) -> String {
    match k {
        "sessions" => "Sessões".into(),
        "runs" => "Execuções".into(),
        "actions" => "Ações".into(),
        "pending_approvals" => "Aprovações pendentes".into(),
        "jobs" => "Jobs ativos".into(),
        other => format!("Contagem: {other}"),
    }
}

fn exists(path: &Value, ok: &Value) -> String {
    let p = fmt::text(path);
    match ok.as_bool() {
        Some(true) => p,
        Some(false) => format!("{p} (não existe)"),
        None => p,
    }
}

fn status_rows(v: &Value) -> Vec<DaemonKv> {
    let mut out = Vec::new();
    let mut push = |k: &str, val: Option<String>| {
        if let Some(val) = val.filter(|s| !s.is_empty()) {
            out.push(kv(k, val));
        }
    };
    push("Versão", v.get("version").map(fmt::text));
    push("Protocolo", v.get("protocol").map(fmt::text));
    push("PID", v.get("pid").map(fmt::text));
    push("Ativo há", v["uptime_secs"].as_u64().map(fmt::duration));
    push("Workspace", v.get("workspace").map(fmt::text));
    push("Socket", v.get("socket").map(fmt::text));
    if v.get("providers").is_some() {
        push("Provedores", Some(providers(&v["providers"], false)));
    }
    if v.get("mcp_servers").is_some() {
        push("Servidores MCP", Some(join(&v["mcp_servers"])));
    }
    if let Some(c) = v["counts"].as_object() {
        for (k, n) in c {
            out.push(kv(&count_label(k), fmt::text(n)));
        }
    }
    out
}

fn doctor_rows(v: &Value) -> Vec<DaemonKv> {
    let mut out = vec![];
    if v.get("socket").is_some() {
        out.push(kv("Socket", exists(&v["socket"], &v["socket_exists"])));
    }
    if v.get("workspace").is_some() {
        out.push(kv(
            "Workspace",
            exists(&v["workspace"], &v["workspace_exists"]),
        ));
    }
    if let Some(db) = v["db"].as_str() {
        out.push(kv("Banco de dados", db));
    }
    if let Some(m) = v["memory"].as_object() {
        out.push(kv(
            "Memória",
            format!(
                "{} arquivo(s), {} trecho(s)",
                fmt::text(&m.get("files").cloned().unwrap_or(json!(0))),
                fmt::text(&m.get("chunks").cloned().unwrap_or(json!(0)))
            ),
        ));
        let emb = m
            .get("embedding_model")
            .map(fmt::text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "não configurado".into());
        out.push(kv("Modelo de embeddings", emb));
    }
    if let Some(n) = v.get("skills") {
        out.push(kv("Skills", fmt::text(n)));
    }
    if let Some(n) = v.get("policy_rules") {
        out.push(kv("Regras de política", fmt::text(n)));
    }
    if v.get("providers").is_some() {
        out.push(kv("Provedores", providers(&v["providers"], true)));
    }
    if v.get("mcp_servers").is_some() {
        out.push(kv("Servidores MCP", join(&v["mcp_servers"])));
    }
    out
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<DaemonState>();
    match (action, result) {
        ("status", Ok(v)) => {
            st.set_loading(false);
            st.set_pending_phase("".into());
            st.set_unreachable_note("".into());
            st.set_status(rows(status_rows(&v)));
        }
        ("doctor", Ok(v)) => {
            st.set_doctor_loading(false);
            st.set_pending_phase("".into());
            st.set_doctor(rows(doctor_rows(&v)));
            st.set_warnings(strings(&v["warnings"]));
            st.set_doctor_json(serde_json::to_string_pretty(&v).unwrap_or_default().into());
        }
        ("reload", Ok(v)) => {
            st.set_reloading(false);
            st.set_pending_phase("".into());
            let warns = v["warnings"].as_array().map(|a| a.len()).unwrap_or(0);
            st.set_reload_note(
                if warns == 0 {
                    "Configuração recarregada.".to_string()
                } else {
                    format!("Configuração recarregada com {warns} aviso(s).")
                }
                .into(),
            );
            st.set_reload_warnings(strings(&v["warnings"]));
            st.set_restart_required(strings(&v["restart_required"]));
            ctx.toast("success", "Configuração recarregada.");
            refresh(ctx);
            doctor(ctx);
        }
        ("shutdown", Ok(_)) => {
            // O comando foi aceito; o estado só muda quando a conexão cair.
            st.set_shutdown_requested(true);
            ctx.ui()
                .global::<crate::ui::AppState>()
                .set_conn_status("Desligando o daemon…".into());
            ctx.toast("info", "Desligamento solicitado ao daemon.");
        }
        (_, Err(e)) => {
            st.set_loading(false);
            st.set_doctor_loading(false);
            st.set_reloading(false);
            st.set_pending_phase("".into());
            let what = match action {
                "status" => "ler o estado",
                "doctor" => "executar o diagnóstico",
                "reload" => "recarregar a configuração",
                "shutdown" => "desligar o daemon",
                _ => "concluir",
            };
            if action == "reload" {
                st.set_reload_note("".into());
            }
            st.set_error(format!("Não foi possível {what}: {e}").into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}

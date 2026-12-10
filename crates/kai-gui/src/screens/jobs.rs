//! Jobs: listar (job.list), criar (job.add) e desativar (job.cancel).
//! O daemon grava todo job com o perfil "job" e ignora outro perfil, então a
//! tela não oferece escolha de perfil. Não há reativar, executar agora nem
//! remover no protocolo.
//!
//! `job.list` devolve `JobInfo` e, em daemons novos, `last_attempt_at`,
//! `last_attempt_status` e `last_attempt_error`. A leitura tolera a ausência
//! desses campos e mantém "último início" separado de "última tentativa".

use super::Reply;
use crate::fmt;
use crate::sound::Sfx;
use crate::ui::{JobRow, JobsState};
use crate::{with, Ctx};
use kai_protocol::{methods, JobInfo, SessionInfo};
use serde_json::json;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    // Ids das sessões na ordem das opções (a opção 0 é "nova sessão automática").
    static SESSION_IDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    // Job id → sessão, para "abrir sessão do job".
    static JOB_SESSIONS: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    static SUBMITTED: RefCell<Option<(SharedString, SharedString)>> = const { RefCell::new(None) };
}

const UNITS: [i64; 3] = [1, 60, 3600];

pub fn wire(ctx: &Rc<Ctx>) {
    SESSION_IDS.with(|s| s.borrow_mut().clear());
    JOB_SESSIONS.with(|m| m.borrow_mut().clear());
    SUBMITTED.with(|s| s.borrow_mut().take());
    let ui = ctx.ui();
    let st = ui.global::<JobsState>();
    let w = ctx.weak();
    st.on_refresh(move || with(&w, refresh));
    let w = ctx.weak();
    st.on_create(move || with(&w, create));
    let w = ctx.weak();
    st.on_disable(move |id| with(&w, |c| disable(c, id.as_str())));
    let w = ctx.weak();
    st.on_open_session(move |id| with(&w, |c| open_session(c, id.as_str())));
}

pub fn on_enter(ctx: &Ctx) {
    refresh(ctx);
}

fn refresh(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<JobsState>();
    st.set_loading(true);
    st.set_error("".into());
    ctx.call("jobs:list", methods::JOB_LIST, json!({}));
    ctx.call("jobs:sessions", methods::SESSION_LIST, json!({}));
}

/// Converte o intervalo digitado em segundos (mínimo do daemon: 5 s).
pub fn interval_secs(text: &str, unit_index: i32) -> Result<i64, String> {
    let n: i64 = text
        .trim()
        .parse()
        .map_err(|_| "Use um número inteiro. O intervalo mínimo é de 5 segundos.".to_string())?;
    let mult = UNITS.get(unit_index.max(0) as usize).copied().unwrap_or(1);
    let secs = n
        .checked_mul(mult)
        .ok_or("O intervalo é grande demais. Use um valor menor.")?;
    if secs < 5 {
        return Err("O intervalo mínimo é de 5 segundos.".into());
    }
    Ok(secs)
}

fn create(ctx: &Ctx) {
    let ui = ctx.ui();
    let st = ui.global::<JobsState>();
    if st.get_creating() {
        return;
    }
    st.set_error("".into());
    st.set_interval_error("".into());
    st.set_create_notice("".into());
    let raw_name = st.get_name();
    let raw_prompt = st.get_prompt();
    let name = raw_name.trim();
    let prompt = raw_prompt.trim();
    if name.is_empty() {
        st.set_error("Dê um nome ao job.".into());
        return;
    }
    if prompt.is_empty() {
        st.set_error("Escreva o prompt que o job vai executar.".into());
        return;
    }
    let secs = match interval_secs(&st.get_interval_text(), st.get_unit_index()) {
        Ok(s) => s,
        Err(e) => {
            st.set_interval_error(e.into());
            return;
        }
    };
    let mut params = json!({"name": name, "interval_secs": secs, "prompt": prompt});
    let idx = st.get_session_index();
    if idx > 0 {
        if let Some(id) = SESSION_IDS.with(|s| s.borrow().get(idx as usize - 1).cloned()) {
            params["session_id"] = json!(id);
        }
    }
    SUBMITTED.with(|s| *s.borrow_mut() = Some((raw_name, raw_prompt)));
    st.set_creating(true);
    ctx.call("jobs:added", methods::JOB_ADD, params);
}

fn disable(ctx: &Ctx, id: &str) {
    ctx.ui().global::<JobsState>().set_error("".into());
    ctx.call("jobs:disabled", methods::JOB_CANCEL, json!({"job_id": id}));
}

fn open_session(ctx: &Ctx, job_id: &str) {
    let sid = JOB_SESSIONS.with(|m| {
        m.borrow()
            .iter()
            .find(|(j, _)| j == job_id)
            .map(|(_, s)| s.clone())
    });
    if let Some(sid) = sid.filter(|s| !s.is_empty()) {
        super::chat::open_session(ctx, &sid);
        ctx.navigate("chat");
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn job_row(j: &JobInfo, now: i64) -> JobRow {
    let next = if !j.enabled {
        "não executa mais".to_string()
    } else if j.next_run_at <= now {
        "Próxima tentativa: agendada para agora".to_string()
    } else {
        format!(
            "Próxima tentativa em {}",
            fmt::duration((j.next_run_at - now) as u64)
        )
    };
    let last = if j.last_run.is_empty() {
        "Nenhum início registrado".to_string()
    } else {
        format!("Último início informado: {}", fmt::day_time(&j.last_run))
    };
    let attempt_status = match j.last_attempt_status.as_str() {
        "attempting" => "tentando iniciar",
        "started" => "iniciada",
        "failed" => "falha ao iniciar",
        _ => "",
    };
    let attempt = if attempt_status.is_empty() {
        String::new()
    } else if j.last_attempt_at.is_empty() {
        format!("Última tentativa: {attempt_status}")
    } else {
        format!(
            "Última tentativa: {} · {attempt_status}",
            fmt::day_time(&j.last_attempt_at)
        )
    };
    JobRow {
        id: j.id.clone().into(),
        name: j.name.clone().into(),
        interval: format!("a cada {}", fmt::duration(j.interval_secs.max(0) as u64)).into(),
        prompt: j.prompt.clone().into(),
        session: j.session_id.clone().into(),
        enabled: j.enabled,
        next: next.into(),
        last: last.into(),
        attempt: attempt.into(),
        attempt_error: j.last_attempt_error.as_str().into(),
    }
}

pub fn on_reply(ctx: &Ctx, action: &str, result: Reply) {
    let ui = ctx.ui();
    let st = ui.global::<JobsState>();
    match (action, result) {
        ("list", Ok(v)) => {
            st.set_loading(false);
            let list: Vec<JobInfo> = serde_json::from_value(v).unwrap_or_default();
            JOB_SESSIONS.with(|m| {
                *m.borrow_mut() = list
                    .iter()
                    .map(|j| (j.id.clone(), j.session_id.clone()))
                    .collect()
            });
            let now = now_secs();
            let rows: Vec<JobRow> = list.iter().map(|j| job_row(j, now)).collect();
            st.set_items(ModelRc::new(VecModel::from(rows)));
        }
        ("sessions", Ok(v)) => {
            let list: Vec<SessionInfo> = serde_json::from_value(v).unwrap_or_default();
            // Mantém a sessão escolhida se ela ainda existir.
            let prev = st.get_session_index();
            let prev_id = SESSION_IDS.with(|s| {
                (prev > 0)
                    .then(|| s.borrow().get(prev as usize - 1).cloned())
                    .flatten()
            });
            let mut opts: Vec<SharedString> = vec!["Nova sessão automática".into()];
            opts.extend(list.iter().map(|s| SharedString::from(s.title.as_str())));
            SESSION_IDS.with(|s| *s.borrow_mut() = list.iter().map(|x| x.id.clone()).collect());
            let idx = prev_id
                .and_then(|id| list.iter().position(|s| s.id == id))
                .map(|p| p as i32 + 1)
                .unwrap_or(0);
            st.set_session_options(ModelRc::new(VecModel::from(opts)));
            st.set_session_index(idx);
        }
        ("added", Ok(v)) => {
            st.set_creating(false);
            if let Some((name, prompt)) = SUBMITTED.with(|s| s.borrow_mut().take()) {
                if st.get_name() == name {
                    st.set_name("".into());
                }
                if st.get_prompt() == prompt {
                    st.set_prompt("".into());
                }
            }
            let name = v["name"].as_str().unwrap_or("job").to_string();
            st.set_create_notice(format!("Job “{name}” criado.").into());
            ctx.toast("success", format!("Job “{name}” criado."));
            refresh(ctx);
        }
        ("disabled", Ok(v)) => {
            if v["ok"].as_bool() == Some(false) {
                st.set_error("O daemon não encontrou esse job.".into());
                ctx.play(Sfx::Error);
            } else {
                ctx.toast("info", "Job desativado.");
            }
            refresh(ctx);
        }
        (_, Err(e)) => {
            if action == "list" {
                st.set_loading(false);
            }
            if action == "added" {
                st.set_creating(false);
                SUBMITTED.with(|s| s.borrow_mut().take());
            }
            let what = match action {
                "list" => "listar os jobs",
                "sessions" => "listar as sessões",
                "added" => "criar o job",
                "disabled" => "desativar o job",
                _ => "concluir",
            };
            st.set_error(format!("Não foi possível {what}: {e}").into());
            ctx.play(Sfx::Error);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::interval_secs;

    #[test]
    fn interval_conversion() {
        assert_eq!(interval_secs("10", 1), Ok(600));
        assert_eq!(interval_secs(" 2 ", 2), Ok(7200));
        assert_eq!(interval_secs("5", 0), Ok(5));
        assert!(interval_secs("4", 0).is_err());
        assert!(interval_secs("x", 1).is_err());
        assert!(interval_secs("-1", 2).is_err());
    }
}

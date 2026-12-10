//! Jobs: listar, criar (nome, intervalo, prompt, sessão opcional), desativar
//! e abrir a sessão do job — conforme job.list / job.add / job.cancel.

mod common;
use common::{daemon_with_session, exists, press, type_into, H};
use kai_gui::backend::Call;
use kai_gui::ui::{AppState, JobsState};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model};

fn daemon(c: &Call) -> Result<Value, String> {
    Ok(match c.method.as_str() {
        "job.list" => json!([
            {"id": "j1", "name": "backup", "session_id": "s9", "interval_secs": 3600,
             "prompt": "faça o backup", "profile": "job", "next_run_at": 0, "enabled": true,
             "last_run": "2026-12-09T08:00:00Z"},
            {"id": "j2", "name": "limpeza", "session_id": "s8", "interval_secs": 90,
             "prompt": "limpe /tmp", "profile": "job", "next_run_at": 0, "enabled": false,
             "last_run": "", "last_attempt_at": "2026-12-09T09:58:00Z",
             "last_attempt_status": "failed", "last_attempt_error": "sessão ocupada"}
        ]),
        "job.add" => json!({"id": "j3", "name": "novo", "session_id": "s7", "interval_secs": 600,
                            "prompt": "p", "profile": "job", "next_run_at": 0, "enabled": true}),
        "job.cancel" => json!({"ok": true}),
        _ => daemon_with_session()(c)?,
    })
}

fn open() -> H {
    let h = H::new();
    h.fake.respond_with(daemon);
    h.connect();
    h.fake.clear();
    h.ctx.navigate("jobs");
    h.settle();
    h
}

#[test]
fn entering_lists_jobs_and_sessions() {
    let h = open();
    let m = h.fake.methods();
    assert!(m.contains(&"job.list".to_string()), "{m:?}");
    assert!(m.contains(&"session.list".to_string()), "{m:?}");
    let st = h.ui.global::<JobsState>();
    let items = st.get_items();
    assert_eq!(items.row_count(), 2);
    let a = items.row_data(0).unwrap();
    assert_eq!(a.name, "backup");
    assert!(a.enabled);
    assert_eq!(a.interval, "a cada 1 h 0 min");
    assert!(!items.row_data(1).unwrap().enabled);
    // Opções de sessão: automática + as do daemon.
    let opts = st.get_session_options();
    assert_eq!(opts.row_data(0).unwrap(), "Nova sessão automática");
    assert_eq!(opts.row_data(1).unwrap(), "Planejamento");
}

#[test]
fn refresh_lists_again() {
    let h = open();
    h.fake.clear();
    press(&h.ui, "Atualizar");
    h.settle();
    assert!(h.fake.methods().contains(&"job.list".to_string()));
}

#[test]
fn create_sends_exact_params() {
    let h = open();
    h.fake.clear();
    type_into(&h.ui, "Nome do job", " relatório ");
    type_into(&h.ui, "Intervalo", "10");
    h.ui.global::<JobsState>().set_unit_index(1); // minutos
    type_into(&h.ui, "Prompt do job", "resuma o dia");
    press(&h.ui, "Criar job");
    h.settle();
    let call = h.fake.last("job.add").unwrap();
    assert_eq!(
        call.params,
        json!({"name": "relatório", "interval_secs": 600, "prompt": "resuma o dia"})
    );
    let st = h.ui.global::<JobsState>();
    assert_eq!(st.get_name(), "");
    assert_eq!(st.get_prompt(), "");
    assert!(h.fake.methods().contains(&"job.list".to_string()));
}

#[test]
fn create_with_existing_session_sends_session_id() {
    let h = open();
    h.fake.clear();
    type_into(&h.ui, "Nome do job", "x");
    type_into(&h.ui, "Intervalo", "2");
    h.ui.global::<JobsState>().set_unit_index(2); // horas
    type_into(&h.ui, "Prompt do job", "y");
    h.ui.global::<JobsState>().set_session_index(1); // Planejamento
    press(&h.ui, "Criar job");
    h.settle();
    let call = h.fake.last("job.add").unwrap();
    assert_eq!(call.params["session_id"], "s1");
    assert_eq!(call.params["interval_secs"], 7200);
}

#[test]
fn create_validates_locally() {
    for (name, interval, unit, prompt) in [
        ("", "10", 1, "p"),
        ("n", "10", 1, "   "),
        ("n", "abc", 1, "p"),
        ("n", "3", 0, "p"), // < 5 s
    ] {
        let h = open();
        h.fake.clear();
        type_into(&h.ui, "Nome do job", name);
        type_into(&h.ui, "Intervalo", interval);
        h.ui.global::<JobsState>().set_unit_index(unit);
        type_into(&h.ui, "Prompt do job", prompt);
        press(&h.ui, "Criar job");
        h.settle();
        assert!(
            h.fake.last("job.add").is_none(),
            "{name}/{interval}/{prompt}"
        );
        let st = h.ui.global::<JobsState>();
        assert!(!st.get_error().is_empty() || !st.get_interval_error().is_empty());
    }
}

#[test]
fn create_error_is_shown_and_form_kept() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "job.add" => Err("parâmetro 'prompt' obrigatório".into()),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("jobs");
    h.settle();
    type_into(&h.ui, "Nome do job", "n");
    type_into(&h.ui, "Prompt do job", "p");
    press(&h.ui, "Criar job");
    h.settle();
    let st = h.ui.global::<JobsState>();
    assert!(
        st.get_error().contains("obrigatório"),
        "{} {:?}",
        st.get_error(),
        h.fake.methods()
    );
    assert_eq!(st.get_name(), "n");
    assert!(h.played().contains(&kai_gui::sound::Sfx::Error));
}

#[test]
fn disable_calls_job_cancel() {
    let h = open();
    h.fake.clear();
    assert!(!exists(&h.ui, "Desativar job limpeza"), "já desativado");
    press(&h.ui, "Desativar job backup");
    h.settle();
    assert_eq!(
        h.fake.last("job.cancel").unwrap().params,
        json!({"job_id": "j1"})
    );
    assert!(h.fake.methods().contains(&"job.list".to_string()));
}

#[test]
fn disable_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "job.cancel" => Err("falhou".into()),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("jobs");
    h.settle();
    press(&h.ui, "Desativar job backup");
    h.settle();
    assert!(h.ui.global::<JobsState>().get_error().contains("falhou"));
}

#[test]
fn open_job_session_goes_to_chat() {
    let h = open();
    h.fake.clear();
    press(&h.ui, "Abrir sessão do job limpeza");
    h.settle();
    assert_eq!(
        h.fake.last("session.get").unwrap().params["session_id"],
        "s8"
    );
    assert_eq!(h.ui.global::<AppState>().get_screen(), "chat");
}

#[test]
fn list_error_is_shown() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "job.list" => Err("sem banco".into()),
        _ => daemon(c),
    });
    h.connect();
    h.ctx.navigate("jobs");
    h.settle();
    assert!(h.ui.global::<JobsState>().get_error().contains("sem banco"));
}

#[test]
fn narrow_window_stacks_form_and_list() {
    let h = open();
    common::sized(&h.ui, 600.0);
    // A lista fica abaixo do formulário (fora da área visível sem rolar).
    assert!(exists(&h.ui, "Criar job"));
    assert!(exists(&h.ui, "Nome do job"));
}

#[test]
fn default_interval_is_one_hour() {
    let h = open();
    h.fake.clear();
    type_into(&h.ui, "Nome do job", "n");
    type_into(&h.ui, "Prompt do job", "p");
    press(&h.ui, "Criar job");
    h.settle();
    assert_eq!(
        h.fake.last("job.add").unwrap().params["interval_secs"],
        3600
    );
}

#[test]
fn attempt_state_and_error_are_separate_from_the_last_run() {
    let h = open();
    let a = h.ui.global::<JobsState>().get_items().row_data(0).unwrap();
    assert!(a.last.contains("08:00"), "{}", a.last);
    assert_eq!(a.attempt, "");
    let b = h.ui.global::<JobsState>().get_items().row_data(1).unwrap();
    assert!(
        b.attempt.contains("09:58") && b.attempt.contains("falha ao iniciar"),
        "{}",
        b.attempt
    );
    assert_eq!(b.attempt_error, "sessão ocupada");
    assert_eq!(b.next, "não executa mais");
}

#[test]
fn an_old_daemon_without_attempt_fields_still_lists_jobs() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "job.list" => Ok(json!([{"id": "j1", "name": "backup", "session_id": "s1",
            "interval_secs": 60, "prompt": "p", "profile": "job", "next_run_at": 0,
            "enabled": true, "last_run": ""}])),
        _ => daemon_with_session()(c),
    });
    h.connect();
    h.ctx.navigate("jobs");
    h.settle();
    let st = h.ui.global::<JobsState>();
    let row = st.get_items().row_data(0).unwrap();
    assert_eq!(row.name, "backup");
    assert_eq!(row.attempt, "");
    assert_eq!(row.attempt_error, "");
    assert!(row.next.contains("agendada") || row.next.contains("Próxima tentativa em"));
}

#[test]
fn creating_blocks_duplicates_and_keeps_a_newer_draft() {
    let h = open();
    h.fake.clear();
    type_into(&h.ui, "Nome do job", "primeiro");
    type_into(&h.ui, "Prompt do job", "p1");
    let st = h.ui.global::<JobsState>();
    st.invoke_create();
    assert!(st.get_creating());
    st.invoke_create();
    assert_eq!(
        h.fake.methods().iter().filter(|m| *m == "job.add").count(),
        1
    );
    st.set_name("segundo".into());
    h.settle();
    assert_eq!(st.get_name(), "segundo");
    assert!(!st.get_creating());
    assert!(st.get_create_notice().contains("novo") || st.get_create_notice().contains("criado"));
}

#[test]
fn interval_error_points_to_the_field() {
    let h = open();
    type_into(&h.ui, "Nome do job", "n");
    type_into(&h.ui, "Prompt do job", "p");
    type_into(&h.ui, "Intervalo", "0");
    press(&h.ui, "Criar job");
    h.settle();
    let st = h.ui.global::<JobsState>();
    assert!(st.get_interval_error().contains("5 segundos"));
    assert_eq!(st.get_error(), "");
}

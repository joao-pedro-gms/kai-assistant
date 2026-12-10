//! Conversa: cada controle → chamada ao daemon → estado na tela.

mod common;
use common::{daemon_with_session, press, H};
use kai_gui::sound::Sfx;
use kai_gui::ui::{AppState, ChatState};
use serde_json::json;
use slint::{ComponentHandle, Model};

fn chat(h: &H) -> ChatState<'_> {
    h.ui.global::<ChatState>()
}

fn texts(h: &H) -> Vec<(String, String)> {
    chat(h)
        .get_messages()
        .iter()
        .map(|m| {
            let t: Vec<String> = m.segs.iter().map(|s| s.text.to_string()).collect();
            (m.role.to_string(), t.join("|"))
        })
        .collect()
}

#[test]
fn connecting_loads_sessions_history_and_status() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    let m = h.fake.methods();
    for needed in [
        "session.list",
        "session.get",
        "approval.list",
        "daemon.status",
    ] {
        assert!(m.iter().any(|x| x == needed), "faltou {needed}: {m:?}");
    }
    assert!(h.ui.global::<AppState>().get_connected());
    assert_eq!(chat(&h).get_session_title(), "Planejamento");
    assert_eq!(
        texts(&h),
        vec![
            ("user".into(), "oi".into()),
            ("assistant".into(), "olá!".into())
        ]
    );
}

#[test]
fn send_button_sends_prompt_and_clears_draft() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    chat(&h).set_draft("resuma o README".into());
    press(&h.ui, "Enviar mensagem");
    h.settle();
    let call = h.fake.last("session.send").expect("session.send");
    assert_eq!(call.params["session_id"], "s1");
    assert_eq!(call.params["prompt"], "resuma o README");
    assert_eq!(chat(&h).get_draft(), "");
    assert!(chat(&h).get_busy());
    assert!(h.played().contains(&Sfx::Send));
}

#[test]
fn sending_without_session_creates_one_first() {
    let h = H::new();
    h.fake.respond_with(|c| {
        Ok(match c.method.as_str() {
            "session.list" | "approval.list" => json!([]),
            "session.create" => json!({"id": "s9", "title": "nova sessão", "cwd": "/w",
                "profile": "interactive", "created_at": "", "updated_at": ""}),
            "session.send" => json!({"run_id": "r1"}),
            _ => json!({}),
        })
    });
    h.connect();
    chat(&h).set_draft("olá".into());
    press(&h.ui, "Enviar mensagem");
    h.settle();
    let m = h.fake.methods();
    let create = m
        .iter()
        .position(|x| x == "session.create")
        .expect("create");
    let send = m.iter().position(|x| x == "session.send").expect("send");
    assert!(create < send);
    assert_eq!(
        h.fake.last("session.send").unwrap().params["session_id"],
        "s9"
    );
}

#[test]
fn streamed_run_becomes_assistant_message_and_plays_done() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.event(
        "s1",
        "run.started",
        json!({"run_id": "r1", "prompt": "conte até 2"}),
    );
    h.event("s1", "text.delta", json!({"run_id": "r1", "text": "1, "}));
    h.event("s1", "text.delta", json!({"run_id": "r1", "text": "2"}));
    assert!(chat(&h).get_busy());
    let last = texts(&h).last().cloned().unwrap();
    assert_eq!(last, ("assistant".into(), "1, 2".into()));
    h.event(
        "s1",
        "usage",
        json!({"run_id": "r1", "input": 10, "output": 5}),
    );
    h.event(
        "s1",
        "run.finished",
        json!({"run_id": "r1", "status": "completed", "text": "1, 2."}),
    );
    assert!(!chat(&h).get_busy());
    let all = texts(&h);
    assert_eq!(all[all.len() - 2], ("user".into(), "conte até 2".into()));
    assert_eq!(all[all.len() - 1], ("assistant".into(), "1, 2.".into()));
    assert!(chat(&h).get_usage_label().contains("15"));
    assert!(h.played().contains(&Sfx::Done));
}

#[test]
fn events_of_other_sessions_are_ignored() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    let before = texts(&h).len();
    h.event("outra", "text.delta", json!({"text": "x"}));
    assert_eq!(texts(&h).len(), before);
}

#[test]
fn cancel_button_cancels_the_running_run() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.event("s1", "run.started", json!({"run_id": "r7", "prompt": "x"}));
    press(&h.ui, "Cancelar execução");
    h.settle();
    let call = h.fake.last("session.cancel").expect("session.cancel");
    assert_eq!(call.params["session_id"], "s1");
    assert_eq!(call.params["run_id"], "r7");
}

#[test]
fn run_error_shows_error_and_plays_error_sound() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.event("s1", "run.started", json!({"run_id": "r1", "prompt": "x"}));
    h.event(
        "s1",
        "run.error",
        json!({"run_id": "r1", "error": "sem provedor"}),
    );
    assert!(!chat(&h).get_busy());
    assert!(texts(&h).last().unwrap().1.contains("sem provedor"));
    assert!(h.played().contains(&Sfx::Error));
}

#[test]
fn new_conversation_and_take_control_call_the_daemon() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    press(&h.ui, "Assumir controle");
    h.settle();
    assert_eq!(
        h.fake.last("session.take_control").unwrap().params["session_id"],
        "s1"
    );
    press(&h.ui, "Nova conversa");
    h.settle();
    assert!(h.fake.last("session.create").is_some());
    assert_eq!(chat(&h).get_session_id(), "s2");
    assert_eq!(chat(&h).get_messages().row_count(), 0);
}

#[test]
fn model_widgets_render_and_a_choice_is_sent_once_then_locked() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    let block = "Qual plano?\n```kai-widget\n{\"type\":\"choices\",\"prompt\":\"Escolha\",\"options\":[\"Plano A\",\"Plano B\"]}\n```";
    h.event(
        "s1",
        "run.started",
        json!({"run_id": "r1", "prompt": "planos"}),
    );
    h.event(
        "s1",
        "run.finished",
        json!({"run_id": "r1", "status": "completed", "text": block}),
    );
    let msgs = chat(&h).get_messages();
    let last = msgs.row_data(msgs.row_count() - 1).unwrap();
    let kinds: Vec<String> = last.segs.iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds, vec!["text", "choices"]);
    assert!(!last.locked);
    press(&h.ui, "Plano B");
    h.settle();
    assert_eq!(
        h.fake.last("session.send").unwrap().params["prompt"],
        "escolhi: Plano B"
    );
    let msgs = chat(&h).get_messages();
    let widget_msg = msgs
        .iter()
        .find(|m| m.segs.iter().any(|s| s.kind == "choices"))
        .unwrap();
    assert!(widget_msg.locked, "widget respondido deve travar");
    // Um segundo clique não envia nada.
    h.fake.clear();
    chat(&h).invoke_choose(msgs.row_count() as i32 - 1, 1, 0);
    h.settle();
    assert!(h.fake.last("session.send").is_none());
}

#[test]
fn chart_widget_becomes_an_image_segment() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    let block = "```kai-widget\n{\"type\":\"bar_chart\",\"title\":\"Vendas\",\"labels\":[\"jan\",\"fev\"],\"series\":[{\"name\":\"2026\",\"values\":[3,5]}]}\n```";
    h.event(
        "s1",
        "run.finished",
        json!({"run_id": "r1", "status": "completed", "text": block}),
    );
    let msgs = chat(&h).get_messages();
    let last = msgs.row_data(msgs.row_count() - 1).unwrap();
    let seg = last.segs.row_data(0).unwrap();
    assert_eq!(seg.kind, "chart");
    assert_eq!(seg.title, "Vendas");
    assert!(seg.chart.size().width > 0, "SVG do gráfico não carregou");
}

#[test]
fn invalid_widget_block_stays_plain_text() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    let block = "```kai-widget\n{\"type\":\"approve_button\"}\n```";
    h.event(
        "s1",
        "run.finished",
        json!({"run_id": "r1", "status": "completed", "text": block}),
    );
    let last = texts(&h).last().cloned().unwrap();
    assert_eq!(last.0, "assistant");
    assert!(last.1.contains("approve_button"));
}

#[test]
fn approval_request_updates_badge_and_plays_sound() {
    let h = H::new();
    h.fake.respond_with(|c| {
        Ok(match c.method.as_str() {
            "approval.list" => json!([{"id": "a1", "action_id": "x", "session_id": "s1",
                "tool": "shell.exec", "summary": "rm -rf build", "state": "pending",
                "created_at": "2026-12-09T10:00:00Z"}]),
            _ => daemon_with_session()(c)?,
        })
    });
    h.connect();
    h.event(
        "s1",
        "approval.requested",
        json!({"approval_id": "a1", "tool": "shell.exec", "summary": "rm -rf build"}),
    );
    h.settle();
    assert_eq!(h.ui.global::<AppState>().get_pending_approvals(), 1);
    assert!(h.played().contains(&Sfx::Approval));
    assert_eq!(texts(&h).last().unwrap().0, "approval");
    press(&h.ui, "Revisar no painel de aprovações");
    assert_eq!(h.ui.global::<AppState>().get_screen(), "approvals");
}

#[test]
fn composer_model_options_come_from_configured_providers() {
    let h = H::new();
    h.fake.respond_with(|c| {
        if c.method == "provider.list" {
            Ok(json!([
                {"name": "openai", "kind": "openai", "model": "gpt-x"},
                {"name": "local", "kind": "ollama", "model": null},
                {"name": "or", "kind": "openrouter", "model": "or/free"}
            ]))
        } else {
            daemon_with_session()(c)
        }
    });
    h.connect();
    let opts: Vec<String> = chat(&h)
        .get_model_options()
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        opts,
        vec![
            "Padrão (roteamento)".to_string(),
            "openai · gpt-x".to_string(),
            "or · or/free".to_string()
        ]
    );
    assert!(h.fake.last("provider.list").is_some());
}

#[test]
fn composer_selections_are_sent_when_picked_and_absent_by_default() {
    let h = H::new();
    h.fake.respond_with(|c| {
        if c.method == "provider.list" {
            Ok(json!([{"name": "openai", "kind": "openai", "model": "gpt-x"}]))
        } else {
            daemon_with_session()(c)
        }
    });
    h.connect();
    let st = chat(&h);
    // Padrão: nenhum campo opcional no turno (comportamento de sempre).
    st.set_draft("padrao".into());
    press(&h.ui, "Enviar mensagem");
    h.settle();
    let params = h.fake.last("session.send").unwrap().params;
    assert!(params.get("profile").is_none(), "{params}");
    assert!(params.get("model").is_none(), "{params}");
    assert!(params.get("reasoning_effort").is_none(), "{params}");
    // Busy agora: sai do estado via evento de fim de run para poder reenviar.
    h.event(
        "s1",
        "run.finished",
        json!({"run_id": "r1", "status": "completed", "text": "ok"}),
    );
    // Escolhidos: profile, model "provedor/modelo" e reasoning_effort vão juntos.
    st.invoke_model_picked(1);
    st.invoke_effort_picked(2);
    st.invoke_profile_picked(1);
    st.set_draft("oi".into());
    press(&h.ui, "Enviar mensagem");
    h.settle();
    let params = h.fake.last("session.send").unwrap().params;
    assert_eq!(params["profile"], "job");
    assert_eq!(params["model"], "openai/gpt-x");
    assert_eq!(params["reasoning_effort"], "medium");
    assert!(params.get("effort").is_none(), "{params}");
}

#[test]
fn slash_skills_lists_locally_instead_of_sending_a_turn() {
    let h = H::new();
    h.fake.respond_with(|c| {
        if c.method == "skills.list" {
            Ok(json!({"skills": [
                {"name": "slint", "description": "UI Slint"},
                {"name": "revisao", "task": "revisar PR"}
            ]}))
        } else {
            daemon_with_session()(c)
        }
    });
    h.connect();
    h.fake.clear();
    chat(&h).set_draft("/skills".into());
    press(&h.ui, "Enviar mensagem");
    h.settle();
    assert!(h.fake.last("skills.list").is_some());
    assert!(h.fake.last("session.send").is_none(), "não gastou turno");
    assert_eq!(chat(&h).get_draft(), "");
    let all = texts(&h);
    let notice = all
        .iter()
        .find(|(role, _)| role == "notice")
        .expect("aviso");
    assert!(notice.1.contains("slint"), "{}", notice.1);
    assert!(notice.1.contains("revisao"), "{}", notice.1);
    // O seletor @skill: foi populado a partir da mesma resposta.
    let opts: Vec<String> = chat(&h)
        .get_skill_names()
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        opts,
        vec![
            "(inserir skill…)".to_string(),
            "slint".into(),
            "revisao".into()
        ]
    );
    // Escolher uma insere "@skill:<nome> " no rascunho e volta ao índice 0.
    chat(&h).invoke_skill_picked(2);
    assert_eq!(chat(&h).get_draft(), "@skill:revisao ");
    assert_eq!(chat(&h).get_skill_index(), 0);
}

#[test]
fn slash_skills_without_daemon_support_shows_notice_not_turn() {
    let h = H::new();
    h.fake.respond_with(|c| {
        if c.method == "skills.list" {
            Err("método desconhecido: skills.list".into())
        } else {
            daemon_with_session()(c)
        }
    });
    h.connect();
    // A busca em segundo plano falhou em silêncio: nada na conversa, sem erro.
    assert!(texts(&h).iter().all(|(role, _)| role != "notice"));
    assert_eq!(chat(&h).get_error(), "");
    h.fake.clear();
    chat(&h).set_draft("/skills".into());
    press(&h.ui, "Enviar mensagem");
    h.settle();
    assert!(h.fake.last("session.send").is_none());
    let all = texts(&h);
    assert!(
        all.iter()
            .any(|(role, t)| role == "notice" && t.contains("skills.list")),
        "{all:?}"
    );
}

#[test]
fn sounds_respect_the_preference() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.ctx.prefs.borrow_mut().sounds = false;
    h.event("s1", "run.started", json!({"run_id": "r1", "prompt": "x"}));
    h.event(
        "s1",
        "run.error",
        json!({"run_id": "r1", "error": "falhou"}),
    );
    assert!(h.played().is_empty(), "som tocou com sons desligados");
}

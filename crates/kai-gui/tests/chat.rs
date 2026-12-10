//! Conversa: cada controle → chamada ao daemon → estado na tela.

mod common;
use common::{daemon_with_session, press, H};
use kai_gui::sound::Sfx;
use kai_gui::ui::{AppState, ChatState};
use serde_json::{json, Value};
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

// ------------------------------------------------ UX03/M7/UX04/IM02/IM04 --

fn snapshot(id: &str, title: &str, turns: Value) -> Value {
    json!({
        "session": {"id": id, "title": title, "cwd": "/w", "profile": "interactive",
                    "created_at": "", "updated_at": ""},
        "turns": turns,
        "pending_approvals": [],
        "recent_actions": []
    })
}

/// Sessões s1 e s2, cada qual com seu próprio histórico.
fn two_sessions(c: &kai_gui::backend::Call) -> Result<serde_json::Value, String> {
    let id = c.params["session_id"].as_str().unwrap_or("s1");
    Ok(match c.method.as_str() {
        "session.list" => json!([
            {"id": "s1", "title": "Planejamento", "cwd": "/w", "profile": "interactive",
             "created_at": "", "updated_at": ""},
            {"id": "s2", "title": "Relatório", "cwd": "/w", "profile": "interactive",
             "created_at": "", "updated_at": ""}
        ]),
        "session.get" => {
            let title = if id == "s2" {
                "Relatório"
            } else {
                "Planejamento"
            };
            snapshot(
                id,
                title,
                json!([{"role": "user", "content": format!("oi {id}"), "created_at": ""}]),
            )
        }
        "session.send" => json!({"run_id": "r1"}),
        "approval.list" => json!([]),
        _ => json!({}),
    })
}

#[test]
fn pending_send_is_announced_and_a_second_send_is_refused() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.fake.clear();
    chat(&h).set_draft("primeira".into());
    press(&h.ui, "Enviar mensagem");
    // Antes de qualquer resposta: fase pendente, sem duplicar o envio.
    assert_eq!(chat(&h).get_pending_note(), "Enviando…");
    assert!(chat(&h).get_blocked(), "envio pendente deve bloquear outro");
    chat(&h).invoke_send("segunda".into());
    assert_eq!(
        h.fake
            .methods()
            .iter()
            .filter(|m| *m == "session.send")
            .count(),
        1,
        "um envio pendente não pode virar duas requisições"
    );
    h.settle();
    let call = h.fake.last("session.send").unwrap();
    assert_eq!(call.params["prompt"], "primeira");
    let request = call.params["request_id"].as_str().unwrap_or_default();
    assert!(!request.is_empty() && request.len() <= 128);
    assert!(chat(&h).get_busy());
    assert_eq!(chat(&h).get_pending_note(), "");
}

#[test]
fn rejected_send_keeps_draft_and_attachments_for_retry() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "local.pick_file" => Ok(json!({"path": "/tmp/foto.png"})),
        "session.send" => Err("política recusou o envio".into()),
        _ => daemon_with_session()(c),
    });
    h.connect();
    chat(&h).set_draft("rascunho importante".into());
    press(&h.ui, "Anexar imagem ou áudio");
    h.settle();
    assert_eq!(chat(&h).get_attachments().row_count(), 1);
    press(&h.ui, "Enviar mensagem");
    h.settle();
    assert_eq!(
        chat(&h).get_draft(),
        "rascunho importante",
        "recusa não pode apagar o texto"
    );
    assert_eq!(
        chat(&h).get_attachments().row_count(),
        1,
        "recusa não pode apagar os anexos"
    );
    assert!(chat(&h).get_error().contains("política"));
    assert!(!chat(&h).get_busy());
    assert_eq!(chat(&h).get_pending_note(), "");
    assert!(h.played().contains(&Sfx::Error));
}

#[test]
fn immediate_a_to_b_only_b_applies_the_snapshot() {
    let h = H::new();
    h.fake.respond_with(two_sessions);
    h.connect();
    assert_eq!(chat(&h).get_session_id(), "s1");
    kai_gui::screens::chat::open_session(&h.ctx, "s1");
    kai_gui::screens::chat::open_session(&h.ctx, "s2");
    h.settle();
    assert_eq!(
        chat(&h).get_session_id(),
        "s2",
        "a resposta antiga de s1 não pode sobrescrever a escolha por s2"
    );
    assert_eq!(chat(&h).get_session_title(), "Relatório");
    assert_eq!(texts(&h), vec![("user".into(), "oi s2".into())]);
}

#[test]
fn reconnect_replays_the_active_run_without_duplicates() {
    let h = H::new();
    h.fake.respond_with(|c| {
        Ok(match c.method.as_str() {
            "session.list" => json!([]),
            "session.get" => json!({
                "session": {"id": "s5", "title": "Ao vivo", "cwd": "/w", "profile": "interactive",
                            "created_at": "", "updated_at": ""},
                "turns": [
                    {"role": "user", "content": "conte", "created_at": ""},
                    {"role": "assistant", "content": "pronto", "created_at": ""}
                ],
                "pending_approvals": [], "recent_actions": [],
                "run": null,
                "event_cursor": 3,
                "events": [
                    {"seq": 3, "session_id": "s5", "kind": "run.finished",
                     "payload": {"run_id": "r1", "status": "completed", "text": "pronto"}, "ts": ""}
                ]
            }),
            _ => json!({}),
        })
    });
    h.connect();
    // Primeiro, o histórico tem que ser carregado para haver contexto.
    kai_gui::screens::chat::open_session(&h.ctx, "s5");
    h.settle();
    assert_eq!(chat(&h).get_session_title(), "Ao vivo");
    let before = texts(&h);
    assert_eq!(
        before.last().cloned(),
        Some(("assistant".into(), "pronto".into()))
    );
    // Uma notificação repetida do mesmo backlog não duplica a mensagem.
    for ev in [
        ("text.delta", json!({"run_id": "r1", "text": "parcial"})),
        (
            "run.finished",
            json!({"run_id": "r1", "status": "completed", "text": "pronto"}),
        ),
    ] {
        h.ctx.handle(kai_gui::backend::Inbound::Event(
            kai_protocol::EventEnvelope::new(1, "s5", ev.0, ev.1, ""),
        ));
    }
    assert_eq!(texts(&h), before, "replay antigo não pode duplicar");
    assert!(!chat(&h).get_busy());
}

#[test]
fn cancelled_run_is_terminal_and_does_not_echo_a_late_finish() {
    let h = H::new();
    h.fake.respond_with(daemon_with_session());
    h.connect();
    h.event(
        "s1",
        "run.started",
        json!({"run_id": "r7", "prompt": "tarefa"}),
    );
    press(&h.ui, "Cancelar execução");
    h.settle();
    assert!(!chat(&h).get_can_cancel(), "cancelamento já solicitado");
    h.event(
        "s1",
        "run.cancelled",
        json!({"run_id": "r7", "status": "cancelled"}),
    );
    assert!(!chat(&h).get_busy());
    assert_eq!(chat(&h).get_run_status(), "Cancelado");
    assert_eq!(chat(&h).get_error(), "");
    assert!(
        !h.played().contains(&Sfx::Error),
        "cancelamento não é erro do provedor"
    );
    let after = texts(&h);
    h.event(
        "s1",
        "run.finished",
        json!({"run_id": "r7", "status": "completed", "text": "tarde demais"}),
    );
    assert_eq!(texts(&h), after, "fim tardio da mesma run não reabre");
}

#[test]
fn rejected_choice_is_offered_again_with_focus() {
    let h = H::new();
    h.fake.respond_with(|c| match c.method.as_str() {
        "session.send" => Err("recusado pela política".into()),
        _ => daemon_with_session()(c),
    });
    h.connect();
    let block = "```kai-widget\n{\"type\":\"choices\",\"prompt\":\"Qual plano?\",\"options\":[\"Plano A\",\"Plano B\"]}\n```";
    h.event(
        "s1",
        "run.finished",
        json!({"run_id": "r1", "status": "completed", "text": block}),
    );
    press(&h.ui, "Plano B");
    h.settle();
    let msgs = chat(&h).get_messages();
    let last = msgs.row_data(msgs.row_count() - 1).unwrap();
    assert!(!last.locked, "opção rejeitada volta a aceitar escolha");
    assert_eq!(last.lock_note, "");
    assert!(chat(&h).get_error().contains("recusado"));
    assert!(
        chat(&h).get_focus_token() > 0,
        "foco deve voltar ao widget de escolha"
    );
}

#[test]
fn session_switch_keeps_each_draft_and_restores_it() {
    let h = H::new();
    h.fake.respond_with(two_sessions);
    h.connect();
    chat(&h).set_draft("rascunho da s1".into());
    kai_gui::screens::chat::open_session(&h.ctx, "s2");
    h.settle();
    assert_eq!(chat(&h).get_session_id(), "s2");
    assert_eq!(chat(&h).get_draft(), "", "B não herda a composição de A");
    kai_gui::screens::chat::open_session(&h.ctx, "s1");
    h.settle();
    assert_eq!(chat(&h).get_session_id(), "s1");
    assert_eq!(chat(&h).get_draft(), "rascunho da s1");
}

#[test]
fn narrow_window_keeps_every_long_choice_reachable() {
    let h = H::new();
    common::sized(&h.ui, 380.0);
    // 380 px de largura; altura maior só para a árvore acessível do teste alcançar
    // todas as linhas sem rolagem (o recorte visual não é o alvo aqui).
    h.ui.window()
        .set_size(slint::LogicalSize::new(380.0, 900.0));
    h.fake.respond_with(daemon_with_session());
    h.connect();
    // Rótulos longos o bastante para não caberem lado a lado em 380 px.
    let labels: Vec<String> = (1..=4)
        .map(|i| format!("Plano {i} com um rótulo longo o suficiente para quebrar linha no botão"))
        .collect();
    let block = format!(
        "```kai-widget\n{}\n```",
        json!({"type": "choices", "prompt": "Escolha", "options": labels})
    );
    h.event(
        "s1",
        "run.finished",
        json!({"run_id": "r1", "status": "completed", "text": block}),
    );
    for label in &labels {
        assert!(
            common::exists(&h.ui, label),
            "opção inalcançável na janela estreita: {label}"
        );
    }
    press(&h.ui, &labels[3]);
    h.settle();
    assert_eq!(
        h.fake.last("session.send").unwrap().params["prompt"],
        format!("escolhi: {}", labels[3])
    );
}

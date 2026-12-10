use super::*;
use std::io::BufReader;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[test]
fn layout_breakpoints_by_width() {
    assert_eq!(layout_for(40, 24), LayoutMode::Compact);
    assert_eq!(layout_for(63, 24), LayoutMode::Compact);
    assert_eq!(layout_for(64, 24), LayoutMode::Standard);
    assert_eq!(layout_for(120, 40), LayoutMode::Standard);
    assert_eq!(layout_for(148, 40), LayoutMode::Wide);
    assert_eq!(layout_for(220, 50), LayoutMode::Wide);
}

#[test]
fn spinner_and_shimmer_respect_reduced_motion() {
    let t = Duration::from_millis(320);
    assert_eq!(spinner_frame(t, MotionPrefs::reduced()), "●");
    assert_ne!(spinner_frame(t, MotionPrefs::full()), "●");
    let bar = shimmer_bar(20, t, MotionPrefs::full());
    assert_eq!(bar.chars().count(), 20);
    assert!(bar.contains('█'));
    assert_eq!(shimmer_bar(20, t, MotionPrefs::reduced()), "─".repeat(20));
    assert_eq!(shimmer_bar(0, t, MotionPrefs::full()), "");
}

#[test]
fn burst_decays_and_respects_reduced_motion() {
    let full = MotionPrefs::full();
    assert!(!burst_sparkles(Duration::ZERO, full).is_empty());
    assert_eq!(burst_sparkles(Motion::Success.duration(), full), "");
    assert_eq!(burst_sparkles(Duration::ZERO, MotionPrefs::reduced()), "");
}

#[test]
fn markdown_lite_parsing() {
    let spans = parse_inline("rode **cargo test** e `kai run` *agora*");
    let joined: String = spans.iter().map(|(t, _, _, _)| t.as_str()).collect();
    assert_eq!(joined, "rode cargo test e kai run agora");
    assert!(spans.iter().any(|(_, b, _, _)| *b));
    assert!(spans.iter().any(|(_, _, _, c)| *c));
    assert!(spans.iter().any(|(_, _, i, _)| *i));
    let plain = parse_inline("texto puro");
    assert_eq!(plain, vec![("texto puro".to_string(), false, false, false)]);
}

#[test]
fn role_icons_and_colors_cover_the_vocabulary() {
    for role in [
        "user",
        "assistant",
        "ação",
        "resultado",
        "erro",
        "aprovação",
        "aviso",
    ] {
        assert!(!role_icon(role).is_empty(), "{role}");
        let _ = role_color(role);
        let _ = role_style(role);
    }
    assert_eq!(display_role("user"), "você");
    assert_eq!(display_role("assistant"), "assistant");
}

#[test]
fn color_lerp_endpoints() {
    assert_eq!(
        lerp_color((0, 0, 0), (255, 255, 255), 0.0),
        Color::Rgb(0, 0, 0)
    );
    assert_eq!(
        lerp_color((0, 0, 0), (255, 255, 255), 1.0),
        Color::Rgb(255, 255, 255)
    );
    assert_eq!(
        lerp_color((0, 0, 0), (100, 50, 0), 0.5),
        Color::Rgb(50, 25, 0)
    );
}

#[test]
fn short_respects_display_width_and_zero() {
    assert_eq!(short("olá mundo", 0), "");
    assert_eq!(short("olá", 3), "olá");
    assert_eq!(short("ação longa", 4), "açã…");
    assert_eq!(short("漢字漢字", 5), "漢字…");
}

#[test]
fn wrapping_keeps_graphemes_and_counts_cells() {
    let lines = wrap_text_line("e\u{301}漢字", 3, Color::Reset);
    assert_eq!(
        lines[0]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>(),
        "e\u{301}漢"
    );
    assert_eq!(
        lines[1]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>(),
        "字"
    );
    // Never splits a combining sequence across lines.
    for line in &lines {
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(!text.starts_with('\u{301}'));
    }
}

struct MockDaemon {
    dir: std::path::PathBuf,
    sock: std::path::PathBuf,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    event_tx: mpsc::Sender<EventEnvelope>,
    run: Arc<Mutex<Value>>,
    replay: Arc<Mutex<Vec<EventEnvelope>>>,
    delay: Arc<Mutex<Duration>>,
}

impl MockDaemon {
    fn start(turns: Vec<TurnInfo>, approvals: Vec<ApprovalInfo>) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kai-tui-test-{}-{id}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("daemon.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let calls = Arc::new(Mutex::new(Vec::new()));
        let (event_tx, event_rx) = mpsc::channel::<EventEnvelope>();
        let event_rx = Arc::new(Mutex::new(Some(event_rx)));
        let run = Arc::new(Mutex::new(Value::Null));
        let replay = Arc::new(Mutex::new(Vec::<EventEnvelope>::new()));
        let delay = Arc::new(Mutex::new(Duration::ZERO));

        let sessions = vec![
            SessionInfo {
                id: "s1".into(),
                title: "sessão alpha com título bem longo".into(),
                cwd: "/tmp/workspace/projeto".into(),
                profile: "interactive".into(),
                turn_count: turns.len() as i64,
                ..Default::default()
            },
            SessionInfo {
                id: "s2".into(),
                title: "sessão beta".into(),
                cwd: "/tmp".into(),
                profile: "interactive".into(),
                turn_count: 0,
                ..Default::default()
            },
        ];

        let calls_for_server = calls.clone();
        let run_for_server = run.clone();
        let replay_for_server = replay.clone();
        let delay_for_server = delay.clone();
        std::thread::spawn(move || {
            for (index, stream) in listener.incoming().enumerate() {
                let Ok(stream) = stream else { break };
                let calls = calls_for_server.clone();
                let sessions = sessions.clone();
                let turns = turns.clone();
                let approvals = approvals.clone();
                let run = run_for_server.clone();
                let replay = replay_for_server.clone();
                let delay = delay_for_server.clone();
                let event_rx = if index == 0 {
                    event_rx.lock().unwrap().take()
                } else {
                    None
                };
                // One writer thread per connection; events only go to the first client.
                let writer = Arc::new(Mutex::new(stream.try_clone().unwrap()));
                if let Some(event_rx) = event_rx {
                    let writer = writer.clone();
                    std::thread::spawn(move || {
                        while let Ok(ev) = event_rx.recv() {
                            let frame = kai_protocol::Frame::notification(
                                "event",
                                serde_json::to_value(ev).unwrap(),
                            );
                            let mut w = writer.lock().unwrap();
                            if kai_protocol::write_frame(&mut *w, &frame).is_err() {
                                break;
                            }
                        }
                    });
                }
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream);
                    while let Ok(Some(kai_protocol::Frame::Request(req))) =
                        kai_protocol::read_frame(&mut reader)
                    {
                        calls
                            .lock()
                            .unwrap()
                            .push((req.method.clone(), req.params.clone()));
                        let res = match req.method.as_str() {
                            methods::SESSION_LIST => serde_json::to_value(&sessions).unwrap(),
                            methods::SESSION_CREATE => json!({
                                "id": "s3",
                                "title": "tui",
                                "cwd": "/tmp",
                                "profile": "interactive",
                                "turn_count": 0
                            }),
                            methods::EVENTS_SUBSCRIBE => json!({"backlog": [], "last_seq": 0}),
                            methods::SESSION_GET => {
                                let pause = *delay.lock().unwrap();
                                if !pause.is_zero() {
                                    std::thread::sleep(pause);
                                }
                                let sid = req.params["session_id"].as_str().unwrap_or("s1");
                                let session = sessions
                                    .iter()
                                    .find(|s| s.id == sid)
                                    .cloned()
                                    .unwrap_or_else(|| sessions[0].clone());
                                let history = if sid == "s1" {
                                    turns.clone()
                                } else {
                                    Vec::new()
                                };
                                let after = req.params["after_event"].as_i64().unwrap_or(0);
                                let events: Vec<EventEnvelope> = replay
                                    .lock()
                                    .unwrap()
                                    .iter()
                                    .filter(|e| e.seq > after)
                                    .cloned()
                                    .collect();
                                let cursor = replay
                                    .lock()
                                    .unwrap()
                                    .last()
                                    .map(|e| e.seq)
                                    .unwrap_or(after);
                                json!({
                                    "session": session,
                                    "turns": history,
                                    "pending_approvals": approvals,
                                    "recent_actions": [],
                                    "run": run.lock().unwrap().clone(),
                                    "event_cursor": cursor,
                                    "events": events,
                                })
                            }
                            methods::STATUS => json!({
                                "counts": {"sessions": 2, "actions": 5, "jobs": 1},
                                "providers": [{"name": "mock"}],
                                "capabilities": {"local_only": true}
                            }),
                            methods::APPROVAL_LIST => serde_json::to_value(&approvals).unwrap(),
                            methods::APPROVAL_DECIDE => json!({"ok": true}),
                            methods::SESSION_SEND => json!({
                                "run_id": "r1",
                                "request_id": req.params["request_id"].clone()
                            }),
                            methods::SESSION_CANCEL => json!({
                                "cancelled": req.params["run_id"].clone(),
                                "status": "cancelling"
                            }),
                            _ => json!({"ok": true}),
                        };
                        let resp =
                            kai_protocol::Frame::Response(kai_protocol::Response::ok(req.id, res));
                        let mut w = writer.lock().unwrap();
                        if kai_protocol::write_frame(&mut *w, &resp).is_err() {
                            break;
                        }
                    }
                });
            }
        });

        Self {
            dir,
            sock,
            calls,
            event_tx,
            run,
            replay,
            delay,
        }
    }

    fn set_run(&self, run: Value) {
        *self.run.lock().unwrap() = run;
    }

    fn set_delay(&self, delay: Duration) {
        *self.delay.lock().unwrap() = delay;
    }

    fn replay(&self, event: EventEnvelope) {
        self.replay.lock().unwrap().push(event);
    }

    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
}

impl Drop for MockDaemon {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn pump(app: &mut App, rounds: usize) {
    for _ in 0..rounds {
        app.drain_events();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ready(turns: Vec<TurnInfo>, approvals: Vec<ApprovalInfo>) -> (MockDaemon, App) {
    let daemon = MockDaemon::start(turns, approvals);
    let client = Client::connect(&daemon.sock).unwrap();
    let mut app = App::start(client, None);
    for _ in 0..400 {
        pump(&mut app, 1);
        if app.loaded && !app.sessions.is_empty() {
            break;
        }
    }
    assert!(app.loaded, "sessão não carregou: {}", app.status);
    app.prefs = MotionPrefs::reduced();
    (daemon, app)
}

fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn render(app: &mut App, width: u16, height: u16) -> String {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, app)).unwrap();
    buffer_text(terminal.backend().buffer())
}

fn turn(role: &str, content: &str) -> TurnInfo {
    TurnInfo {
        role: role.into(),
        content: content.into(),
        created_at: "2026-01-01".into(),
    }
}

#[test]
fn reload_converts_assistant_widgets_to_plain_text() {
    let turns = vec![
        turn("user", "mostre métricas"),
        turn(
            "assistant",
            "Veja:\n```kai-widget\n{\"type\":\"metric\",\"label\":\"CPU\",\"value\":42}\n```\nPronto.",
        ),
    ];
    let (_daemon, app) = ready(turns, vec![]);
    assert_eq!(app.messages.len(), 2);
    assert!(!app.messages[1].text.contains("```kai-widget"));
    assert!(app.messages[1].text.contains("CPU"));
    assert!(app.messages[1].text.contains("42"));
}

#[test]
fn draw_status_shows_burst_sparkles_right_after_run_finished() {
    let (_daemon, mut app) = ready(vec![], vec![]);
    app.prefs = MotionPrefs::full();
    app.started = Instant::now() - Duration::from_secs(5);
    app.burst_at = Some(Instant::now());
    let text = render(&mut app, 100, 30);
    let first_line = text.lines().next().unwrap_or("");
    assert!(
        first_line.contains('✦'),
        "esperava brilho de conclusão na barra de status, obteve: {first_line}"
    );
}

#[test]
fn session_get_replay_resumes_an_active_run_without_losing_events() {
    let daemon = MockDaemon::start(vec![], vec![]);
    daemon.set_run(json!({
        "run_id": "r9",
        "status": "cancelling",
        "request_id": "client:req-9"
    }));
    daemon.replay(EventEnvelope::new(
        1,
        "s1",
        "text.delta",
        json!({"run_id": "r9", "text": "retomado"}),
        "2026-01-01",
    ));
    let client = Client::connect(&daemon.sock).unwrap();
    let mut app = App::start(client, None);
    for _ in 0..400 {
        pump(&mut app, 1);
        if app.loaded && !app.sessions.is_empty() {
            break;
        }
    }
    assert!(app.loaded);
    assert!(app.busy, "run ativa retomada do daemon");
    assert!(app.cancelling, "estado cancelling preservado");
    assert_eq!(app.run_id.as_deref(), Some("r9"));
    assert_eq!(app.stream, "retomado");
    assert_eq!(app.event_cursor, 1);
    app.uncertain_send = Some("client:req-9".into());
    // A reload confirms delivery through the run's request_id and never resends.
    app.load_session();
    pump(&mut app, 20);
    assert!(app.uncertain_send.is_none());
    assert!(
        app.status.starts_with("envio confirmado"),
        "status: {}",
        app.status
    );
}

#[test]
fn test_backend_renders_compact_standard_and_wide_layouts() {
    let turns = vec![
        turn("user", "olá **kAI**"),
        turn("assistant", "Tudo pronto com `cargo test`."),
    ];
    let (_daemon, mut app) = ready(turns, vec![]);
    app.model_label = "mock:test".into();
    app.route_label = "rota default (regra 100%)".into();
    app.tokens_in = 12;
    app.tokens_out = 34;

    let compact = render(&mut app, 50, 20);
    assert!(compact.contains("kAI"));
    assert!(compact.contains("conversa"));
    assert!(!compact.contains("detalhes"));

    let standard = render(&mut app, 100, 30);
    assert!(standard.contains("sessões (↑↓/Tab)"));
    assert!(standard.contains("conversa"));
    assert!(!standard.contains("detalhes"));

    let wide = render(&mut app, 160, 40);
    assert!(wide.contains("sessões (↑↓/Tab)"));
    assert!(wide.contains("conversa"));
    assert!(wide.contains("detalhes"));
    assert!(wide.contains("mock:test"));
    assert!(wide.contains("12 in / 34 out"));
}

#[test]
fn test_backend_streaming_caret_and_input_cursor() {
    let (_daemon, mut app) = ready(vec![], vec![]);
    app.prefs = MotionPrefs::reduced();
    app.busy = true;
    app.stream = "resposta em curso".into();
    app.input = "próxima".into();
    app.cursor = app.input.len();

    let backend = ratatui::backend::TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &mut app)).unwrap();
    let text = buffer_text(terminal.backend().buffer());
    assert!(text.contains("conversa — executando"));
    assert!(text.contains("resposta em curso▌"));
    let cursor = terminal.get_cursor_position().unwrap();
    assert_eq!(cursor.y, 28);
    assert_eq!(cursor.x, 8); // border (1) + display width of "próxima" (7)
}

#[test]
fn approval_requires_explicit_second_enter_and_keeps_scope_once() {
    let approvals = vec![ApprovalInfo {
        id: "ap1".into(),
        action_id: "ac1".into(),
        session_id: "s1".into(),
        tool: "shell.exec".into(),
        summary: "rodar ls -la".into(),
        state: "pending".into(),
        created_at: "2026-01-01".into(),
        decided_by: String::new(),
    }];
    let (daemon, mut app) = ready(vec![], approvals);
    app.handle_key(KeyCode::Char('a'), KeyModifiers::CONTROL);
    pump(&mut app, 20);
    assert!(app.show_approvals);
    assert_eq!(app.approvals.len(), 1);
    let out = render(&mut app, 100, 30);
    assert!(out.contains("Enter seleciona (não aprova)"));

    // First Enter only selects; nothing is sent.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, 5);
    assert!(app.approval_confirm.is_some());
    assert!(!daemon
        .calls()
        .iter()
        .any(|(m, _)| m == methods::APPROVAL_DECIDE));

    // Second Enter on the same action approves exactly once.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, 20);
    let calls = daemon.calls();
    let decided: Vec<_> = calls
        .iter()
        .filter(|(m, _)| m == methods::APPROVAL_DECIDE)
        .collect();
    assert_eq!(decided.len(), 1);
    assert_eq!(decided[0].1["decision"], "approve");
    assert_eq!(decided[0].1["scope"], "once");
    assert_eq!(decided[0].1["approval_id"], "ap1");
}

#[test]
fn help_opens_with_draft_without_editing_it_and_pages_on_small_screens() {
    let (_daemon, mut app) = ready(vec![], vec![]);
    app.input = "rascunho intacto".into();
    app.cursor = app.input.len();
    app.handle_key(KeyCode::F(1), KeyModifiers::NONE);
    assert!(app.show_help);
    assert_eq!(app.input, "rascunho intacto");
    let small = render(&mut app, 50, 12);
    assert!(small.contains("ajuda"));
    assert!(app.help_limit > 0, "ajuda estreita precisa rolar");
    app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
    assert!(app.help_scroll > 0);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.show_help);
    assert_eq!(app.input, "rascunho intacto");

    // Long help is reachable and closing restores the composer cursor.
    app.cursor = 4;
    app.handle_key(KeyCode::Char('/'), KeyModifiers::CONTROL);
    assert!(app.show_help);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(app.cursor, 4);

    // `?` still types when there is text, and opens help when empty.
    app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
    assert!(app.input.contains('?'));
    assert!(!app.show_help);
    app.input.clear();
    app.cursor = 0;
    app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
    assert!(app.show_help);
}

#[test]
fn visual_scroll_reaches_every_line_of_long_and_cjk_transcripts() {
    let long = "A".repeat(400);
    let turns = vec![
        turn("user", &long),
        turn(
            "assistant",
            &format!("漢字かなカナ emoji 🙂\n{}", "fim da conversa"),
        ),
    ];
    let (_daemon, mut app) = ready(turns, vec![]);
    let compact = render(&mut app, 50, 12);
    assert!(app.scroll_limit > 0);
    assert!(compact.contains("conversa"));
    assert!(compact.contains("fim da conversa"));

    app.handle_key(KeyCode::PageUp, KeyModifiers::NONE);
    app.handle_key(KeyCode::PageUp, KeyModifiers::NONE);
    assert!(app.scroll.is_some());
    let top = render(&mut app, 50, 12);
    assert!(top.contains("AAAA"), "topo navegável: {top}");

    // Returning to the bottom follows new output again.
    for _ in 0..40 {
        app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
    }
    assert!(app.scroll.is_none(), "PgDn no fim volta a seguir");
    let bottom = render(&mut app, 50, 12);
    assert!(bottom.contains("fim da conversa"));

    // Shrinking keeps the counter inside the real content.
    let medium = render(&mut app, 100, 24);
    assert!(medium.contains("fim da conversa"));
    assert!(app.scroll_limit < 400 + 20);
    app.handle_key(KeyCode::PageUp, KeyModifiers::NONE);
    let before = app.scroll;
    let _ = render(&mut app, 30, 8);
    assert!(app.scroll.unwrap_or(0) <= app.scroll_limit);
    assert!(before.is_none() || app.scroll.unwrap_or(0) <= before.unwrap_or(0));
}

#[test]
fn switching_sessions_restores_draft_and_cursor_per_id() {
    let (_daemon, mut app) = ready(vec![], vec![]);
    app.input = "rascunho de alpha".into();
    app.cursor = app.input.len();
    app.model_label = "alpha:modelo".into();
    app.route_label = "rota alpha".into();
    app.tokens_in = 7;
    app.handle_key(KeyCode::PageUp, KeyModifiers::NONE);
    let alpha_scroll = app.scroll;
    app.select_session(1);
    pump(&mut app, 30);
    assert_eq!(app.session.id, "s2");
    assert!(app.input.is_empty(), "B não herda o rascunho de A");
    app.input = "rascunho de beta".into();
    app.cursor = app.input.len();
    app.model_label = "beta:modelo".into();
    app.route_label = "rota beta".into();
    app.tokens_in = 3;
    app.select_session(-1);
    pump(&mut app, 30);
    assert_eq!(app.session.id, "s1");
    assert_eq!(app.input, "rascunho de alpha");
    assert_eq!(app.cursor, "rascunho de alpha".len());
    assert_eq!(app.model_label, "alpha:modelo");
    assert_eq!(app.route_label, "rota alpha");
    assert_eq!(app.tokens_in, 7);
    assert_eq!(app.scroll, alpha_scroll);
    app.select_session(1);
    pump(&mut app, 30);
    assert_eq!(app.input, "rascunho de beta");
}

#[test]
fn cancel_is_operable_during_run_and_cancelled_is_terminal() {
    let (daemon, mut app) = ready(vec![], vec![]);
    app.busy = true;
    app.run_id = Some("r1".into());
    app.status = "executando".into();
    app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
    pump(&mut app, 20);
    let cancels: Vec<_> = daemon
        .calls()
        .iter()
        .filter(|(m, _)| m == methods::SESSION_CANCEL)
        .cloned()
        .collect();
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].1["run_id"], "r1");
    assert!(app.cancelling);
    assert!(app.busy);
    let rendered = render(&mut app, 100, 30);
    assert!(rendered.contains("cancelando"));

    daemon
        .event_tx
        .send(EventEnvelope::new(
            1,
            "s1",
            "run.cancelled",
            json!({"run_id": "r1", "status": "cancelled"}),
            "2026-01-01",
        ))
        .unwrap();
    pump(&mut app, 20);
    assert!(!app.busy);
    assert!(!app.cancelling);
    assert_eq!(app.status, "cancelado");
    let after = render(&mut app, 100, 30);
    assert!(after.contains("cancelado"));
    assert!(!after.contains("conversa — executando"));
}

#[test]
fn revised_final_text_replaces_preview_and_replayed_events_are_deduplicated() {
    let (daemon, mut app) = ready(vec![], vec![]);
    app.busy = true;
    app.run_id = Some("r1".into());
    app.stream = "prévia A".into();
    let event = EventEnvelope::new(
        1,
        "s1",
        "run.finished",
        json!({"run_id": "r1", "status": "completed", "text": "final B"}),
        "2026-01-01",
    );
    daemon.event_tx.send(event.clone()).unwrap();
    pump(&mut app, 20);
    assert!(!app.busy);
    assert!(app.messages.iter().any(|m| m.text == "final B"));
    assert!(app
        .messages
        .iter()
        .any(|m| m.text.contains("resposta final")));
    assert!(!app.messages.iter().any(|m| m.text.contains("prévia A")));

    daemon.event_tx.send(event).unwrap();
    pump(&mut app, 20);
    assert_eq!(
        app.messages.iter().filter(|m| m.text == "final B").count(),
        1,
        "mesmo seq não duplica"
    );
}

#[test]
fn slow_rpc_does_not_freeze_keys_or_drawing() {
    let (daemon, mut app) = ready(vec![], vec![]);
    daemon.set_delay(Duration::from_millis(500));
    app.reload();
    let started = Instant::now();
    app.handle_key(KeyCode::F(1), KeyModifiers::NONE);
    let rendered = render(&mut app, 100, 30);
    assert!(app.show_help);
    assert!(rendered.contains("ajuda"));
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "RPC lenta não pode bloquear tecla/desenho: {:?}",
        started.elapsed()
    );
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    daemon.set_delay(Duration::ZERO);
    pump(&mut app, 80);
    assert!(!app.loading);
}

#[test]
fn send_carries_local_only_and_request_id_then_prunes_attachments() {
    let (daemon, mut app) = ready(vec![], vec![]);
    app.input = "olá daemon".into();
    app.cursor = app.input.len();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, 30);
    let sends: Vec<_> = daemon
        .calls()
        .iter()
        .filter(|(m, _)| m == methods::SESSION_SEND)
        .cloned()
        .collect();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].1["local_only"], false);
    let request_id = sends[0].1["request_id"].as_str().unwrap_or("");
    assert!(!request_id.is_empty());
    assert!(app.busy);
    assert_eq!(app.run_id.as_deref(), Some("r1"));
    assert!(app.input.is_empty());
    assert!(app.messages.iter().any(|m| m.text == "olá daemon"));

    // A second Enter while busy must not create another run or throw text away.
    app.input = "próxima".into();
    app.cursor = app.input.len();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, 10);
    assert_eq!(
        daemon
            .calls()
            .iter()
            .filter(|(m, _)| m == methods::SESSION_SEND)
            .count(),
        1
    );
    assert_eq!(app.input, "próxima");
}

#[test]
fn unicode_editing_moves_and_deletes_by_grapheme() {
    let (_daemon, mut app) = ready(vec![], vec![]);
    app.input = "a漢".into();
    app.cursor = app.input.len();
    app.handle_key(KeyCode::Backspace, KeyModifiers::NONE);
    assert_eq!(app.input, "a");
    app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE);
    app.handle_key(KeyCode::Char('\u{301}'), KeyModifiers::NONE);
    assert_eq!(app.input, "ae\u{301}");
    app.handle_key(KeyCode::Backspace, KeyModifiers::NONE);
    assert_eq!(app.input, "a", "acento combinante sai junto");

    app.input = "漢字".into();
    app.cursor = app.input.len();
    app.handle_key(KeyCode::Left, KeyModifiers::NONE);
    assert_eq!(app.cursor, 3);
    app.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
    assert_eq!(app.input, "漢x字");
}

#[test]
fn idle_tui_does_not_animate_and_keeps_static_text_legible() {
    let (_daemon, mut app) = ready(vec![], vec![]);
    app.busy = false;
    app.burst_at = None;
    app.last_change = Instant::now() - Duration::from_secs(10);
    assert!(!app.animating(), "em repouso não há quadro periódico");
    app.show_help = true;
    assert!(!app.animating(), "ajuda estática não anima");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    let rendered = render(&mut app, 100, 30);
    assert!(rendered.contains("pronto"));
    assert!(rendered.contains("conversa"));
}

#[test]
fn help_and_error_states_keep_essential_text_on_any_palette() {
    let (_daemon, mut app) = ready(vec![], vec![]);
    app.push("erro", "falha simulada");
    let error = render(&mut app, 100, 30);
    assert!(error.contains("✕ erro"));
    assert!(error.contains("falha simulada"));
    // Error feedback does not shift the transcript sideways.
    let error_line = error
        .lines()
        .find(|line| line.contains("falha simulada"))
        .expect("linha do erro visível");
    let first = error_line.chars().next().unwrap_or(' ');
    assert!(
        matches!(first, '│' | ' '),
        "a leitura não desloca: {error_line:?}"
    );
}

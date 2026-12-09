//! Geometria: controles visíveis dentro da janela e compositor com largura útil,
//! em várias larguras (pega escala zero, laços de layout e transbordo).

mod common;
use common::{daemon_with_session, populated_daemon, sized, H};
use i_slint_backend_testing::ElementHandle;
use kai_gui::ui::{AppState, OnboardingState};
use slint::ComponentHandle;

fn collect_outside(h: &H, screen: &str, width: f32, errs: &mut Vec<String>) {
    for t in ["Btn", "IconBtn", "LineEdit", "TextEdit"] {
        for e in ElementHandle::find_by_element_type_name(&h.ui, t) {
            let p = e.absolute_position();
            let s = e.size();
            let label = e
                .accessible_label()
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| t.into());
            if !(s.width > 0.0 && s.height > 0.0) {
                errs.push(format!(
                    "[{screen}] {t} '{label}' sem tamanho em {width}: {s:?}"
                ));
            }
            if !(p.x >= -0.5 && p.x + s.width <= width + 0.5) {
                errs.push(format!(
                    "[{screen}] {t} '{label}' fora da janela em {width}: x={} w={}",
                    p.x, s.width
                ));
            }
        }
    }
}

fn assert_inside(h: &H, screen: &str, width: f32) {
    let mut errs = Vec::new();
    collect_outside(h, screen, width, &mut errs);
    assert!(errs.is_empty(), "{}", errs.join("\n"));
}

#[test]
fn chat_controls_fit_at_every_width() {
    for width in [420.0, 760.0, 1000.0, 1400.0] {
        let h = H::new();
        sized(&h.ui, width);
        h.fake.respond_with(daemon_with_session());
        h.connect();
        assert_inside(&h, "chat", width);
        let input = ElementHandle::find_by_accessible_label(&h.ui, "Mensagem")
            .find(|e| e.accessible_value().is_some())
            .expect("campo de mensagem");
        assert!(
            input.size().width > width * 0.4,
            "compositor estreito demais em {width}: {}",
            input.size().width
        );
    }
}

#[test]
fn all_screens_fit_controls_and_inputs_across_widths() {
    let screens = [
        "chat",
        "approvals",
        "sessions",
        "jobs",
        "memory",
        "providers",
        "tools",
        "tokens",
        "media",
        "daemon",
        "audit",
        "settings",
        "about",
    ];
    let mut errs = Vec::new();
    for width in [420.0, 480.0, 900.0, 1280.0, 1400.0] {
        let h = H::new();
        {
            let mut p = h.ctx.prefs.borrow_mut();
            p.onboarding_done = true;
            p.reduce_motion = true;
        }
        h.ctx.apply_prefs();
        h.ui.window()
            .set_size(slint::LogicalSize::new(width, 2600.0));
        h.fake.respond_with(populated_daemon());
        h.connect();
        for screen in screens {
            h.ui.global::<AppState>().set_onboarding_open(false);
            h.ctx.navigate(screen);
            h.settle();
            collect_outside(&h, screen, width, &mut errs);
            if matches!(screen, "tools" | "jobs" | "media" | "settings") {
                let edits: Vec<_> =
                    ElementHandle::find_by_element_type_name(&h.ui, "TextEdit").collect();
                assert!(
                    !edits.is_empty(),
                    "[{screen}] nenhum TextEdit (AreaField) encontrado em {width}"
                );
            }
        }
    }
    assert!(errs.is_empty(), "\n{}", errs.join("\n"));
}

#[test]
fn onboarding_fits_at_compact_and_wide_widths() {
    for width in [420.0, 480.0, 900.0, 1280.0] {
        let h = H::new();
        {
            let mut p = h.ctx.prefs.borrow_mut();
            p.reduce_motion = true;
        }
        h.ctx.apply_prefs();
        h.ui.window()
            .set_size(slint::LogicalSize::new(width, 860.0));
        h.fake.respond_with(populated_daemon());
        h.connect();
        kai_gui::screens::onboarding::open(&h.ctx);
        h.ui.global::<OnboardingState>().invoke_refresh();
        h.settle();
        for step in 0..=5 {
            h.ui.global::<OnboardingState>().set_step(step);
            if step == 1 {
                h.ui.global::<OnboardingState>()
                    .invoke_pick("openai".into());
            }
            assert_inside(&h, &format!("onboarding:step{step}"), width);
        }
    }
}

#[test]
fn compact_480_buttons_do_not_overflow_text_or_overlap_controls() {
    let width = 480.0;
    let h = H::new();
    {
        let mut p = h.ctx.prefs.borrow_mut();
        p.onboarding_done = true;
        p.reduce_motion = true;
    }
    h.ctx.apply_prefs();
    h.ui.window()
        .set_size(slint::LogicalSize::new(width, 1600.0));
    h.fake.respond_with(|c| {
        if c.method == "config.get" {
            let mut v = populated_daemon()(c)?;
            v["path"] = serde_json::json!(
                "/home/joaopedrogms/.local/share/kai_assistant_workspace/config.yaml"
            );
            return Ok(v);
        }
        populated_daemon()(c)
    });
    h.connect();

    let mut errs = Vec::new();
    for screen in ["providers", "approvals", "chat", "tokens"] {
        h.ui.global::<AppState>().set_onboarding_open(false);
        h.ctx.navigate(screen);
        h.settle();
        if screen == "chat" {
            h.ui.global::<kai_gui::ui::ChatState>()
                .set_route_label("rota: default".into());
            h.ui.global::<kai_gui::ui::ChatState>()
                .set_usage_label("↑1,2 mil ↓340 tokens".into());
        }
        collect_outside(&h, screen, width, &mut errs);

        // Verifica que nenhum botão foi comprimido abaixo da largura do próprio texto
        // e que botões visíveis da tela não se sobrepõem.
        let mut btns: Vec<(String, f32, f32, f32, f32)> = Vec::new();
        for e in ElementHandle::find_by_element_type_name(&h.ui, "Btn") {
            let p = e.absolute_position();
            let s = e.size();
            let label = e
                .accessible_label()
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| "Btn".into());
            // Texto dentro da faixa vertical do botão não pode vazar nem comprimir o botão.
            for child in ElementHandle::find_by_element_type_name(&h.ui, "Text") {
                let cp = child.absolute_position();
                let cs = child.size();
                if cp.y >= p.y - 1.0
                    && cp.y + cs.height <= p.y + s.height + 1.0
                    && cp.x < p.x + s.width
                    && cp.x + cs.width > p.x
                    && (cs.width > s.width + 1.0
                        || cp.x < p.x - 1.0
                        || cp.x + cs.width > p.x + s.width + 1.0)
                {
                    errs.push(format!(
                        "[{screen}] Btn '{label}' comprimido ({:.1}px < texto {:.1}px) em {width}",
                        s.width, cs.width
                    ));
                }
            }
            btns.push((label.to_string(), p.x, p.y, s.width, s.height));
        }
        for i in 0..btns.len() {
            for j in (i + 1)..btns.len() {
                let (la, ax, ay, aw, ah) = &btns[i];
                let (lb, bx, by, bw, bh) = &btns[j];
                let ox = ax < &(bx + bw - 0.5) && bx < &(ax + aw - 0.5);
                let oy = ay < &(by + bh - 0.5) && by < &(ay + ah - 0.5);
                if ox && oy {
                    errs.push(format!(
                        "[{screen}] Btn '{la}' e '{lb}' se sobrepõem em {width}"
                    ));
                }
            }
        }
    }

    // Em 1280px, nenhum controle em Tokens pode vazar para fora do seu Card.
    h.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1200.0));
    h.ui.global::<AppState>().set_onboarding_open(false);
    h.ctx.navigate("tokens");
    h.settle();
    let cards: Vec<_> = ElementHandle::find_by_element_type_name(&h.ui, "Card")
        .map(|c| {
            let p = c.absolute_position();
            let s = c.size();
            (p.x, p.y, p.x + s.width, p.y + s.height)
        })
        .collect();
    for t in ["Btn", "LineEdit"] {
        for e in ElementHandle::find_by_element_type_name(&h.ui, t) {
            let p = e.absolute_position();
            let s = e.size();
            let label = e
                .accessible_label()
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| t.into());
            // Verifica controles cujo canto esquerdo e centro vertical caem dentro de algum Card.
            let cy = p.y + s.height * 0.5;
            if let Some(&(cx0, _, cx1, _)) = cards.iter().find(|&&(x0, y0, x1, y1)| {
                p.x >= x0 - 0.5 && p.x <= x1 + 0.5 && cy >= y0 && cy <= y1
            }) {
                if p.x < cx0 - 0.5 || p.x + s.width > cx1 + 0.5 {
                    errs.push(format!(
                        "[tokens@1280] {t} '{label}' vaza do Card ({cx0:.1}..{cx1:.1}): x={:.1} w={:.1}",
                        p.x, s.width
                    ));
                }
            }
        }
    }

    // Em 480px, todos os rótulos do stepper do onboarding cabem dentro do modal (16..464).
    h.ui.window()
        .set_size(slint::LogicalSize::new(480.0, 860.0));
    kai_gui::screens::onboarding::open(&h.ctx);
    h.ui.global::<OnboardingState>().invoke_refresh();
    h.settle();
    let modal = ElementHandle::find_by_element_type_name(&h.ui, "OnboardingScreen")
        .next()
        .expect("OnboardingScreen");
    let mp = modal.absolute_position();
    let ms = modal.size();
    for step in ElementHandle::find_by_element_type_name(&h.ui, "StepDot") {
        let sp = step.absolute_position();
        let ss = step.size();
        let label = step.accessible_label().unwrap_or_default();
        if sp.x < mp.x - 0.5 || sp.x + ss.width > mp.x + ms.width + 0.5 {
            errs.push(format!(
                "[onboarding@480] StepDot '{label}' vaza do modal ({:.1}..{:.1}): x={:.1} w={:.1}",
                mp.x,
                mp.x + ms.width,
                sp.x,
                ss.width
            ));
        }
    }

    assert!(errs.is_empty(), "\n{}", errs.join("\n"));
}

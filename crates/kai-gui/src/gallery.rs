//! Galeria de capturas para verificação visual (`kai-gui --gallery DIR`).
//!
//! Percorre combinações tema × largura × tela, espera a tela assentar e salva
//! `take_snapshot()` da janela real (renderer Skia, com desfoque) como PNG.
//! Ferramenta de desenvolvimento: não altera config do daemon nem preferências
//! salvas (o tema é trocado só em memória).

use crate::Ctx;
use slint::ComponentHandle;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

pub const SCREENS: &[&str] = &[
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
    "onboarding",
];

#[derive(Debug, Clone)]
pub struct Gallery {
    pub dir: PathBuf,
    pub shots: Vec<(String, u32, String)>,
}

impl Gallery {
    /// `themes`, `widths`, `screens` vazios = padrão.
    pub fn new(dir: PathBuf, themes: &[String], widths: &[u32], screens: &[String]) -> Self {
        let themes: Vec<String> = if themes.is_empty() {
            vec!["dark".into(), "light".into()]
        } else {
            themes.to_vec()
        };
        let widths: Vec<u32> = if widths.is_empty() {
            vec![480, 900, 1280]
        } else {
            widths.to_vec()
        };
        let screens: Vec<String> = if screens.is_empty() {
            SCREENS.iter().map(|s| s.to_string()).collect()
        } else {
            screens.to_vec()
        };
        let mut shots = Vec::new();
        for t in &themes {
            for w in &widths {
                for s in &screens {
                    shots.push((t.clone(), *w, s.clone()));
                }
            }
        }
        Self { dir, shots }
    }
}

fn save_png(
    path: &std::path::Path,
    buf: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
) -> anyhow::Result<()> {
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), buf.width(), buf.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(buf.as_bytes())?;
    Ok(())
}

pub fn run(ctx: Rc<Ctx>, g: Gallery) {
    std::fs::create_dir_all(&g.dir).ok();
    {
        let mut p = ctx.prefs.borrow_mut();
        p.reduce_motion = true;
        // Só em memória (nunca grava em disco): evita que o modal apareça
        // automaticamente por cima das outras telas quando conectado.
        p.onboarding_done = true;
    }
    let idx = Rc::new(Cell::new(0usize));
    let phase = Rc::new(Cell::new(false));
    let timer = Rc::new(slint::Timer::default());
    let t2 = timer.clone();
    // Dá tempo para conectar e carregar a primeira tela.
    slint::Timer::single_shot(Duration::from_millis(2500), move || {
        t2.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(600),
            move || {
                let i = idx.get();
                let Some((theme, width, screen)) = g.shots.get(i).cloned() else {
                    let _ = slint::quit_event_loop();
                    return;
                };
                let ui = ctx.ui();
                if !phase.get() {
                    // Prepara a cena.
                    ctx.prefs.borrow_mut().theme = theme.clone();
                    ctx.apply_prefs();
                    crate::screens::chat::rerender(&ctx);
                    ui.window()
                        .set_size(slint::LogicalSize::new(width as f32, 860.0));
                    if screen == "onboarding" {
                        crate::screens::onboarding::open(&ctx);
                        if ctx.connected.get() {
                            ui.global::<crate::ui::OnboardingState>().invoke_refresh();
                        }
                    } else {
                        ui.global::<crate::ui::AppState>()
                            .set_onboarding_open(false);
                        ctx.navigate(&screen);
                    }
                    phase.set(true);
                } else {
                    // Captura.
                    let name = format!("{theme}-{width}-{screen}.png");
                    match ui.window().take_snapshot() {
                        Ok(buf) => {
                            if let Err(e) = save_png(&g.dir.join(&name), &buf) {
                                eprintln!("[galeria] {name}: {e}");
                            } else {
                                eprintln!("[galeria] {name} ({}x{})", buf.width(), buf.height());
                            }
                        }
                        Err(e) => eprintln!("[galeria] {name}: {e}"),
                    }
                    phase.set(false);
                    idx.set(i + 1);
                }
            },
        );
    });
    // Mantém o timer vivo até o fim do laço de eventos.
    std::mem::forget(timer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_widths_and_onboarding_screen_are_included() {
        assert!(SCREENS.contains(&"onboarding"));
        assert!(SCREENS.contains(&"about"));
        let g = Gallery::new(PathBuf::from("/tmp/g"), &[], &[], &[]);
        assert!(g.shots.iter().any(|(_, w, _)| *w == 480));
        assert!(g.shots.iter().any(|(_, w, _)| *w == 900));
        assert!(g.shots.iter().any(|(_, w, _)| *w == 1280));
        assert!(g.shots.iter().any(|(_, _, s)| s == "onboarding"));

        let custom = Gallery::new(
            PathBuf::from("/tmp/g"),
            &["dark".into()],
            &[640],
            &["chat".into()],
        );
        assert_eq!(custom.shots, vec![("dark".into(), 640, "chat".into())]);
    }
}

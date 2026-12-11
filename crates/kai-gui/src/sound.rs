//! Efeitos sonoros curtos (spec 5.7). A interface só conhece [`Sound`]; o
//! reprodutor real vive em [`crate::audio`].

use std::cell::RefCell;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sfx {
    /// Mensagem enviada.
    Send,
    /// Resposta concluída.
    Done,
    /// Aprovação pendente.
    Approval,
    /// Erro.
    Error,
}

impl Sfx {
    pub const ALL: [Sfx; 4] = [Sfx::Send, Sfx::Done, Sfx::Approval, Sfx::Error];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Sfx::Send => "enviar",
            Sfx::Done => "resposta concluída",
            Sfx::Approval => "aprovação pendente",
            Sfx::Error => "erro",
        }
    }
}

pub trait Sound {
    /// `volume` em 0.0..=1.0. Nunca bloqueia a thread da interface.
    fn play(&self, sfx: Sfx, volume: f32);
}

/// Silêncio (sem dispositivo de áudio, ou em testes que não ouvem).
pub struct Silent;
impl Sound for Silent {
    fn play(&self, _: Sfx, _: f32) {}
}

/// Para testes: lembra o que tocou.
#[derive(Default)]
#[allow(dead_code)]
pub struct RecordingSound {
    pub played: RefCell<Vec<Sfx>>,
}

impl Sound for Rc<RecordingSound> {
    fn play(&self, sfx: Sfx, _: f32) {
        self.played.borrow_mut().push(sfx);
    }
}

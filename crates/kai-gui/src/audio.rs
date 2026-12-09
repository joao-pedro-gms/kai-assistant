//! Reprodutor real dos efeitos sonoros (preenchido na Tarefa 6).

pub fn player() -> Box<dyn crate::sound::Sound> {
    Box::new(crate::sound::Silent)
}

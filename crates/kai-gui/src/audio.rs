//! Reprodutor real dos efeitos sonoros (spec 5.7).
//!
//! Os WAVs (gerados com ElevenLabs, cortados e normalizados) vão embutidos no
//! binário. Para não puxar dependências nativas de áudio (ALSA/cpal), cada som é
//! tocado por um reprodutor do sistema — `pw-play` (PipeWire), `paplay`
//! (PulseAudio) ou `aplay` (ALSA) — em processo filho, sem bloquear a interface.
//! O mudo do sistema vale naturalmente: o som passa pelo servidor de áudio.

use crate::sound::{Sfx, Silent, Sound};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const SEND: &[u8] = include_bytes!("../assets/sounds/send.wav");
pub const DONE: &[u8] = include_bytes!("../assets/sounds/done.wav");
pub const APPROVAL: &[u8] = include_bytes!("../assets/sounds/approval.wav");
pub const ERROR: &[u8] = include_bytes!("../assets/sounds/error.wav");

pub fn bytes(sfx: Sfx) -> &'static [u8] {
    match sfx {
        Sfx::Send => SEND,
        Sfx::Done => DONE,
        Sfx::Approval => APPROVAL,
        Sfx::Error => ERROR,
    }
}

fn file_name(sfx: Sfx) -> &'static str {
    match sfx {
        Sfx::Send => "send.wav",
        Sfx::Done => "done.wav",
        Sfx::Approval => "approval.wav",
        Sfx::Error => "error.wav",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Player {
    PwPlay,
    Paplay,
    Aplay,
}

impl Player {
    fn bin(self) -> &'static str {
        match self {
            Player::PwPlay => "pw-play",
            Player::Paplay => "paplay",
            Player::Aplay => "aplay",
        }
    }

    /// Argumentos para tocar `file` com `volume` em 0.0..=1.0.
    pub fn args(self, file: &Path, volume: f32) -> Vec<String> {
        let v = volume.clamp(0.0, 1.0);
        let f = file.to_string_lossy().to_string();
        match self {
            Player::PwPlay => vec![format!("--volume={v:.2}"), f],
            Player::Paplay => vec![format!("--volume={}", (v * 65536.0) as u32), f],
            // aplay não tem volume; só é usado sem os outros dois.
            Player::Aplay => vec!["-q".into(), f],
        }
    }
}

fn in_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
        .unwrap_or(false)
}

pub struct SystemPlayer {
    player: Player,
    dir: PathBuf,
    last: Mutex<Option<(Sfx, Instant)>>,
}

impl SystemPlayer {
    pub fn detect() -> Option<Self> {
        let player = [Player::PwPlay, Player::Paplay, Player::Aplay]
            .into_iter()
            .find(|p| in_path(p.bin()))?;
        let dir = kai_client::paths::runtime_dir().join("gui-sounds");
        std::fs::create_dir_all(&dir).ok()?;
        for sfx in Sfx::ALL {
            let path = dir.join(file_name(sfx));
            let ok = std::fs::read(&path)
                .map(|b| b == bytes(sfx))
                .unwrap_or(false);
            if !ok {
                let tmp = path.with_extension("tmp");
                std::fs::write(&tmp, bytes(sfx)).ok()?;
                std::fs::rename(&tmp, &path).ok()?;
            }
        }
        Some(Self {
            player,
            dir,
            last: Mutex::new(None),
        })
    }
}

impl Sound for SystemPlayer {
    fn play(&self, sfx: Sfx, volume: f32) {
        if volume <= 0.0 {
            return;
        }
        // O mesmo som repetido em rajada (ex.: vários erros) toca uma vez.
        {
            let mut last = self.last.lock().unwrap();
            if let Some((s, t)) = *last {
                if s == sfx && t.elapsed() < Duration::from_millis(250) {
                    return;
                }
            }
            *last = Some((sfx, Instant::now()));
        }
        let path = self.dir.join(file_name(sfx));
        let child = Command::new(self.player.bin())
            .args(self.player.args(&path, volume))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            // Recolhe o processo sem prender a interface.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

/// Toca um efeito sonoro (`send|done|approval|error`) em thread própria,
/// sem dependências nativas de áudio: usa `pw-play`/`paplay`/`aplay`.
#[tauri::command]
pub fn play_sound(kind: String, volume: f32) {
    let sfx = match kind.as_str() {
        "send" => Sfx::Send,
        "done" => Sfx::Done,
        "approval" => Sfx::Approval,
        "error" => Sfx::Error,
        _ => return,
    };
    std::thread::spawn(move || {
        player().play(sfx, volume);
    });
}

/// Reprodutor do sistema, ou silêncio se não houver nenhum (ou `KAI_GUI_SOUNDS=0`).
pub fn player() -> Box<dyn Sound> {
    if std::env::var("KAI_GUI_SOUNDS").as_deref() == Ok("0") {
        return Box::new(Silent);
    }
    match SystemPlayer::detect() {
        Some(p) => Box::new(p),
        None => Box::new(Silent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_sounds_are_short_valid_wavs() {
        for sfx in Sfx::ALL {
            let b = bytes(sfx);
            assert_eq!(&b[0..4], b"RIFF", "{sfx:?}");
            assert_eq!(&b[8..12], b"WAVE", "{sfx:?}");
            // 24 kHz mono 16 bits: no máximo ~1,5 s.
            assert!(b.len() < 24_000 * 2 * 3 / 2 + 1024, "{sfx:?} longo demais");
        }
    }

    #[test]
    fn player_args_scale_volume() {
        let f = Path::new("/x/a.wav");
        assert_eq!(
            Player::PwPlay.args(f, 0.5),
            vec!["--volume=0.50", "/x/a.wav"]
        );
        assert_eq!(
            Player::Paplay.args(f, 2.0),
            vec!["--volume=65536", "/x/a.wav"]
        );
        assert_eq!(Player::Aplay.args(f, 0.3), vec!["-q", "/x/a.wav"]);
    }
}

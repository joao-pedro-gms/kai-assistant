//! Preferências locais da interface (tema, movimento, sons, navegação,
//! onboarding). Não é configuração do daemon: essa só muda via daemon.
//!
//! O tema padrão é `light` (novo design claro por padrão); `KAI_GUI_THEME`
//! e `KAI_REDUCED_MOTION=1` têm precedência sobre o arquivo.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// "light" | "dark"
    pub theme: String,
    pub reduce_motion: bool,
    pub sounds: bool,
    /// 0.0..=1.0
    pub volume: f32,
    pub sidebar_collapsed: bool,
    pub onboarding_done: bool,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "light".into(),
            reduce_motion: false,
            sounds: true,
            volume: 0.6,
            sidebar_collapsed: false,
            onboarding_done: false,
            path: None,
        }
    }
}

impl Prefs {
    pub fn default_path() -> PathBuf {
        kai_client::paths::config_dir().join("gui.json")
    }

    /// Lê do disco; `KAI_GUI_THEME` e `KAI_REDUCED_MOTION=1` têm precedência.
    pub fn load(path: PathBuf) -> Self {
        let mut p: Prefs = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        p.path = Some(path);
        if let Ok(t) = std::env::var("KAI_GUI_THEME") {
            if t == "light" || t == "dark" {
                p.theme = t;
            }
        }
        if std::env::var("KAI_REDUCED_MOTION").as_deref() == Ok("1") {
            p.reduce_motion = true;
        }
        p.sanitize();
        p
    }

    fn sanitize(&mut self) {
        if self.theme != "dark" {
            self.theme = "light".into();
        }
        self.volume = if self.volume.is_finite() {
            self.volume.clamp(0.0, 1.0)
        } else {
            0.6
        };
    }

    #[allow(dead_code)]
    pub fn dark(&self) -> bool {
        self.theme == "dark"
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let at_path = |error: std::io::Error| format!("{}: {error}", path.display());
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(at_path)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(at_path)?;
        std::fs::rename(&tmp, path).map_err(at_path)
    }
}

/// Preferências atuais da GUI, no formato do arquivo (sem o caminho local).
#[tauri::command]
pub fn prefs_get(state: tauri::State<'_, crate::bridge::Bridge>) -> serde_json::Value {
    let prefs = state.prefs.lock().unwrap();
    serde_json::to_value(&*prefs).unwrap_or(serde_json::Value::Null)
}

/// Substitui as preferências vindas da interface, sanitiza e grava em disco.
#[tauri::command]
pub fn prefs_set(
    state: tauri::State<'_, crate::bridge::Bridge>,
    prefs: serde_json::Value,
) -> Result<(), String> {
    let mut next: Prefs = serde_json::from_value(prefs).map_err(|e| e.to_string())?;
    let mut guard = state.prefs.lock().unwrap();
    next.path = guard.path.clone();
    next.sanitize();
    *guard = next;
    guard.save()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tema_padrao_eh_claro() {
        assert_eq!(Prefs::default().theme, "light");
        assert!(!Prefs::default().dark());
    }

    #[test]
    fn ida_e_volta_sanitiza() {
        let dir = std::env::temp_dir().join(format!("kai-prefs-{}", std::process::id()));
        let path = dir.join("gui.json");
        let mut p = Prefs::load(path.clone());
        // Sem arquivo, o padrão novo é o tema claro.
        assert_eq!(p.theme, "light");
        p.theme = "dark".into();
        p.volume = 3.0;
        p.sanitize();
        p.save().unwrap();
        let back = Prefs::load(path);
        assert_eq!(back.theme, "dark");
        assert!(back.dark());
        assert_eq!(back.volume, 1.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn falha_ao_salvar_pode_tentar_de_novo() {
        let dir = std::env::temp_dir().join(format!("kai-prefs-retry-{}", std::process::id()));
        let path = dir.join("gui.json");
        std::fs::create_dir_all(&path).unwrap();
        let mut prefs = Prefs {
            path: Some(path.clone()),
            reduce_motion: true,
            ..Prefs::default()
        };
        prefs.theme = "dark".into();
        assert!(prefs.save().unwrap_err().contains("gui.json"));
        std::fs::remove_dir(&path).unwrap();
        prefs.save().unwrap();
        let saved: Prefs = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(saved.reduce_motion);
        assert_eq!(saved.theme, "dark");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn tema_desconhecido_cai_para_claro() {
        let mut p = Prefs {
            theme: "neon".into(),
            ..Prefs::default()
        };
        p.sanitize();
        assert_eq!(p.theme, "light");
        assert!(!p.dark());
    }
}

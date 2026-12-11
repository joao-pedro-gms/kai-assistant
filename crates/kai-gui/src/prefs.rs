//! Preferências locais da interface (tema, movimento, sons, navegação,
//! onboarding). Não é configuração do daemon: essa só muda via daemon.
//!
//! O tema padrão é `light` (novo design claro por padrão); `KAI_GUI_THEME`
//! e `KAI_REDUCED_MOTION=1` têm precedência sobre o arquivo.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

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

/// Caminho temporário único por processo (`gui.json.<pid>.tmp`).
///
/// Defesa em profundidade do #113: mesmo que dois processos escapem do
/// single-instance, eles não compartilham o arquivo temporário, então um
/// `write`/`rename` não sobrescreve o do outro (lost-update). Dentro do
/// processo, o `Mutex` em `Bridge` já serializa os saves.
fn tmp_path(path: &Path) -> PathBuf {
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "gui.json".into());
    path.with_file_name(format!("{file_name}.{pid}.tmp"))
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
        let tmp = tmp_path(path);
        let escrita: Result<(), String> = (|| {
            let mut file = std::fs::File::create(&tmp).map_err(at_path)?;
            file.write_all(text.as_bytes()).map_err(at_path)?;
            file.sync_all().map_err(at_path)?;
            Ok(())
        })();
        if let Err(erro) = escrita {
            let _ = std::fs::remove_file(&tmp);
            return Err(erro);
        }
        if let Err(erro) = std::fs::rename(&tmp, path).map_err(at_path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(erro);
        }
        // Durabilidade do rename: fsync do diretório (tolerar plataformas
        // que não suportam fsync em diretório).
        if let Some(dir) = path.parent() {
            if let Ok(dir_file) = std::fs::File::open(dir) {
                let _ = dir_file.sync_all();
            }
        }
        Ok(())
    }
}

/// Preferências atuais da GUI, no formato do arquivo (sem o caminho local).
#[tauri::command]
pub fn prefs_get(state: tauri::State<'_, crate::bridge::Bridge>) -> serde_json::Value {
    let prefs = state.prefs.lock().unwrap();
    serde_json::to_value(&*prefs).unwrap_or(serde_json::Value::Null)
}

/// Sanitiza `next`, grava em disco e só então substitui `guard` em memória.
/// Se o save falhar, `guard` mantém o valor anterior (rollback natural).
fn replace_and_save(guard: &mut Prefs, mut next: Prefs) -> Result<(), String> {
    next.path = guard.path.clone();
    next.sanitize();
    next.save()?;
    *guard = next;
    Ok(())
}

/// Substitui as preferências vindas da interface, sanitiza e grava em disco.
#[tauri::command]
pub fn prefs_set(
    state: tauri::State<'_, crate::bridge::Bridge>,
    prefs: serde_json::Value,
) -> Result<(), String> {
    let next: Prefs = serde_json::from_value(prefs).map_err(|e| e.to_string())?;
    let mut guard = state.prefs.lock().unwrap();
    replace_and_save(&mut guard, next)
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
    fn falha_ao_salvar_mantem_valor_anterior_em_memoria() {
        let base = std::env::temp_dir().join(format!("kai-prefs-rollback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // Arquivo comum ocupando o lugar do diretório-pai: o save falha
        // logo no create_dir_all, forçando o erro.
        let blocker = base.join("bloqueio");
        std::fs::write(&blocker, b"x").unwrap();
        let mut atual = Prefs {
            theme: "dark".into(),
            path: Some(blocker.join("gui.json")),
            ..Prefs::default()
        };
        let anterior = atual.clone();
        let next = Prefs {
            theme: "light".into(),
            reduce_motion: true,
            sounds: false,
            ..Prefs::default()
        };
        let erro = replace_and_save(&mut atual, next).unwrap_err();
        assert!(erro.contains("gui.json"), "erro inesperado: {erro}");
        assert_eq!(atual, anterior);
        assert_eq!(atual.theme, "dark");
        assert!(!atual.reduce_motion);
        let _ = std::fs::remove_dir_all(&base);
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

    #[test]
    fn tmp_tem_pid_no_nome() {
        let path = PathBuf::from("/config/gui.json");
        let tmp = tmp_path(&path);
        assert_eq!(
            tmp.file_name().unwrap().to_string_lossy(),
            format!("gui.json.{}.tmp", std::process::id())
        );
        assert_eq!(tmp.parent(), path.parent());
    }

    #[test]
    fn salvar_nao_deixa_tmp_para_tras_e_grava_final_esperado() {
        let dir = std::env::temp_dir().join(format!("kai-prefs-tmp-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("gui.json");
        let mut prefs = Prefs {
            path: Some(path.clone()),
            ..Prefs::default()
        };
        prefs.theme = "dark".into();
        prefs.save().unwrap();
        // O arquivo final é o esperado...
        let saved: Prefs = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.theme, "dark");
        // ...e nenhum `.tmp` ficou para trás no diretório.
        assert!(!tmp_path(&path).exists());
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            assert!(
                !entry.file_name().to_string_lossy().ends_with(".tmp"),
                "tmp esquecido: {}",
                entry.path().display()
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn falha_ao_renomear_remove_tmp() {
        let dir = std::env::temp_dir().join(format!("kai-prefs-tmp-falha-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("gui.json");
        // Diretório no lugar do arquivo final: o rename falha.
        std::fs::create_dir_all(&path).unwrap();
        let prefs = Prefs {
            path: Some(path.clone()),
            ..Prefs::default()
        };
        assert!(prefs.save().is_err());
        assert!(
            !tmp_path(&path).exists(),
            "tmp deveria ter sido removido após a falha"
        );
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            assert!(
                !entry.file_name().to_string_lossy().ends_with(".tmp"),
                "tmp esquecido: {}",
                entry.path().display()
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

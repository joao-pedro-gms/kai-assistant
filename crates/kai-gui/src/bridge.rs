//! Ponte entre o webview (Tauri) e o daemon.
//!
//! Porte fiel do antigo `backend.rs` (Slint): uma thread conectora mantém a
//! conexão com o daemon, reconecta a cada ~1,2s quando o socket não responde,
//! anuncia desconexões uma única vez por queda e bombeia eventos a cada 25ms.
//! Em vez de callbacks para a thread da interface, os eventos saem como
//! `kai://event`/`kai://connection` do Tauri, consumidos pelo frontend.

use kai_client::{CallError, Client};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

/// Prefixo dos erros em que a entrega ao daemon é incerta (pode ter rodado).
pub const UNCERTAIN_PREFIX: &str = "Entrega incerta: ";

/// Classifica o erro de uma chamada: rejeição do daemon e desconexão antes do
/// envio são definitivas (só a mensagem); entrega incerta e timeout ganham o
/// prefixo, para a interface nunca repetir a operação automaticamente.
pub fn classify_error(error: anyhow::Error) -> String {
    match error.downcast_ref::<CallError>() {
        Some(CallError::Rejected { .. } | CallError::Disconnected) => error.to_string(),
        _ => format!("{UNCERTAIN_PREFIX}{error}"),
    }
}

/// Serializa um evento para emissão ao webview. Em caso de falha, registra o
/// erro e devolve `None` — o chamador não emite nada (nunca `Value::Null`,
/// que o listener do frontend não tolera como envelope de evento).
fn event_payload<T: serde::Serialize>(ev: &T) -> Option<Value> {
    match serde_json::to_value(ev) {
        Ok(payload) => Some(payload),
        Err(e) => {
            eprintln!(
                "kai-gui: falha ao serializar evento para o webview ({e}); evento descartado"
            );
            None
        }
    }
}

/// Estado gerenciado pelo Tauri: socket do daemon, cliente compartilhado
/// entre o comando `rpc` e a thread de eventos, e as preferências da GUI.
pub struct Bridge {
    pub socket: PathBuf,
    pub client: Arc<Mutex<Option<Arc<Client>>>>,
    pub prefs: Mutex<crate::prefs::Prefs>,
}

impl Bridge {
    /// Sobe a thread conectora/bombeadora e devolve o estado pronto.
    pub fn start(app: AppHandle, socket: PathBuf) -> Self {
        let slot: Arc<Mutex<Option<Arc<Client>>>> = Arc::new(Mutex::new(None));
        {
            let slot = slot.clone();
            let socket = socket.clone();
            std::thread::spawn(move || {
                let mut announced_down = false;
                loop {
                    let client = match Client::connect(&socket) {
                        Ok(c) => Arc::new(c),
                        Err(e) => {
                            *slot.lock().unwrap() = None;
                            if !announced_down {
                                announced_down = true;
                                let _ = app.emit(
                                    "kai://connection",
                                    json!({
                                        "connected": false,
                                        "note": format!(
                                            "daemon inacessível em {} ({e})",
                                            socket.display()
                                        ),
                                        "socket": socket.display().to_string(),
                                    }),
                                );
                            }
                            std::thread::sleep(Duration::from_millis(1200));
                            continue;
                        }
                    };
                    *slot.lock().unwrap() = Some(client.clone());
                    let _ = app.emit(
                        "kai://connection",
                        json!({
                            "connected": true,
                            "note": Value::Null,
                            "socket": socket.display().to_string(),
                        }),
                    );
                    loop {
                        match client.poll_event() {
                            Ok(Some(ev)) => {
                                if let Some(payload) = event_payload(&ev) {
                                    let _ = app.emit("kai://event", payload);
                                }
                            }
                            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                            Err(_) => break,
                        }
                    }
                    *slot.lock().unwrap() = None;
                    let _ = app.emit(
                        "kai://connection",
                        json!({
                            "connected": false,
                            "note": "conexão com o daemon caiu; reconectando…",
                            "socket": socket.display().to_string(),
                        }),
                    );
                    announced_down = true;
                    std::thread::sleep(Duration::from_millis(600));
                }
            });
        }
        Self {
            socket,
            client: slot,
            prefs: Mutex::new(crate::prefs::Prefs::load(
                crate::prefs::Prefs::default_path(),
            )),
        }
    }
}

/// Única porta do frontend para o daemon: método do protocolo + parâmetros,
/// executados fora da thread do webview com o erro já classificado.
#[tauri::command]
pub async fn rpc(state: State<'_, Bridge>, method: String, params: Value) -> Result<Value, String> {
    let client = state.client.lock().unwrap().clone();
    let Some(client) = client else {
        return Err("daemon desconectado".into());
    };
    tauri::async_runtime::spawn_blocking(move || {
        client.call(&method, params).map_err(classify_error)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Caminho do socket que a interface está usando (para diagnóstico).
#[tauri::command]
pub fn socket_path(state: State<'_, Bridge>) -> String {
    state.socket.display().to_string()
}

/// Estado atual da conexão. Existe para o frontend não perder o evento
/// `kai://connection` emitido antes de a página registrar o listener.
#[tauri::command]
pub fn connection_state(state: State<'_, Bridge>) -> Value {
    let connected = state
        .client
        .lock()
        .map(|slot| slot.is_some())
        .unwrap_or(false);
    json!({
        "connected": connected,
        "note": if connected {
            Value::Null
        } else {
            json!(format!(
                "daemon inacessível em {} (tentando reconectar…)",
                state.socket.display()
            ))
        },
        "socket": state.socket.display().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erro_rejeitado_eh_definitivo_sem_prefixo() {
        let erro = anyhow::Error::new(CallError::Rejected {
            code: 42,
            message: "parâmetro inválido".into(),
        });
        assert_eq!(classify_error(erro), "parâmetro inválido (42)");
    }

    #[test]
    fn desconexao_antes_do_envio_eh_definitiva_sem_prefixo() {
        let erro = anyhow::Error::new(CallError::Disconnected);
        assert_eq!(classify_error(erro), "conexão com o daemon encerrada");
    }

    struct NaoSerializavel;

    impl serde::Serialize for NaoSerializavel {
        fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
        where
            S: serde::Serializer,
        {
            Err(serde::ser::Error::custom("falha forçada de serialização"))
        }
    }

    #[test]
    fn evento_serializavel_vira_payload() {
        assert_eq!(
            event_payload(&json!({"kind": "approval.requested"})),
            Some(json!({"kind": "approval.requested"}))
        );
    }

    #[test]
    fn evento_nao_serializavel_vira_none_e_nao_null() {
        // `None` sinaliza ao chamador para não emitir nada ao webview.
        assert_eq!(event_payload(&NaoSerializavel), None);
    }

    #[test]
    fn entrega_incerta_e_timeout_ganham_prefixo() {
        for erro in [
            anyhow::Error::new(CallError::DeliveryUncertain),
            anyhow::Error::new(CallError::Timeout),
            anyhow::anyhow!("falha qualquer"),
        ] {
            let texto = classify_error(erro);
            assert!(texto.starts_with(UNCERTAIN_PREFIX), "{texto}");
        }
    }
}

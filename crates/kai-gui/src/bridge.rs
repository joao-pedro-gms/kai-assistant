//! Ponte entre o webview (Tauri) e o daemon.
//!
//! Porte fiel do antigo `backend.rs` (Slint): uma thread conectora mantém a
//! conexão com o daemon, reconecta a cada ~1,2s quando o socket não responde,
//! anuncia desconexões uma única vez por queda e bombeia eventos a cada 25ms.
//! Em vez de callbacks para a thread da interface, os eventos saem como
//! `kai://event`/`kai://connection` do Tauri, consumidos pelo frontend.
//! Ao (re)conectar, a thread recupera antes do poll ao vivo o backlog de
//! eventos perdidos na janela de queda via `events.subscribe(last_seq)`
//! (issue #110): o daemon só faz broadcast ao vivo, sem replay automático.

use kai_client::{CallError, Client};
use kai_protocol::EventEnvelope;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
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

/// Reemite o backlog de `events.subscribe` em ordem de `seq` e devolve o novo
/// cursor. Eventos com `seq <= last_seq` são descartados (o backlog normal já
/// vem com `seq > after`, mas sobreposição com o poll ao vivo pode repetir
/// seqs; duplicatas dentro do próprio backlog também caem aqui). Payload não
/// serializável é descartado, mas o cursor avança mesmo assim para o evento
/// ruim não ser reenviado a cada reconexão.
///
/// Na primeira conexão (`last_seq == 0`) nada é reemitido: histórico de
/// sessões anteriores não deve ser despejado no app recém-aberto. Só o cursor
/// avança para o maior `seq` do backlog, para o poll ao vivo partir dali.
fn replay_backlog<F>(mut last_seq: i64, mut backlog: Vec<EventEnvelope>, mut emit: F) -> i64
where
    F: FnMut(Value),
{
    backlog.sort_by_key(|ev| ev.seq);
    if last_seq == 0 {
        let highest = backlog.iter().map(|ev| ev.seq).max().unwrap_or(last_seq);
        return highest.max(last_seq);
    }
    for ev in backlog {
        if ev.seq <= last_seq {
            continue;
        }
        if let Some(payload) = event_payload(&ev) {
            emit(payload);
        }
        last_seq = ev.seq;
    }
    last_seq
}

/// Estado gerenciado pelo Tauri: socket do daemon, cliente compartilhado
/// entre o comando `rpc` e a thread de eventos, e as preferências da GUI.
pub struct Bridge {
    pub socket: PathBuf,
    pub client: Arc<Mutex<Option<Arc<Client>>>>,
    /// Maior `seq` já emitido ao webview (0 = nada emitido ainda). É o cursor
    /// do replay de reconexão: `subscribe(None, last_seq)` na (re)conexão.
    pub last_seq: Arc<AtomicI64>,
    pub prefs: Mutex<crate::prefs::Prefs>,
}

impl Bridge {
    /// Sobe a thread conectora/bombeadora e devolve o estado pronto.
    pub fn start(app: AppHandle, socket: PathBuf) -> Self {
        let slot: Arc<Mutex<Option<Arc<Client>>>> = Arc::new(Mutex::new(None));
        let last_seq: Arc<AtomicI64> = Arc::new(AtomicI64::new(0));
        {
            let slot = slot.clone();
            let socket = socket.clone();
            let last_seq = last_seq.clone();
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
                    // Replay antes do poll ao vivo (#110): eventos emitidos
                    // pelo daemon durante a queda (run.finished,
                    // approval.requested…) só chegam via subscribe; o poll
                    // sozinho nunca os veria neste cliente novo. Na primeira
                    // conexão `replay_backlog` só avança o cursor, sem emitir.
                    let after = last_seq.load(Ordering::SeqCst);
                    match client.subscribe(None, after) {
                        Ok(backlog) => {
                            let app_for_replay = app.clone();
                            let new_last_seq = replay_backlog(after, backlog, |payload| {
                                let _ = app_for_replay.emit("kai://event", payload);
                            });
                            last_seq.store(new_last_seq, Ordering::SeqCst);
                        }
                        Err(e) => {
                            // Segue para o poll ao vivo: se a queda derrubou a
                            // conexão, o poll quebra e o loop externo reconecta;
                            // um erro de subscribe não deve prender a thread.
                            eprintln!(
                                "kai-gui: falha ao recuperar backlog de eventos \
                                 (last_seq={after}): {e}; seguindo para o poll ao vivo"
                            );
                        }
                    }
                    loop {
                        match client.poll_event() {
                            Ok(Some(ev)) => {
                                if ev.seq <= last_seq.load(Ordering::SeqCst) {
                                    // Sobreposição com o backlog recém-reemitido
                                    // (broadcast ao vivo durante o subscribe).
                                    continue;
                                }
                                if let Some(payload) = event_payload(&ev) {
                                    let _ = app.emit("kai://event", payload);
                                }
                                // Avança também quando o payload é descartado:
                                // o seq ruim não deve ser replayado para sempre.
                                last_seq.store(ev.seq, Ordering::SeqCst);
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
            last_seq,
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
        // Cursor do replay (#110), para diagnóstico da conexão.
        "last_seq": state.last_seq.load(Ordering::SeqCst),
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

    // Limitação conhecida: a thread de `Bridge::start` depende de um
    // `AppHandle` real do Tauri, então um teste ponta-a-ponta de reconexão com
    // UnixListener fake não é viável neste módulo sem montar um app Tauri de
    // teste. O que se cobre aqui é a lógica extraída (`replay_backlog`); a
    // ordem subscribe→poll ao vivo é estrutural no loop da thread conectora.
    fn envelope(seq: i64) -> EventEnvelope {
        EventEnvelope::new(
            seq,
            "sessao-1",
            "run.finished",
            json!({"seq": seq}),
            "2026-12-11T00:00:00Z",
        )
    }

    fn seqs_emitidos(payloads: &[Value]) -> Vec<i64> {
        payloads
            .iter()
            .map(|p| p["seq"].as_i64().unwrap())
            .collect()
    }

    #[test]
    fn backlog_reemitido_em_ordem_de_seq() {
        let mut emitidos = Vec::new();
        let novo_last = replay_backlog(
            10,
            vec![envelope(12), envelope(11), envelope(13)],
            |payload| emitidos.push(payload),
        );
        assert_eq!(seqs_emitidos(&emitidos), vec![11, 12, 13]);
        assert_eq!(novo_last, 13);
    }

    #[test]
    fn seq_menor_ou_igual_ao_cursor_eh_descartado() {
        let mut emitidos = Vec::new();
        let novo_last = replay_backlog(
            10,
            vec![
                envelope(9),
                envelope(10),
                envelope(11),
                envelope(11),
                envelope(12),
            ],
            |payload| emitidos.push(payload),
        );
        assert_eq!(seqs_emitidos(&emitidos), vec![11, 12]);
        assert_eq!(novo_last, 12);
    }

    #[test]
    fn sobreposicao_total_nao_reemite_nem_move_cursor() {
        let mut emitidos = Vec::new();
        let novo_last = replay_backlog(10, vec![envelope(8), envelope(10)], |payload| {
            emitidos.push(payload)
        });
        assert!(emitidos.is_empty());
        assert_eq!(novo_last, 10);
    }

    #[test]
    fn primeira_conexao_nao_reemite_e_so_avanca_cursor() {
        let mut emitidos = Vec::new();
        let novo_last = replay_backlog(0, vec![envelope(5), envelope(7), envelope(6)], |p| {
            emitidos.push(p)
        });
        assert!(emitidos.is_empty());
        assert_eq!(novo_last, 7);
    }

    #[test]
    fn backlog_vazio_mantem_cursor() {
        let mut emitidos = Vec::new();
        assert_eq!(
            replay_backlog(42, vec![], |payload| emitidos.push(payload)),
            42
        );
        assert_eq!(
            replay_backlog(0, vec![], |payload| emitidos.push(payload)),
            0
        );
        assert!(emitidos.is_empty());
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

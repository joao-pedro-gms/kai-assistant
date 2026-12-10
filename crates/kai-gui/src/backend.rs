//! Transporte entre a GUI e o daemon.
//!
//! A interface só conhece [`Backend::submit`]: cada controle produz uma [`Call`]
//! etiquetada, e a resposta volta ao controlador pela mesma etiqueta. Em produção
//! o [`ThreadBackend`] fala com o daemon por `kai-client` em threads próprias; nos
//! testes o [`FakeBackend`] registra as chamadas e responde de forma síncrona.

use kai_client::{CallError, Client};
use kai_protocol::EventEnvelope;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const UNCERTAIN: &str = "Entrega incerta: ";

pub(crate) fn uncertain_delivery(error: &str) -> bool {
    error.starts_with(UNCERTAIN)
}

fn rpc_error(error: anyhow::Error) -> String {
    match error.downcast_ref::<CallError>() {
        Some(CallError::Rejected { .. } | CallError::Disconnected) => error.to_string(),
        _ => format!("{UNCERTAIN}{error}"),
    }
}

pub(crate) fn request_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "gui-{}-{}-{}",
        std::process::id(),
        time.as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Uma chamada ao daemon. `tag` diz a quem a resposta pertence (`"tela:ação"`).
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub tag: String,
    pub method: String,
    pub params: Value,
}

impl Call {
    pub fn new(tag: impl Into<String>, method: &str, params: Value) -> Self {
        Self {
            tag: tag.into(),
            method: method.to_string(),
            params,
        }
    }
}

/// O que chega do daemon para a thread da interface.
#[derive(Debug, Clone)]
pub enum Inbound {
    Connected,
    Disconnected(String),
    Reply {
        tag: String,
        result: Result<Value, String>,
    },
    Event(EventEnvelope),
}

pub trait Backend {
    fn submit(&self, call: Call);
}

// ------------------------------------------------------------------ produção --

/// Conecta (e reconecta) ao daemon em segundo plano. `deliver` é chamado em
/// threads de trabalho; quem o fornece deve reencaminhar à thread da interface.
pub struct ThreadBackend {
    tx: Sender<Call>,
    alive: Arc<AtomicBool>,
}

impl ThreadBackend {
    pub fn start(socket: PathBuf, deliver: impl Fn(Inbound) + Send + Sync + 'static) -> Self {
        let deliver = Arc::new(deliver);
        let (tx, rx) = channel::<Call>();
        let alive = Arc::new(AtomicBool::new(true));
        let slot: Arc<Mutex<Option<Arc<Client>>>> = Arc::new(Mutex::new(None));

        // Executor: cada chamada roda em sua própria thread para que uma chamada
        // longa (mídia, teste de provedor) não bloqueie as demais.
        {
            let slot = slot.clone();
            let deliver = deliver.clone();
            let alive = alive.clone();
            std::thread::spawn(move || {
                while alive.load(Ordering::SeqCst) {
                    let Ok(call) = rx.recv() else { break };
                    if call.method.starts_with("local.") {
                        let deliver = deliver.clone();
                        std::thread::spawn(move || {
                            let result = crate::local::run(&call.method, &call.params);
                            deliver(Inbound::Reply {
                                tag: call.tag,
                                result,
                            });
                        });
                        continue;
                    }
                    let client = slot.lock().unwrap().clone();
                    let deliver = deliver.clone();
                    match client {
                        Some(client) => {
                            std::thread::spawn(move || {
                                let result =
                                    client.call(&call.method, call.params).map_err(rpc_error);
                                deliver(Inbound::Reply {
                                    tag: call.tag,
                                    result,
                                });
                            });
                        }
                        None => deliver(Inbound::Reply {
                            tag: call.tag,
                            result: Err("daemon desconectado".into()),
                        }),
                    }
                }
            });
        }

        // Conector + bomba de eventos.
        {
            let alive = alive.clone();
            std::thread::spawn(move || {
                let mut announced_down = false;
                while alive.load(Ordering::SeqCst) {
                    let client = match Client::connect(&socket) {
                        Ok(c) => Arc::new(c),
                        Err(e) => {
                            *slot.lock().unwrap() = None;
                            if !announced_down {
                                announced_down = true;
                                deliver(Inbound::Disconnected(format!(
                                    "daemon inacessível em {} ({e})",
                                    socket.display()
                                )));
                            }
                            std::thread::sleep(Duration::from_millis(1200));
                            continue;
                        }
                    };
                    *slot.lock().unwrap() = Some(client.clone());
                    deliver(Inbound::Connected);
                    loop {
                        if !alive.load(Ordering::SeqCst) {
                            return;
                        }
                        match client.poll_event() {
                            Ok(Some(ev)) => deliver(Inbound::Event(ev)),
                            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                            Err(_) => break,
                        }
                    }
                    *slot.lock().unwrap() = None;
                    deliver(Inbound::Disconnected(
                        "conexão com o daemon caiu; reconectando…".into(),
                    ));
                    announced_down = true;
                    std::thread::sleep(Duration::from_millis(600));
                }
            });
        }
        Self { tx, alive }
    }
}

impl Backend for ThreadBackend {
    fn submit(&self, call: Call) {
        let _ = self.tx.send(call);
    }
}

impl Drop for ThreadBackend {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
    }
}

// --------------------------------------------------------------------- testes --

type Responder = Box<dyn Fn(&Call) -> Result<Value, String>>;

/// Backend de teste: guarda cada chamada e responde quando o teste pede.
pub struct FakeBackend {
    pub calls: RefCell<Vec<Call>>,
    pending: RefCell<VecDeque<Call>>,
    responder: RefCell<Responder>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            pending: RefCell::new(VecDeque::new()),
            responder: RefCell::new(Box::new(|_| Ok(json!({"ok": true})))),
        }
    }
}

impl FakeBackend {
    pub fn respond_with(&self, f: impl Fn(&Call) -> Result<Value, String> + 'static) {
        *self.responder.borrow_mut() = Box::new(f);
    }

    /// Próxima chamada ainda sem resposta, já respondida pelo `responder`.
    pub fn next_reply(&self) -> Option<Inbound> {
        let call = self.pending.borrow_mut().pop_front()?;
        let result = (self.responder.borrow())(&call);
        Some(Inbound::Reply {
            tag: call.tag,
            result,
        })
    }

    pub fn methods(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .map(|c| c.method.clone())
            .collect()
    }

    pub fn last(&self, method: &str) -> Option<Call> {
        self.calls
            .borrow()
            .iter()
            .rev()
            .find(|c| c.method == method)
            .cloned()
    }

    pub fn clear(&self) {
        self.calls.borrow_mut().clear();
    }
}

impl Backend for FakeBackend {
    fn submit(&self, call: Call) {
        self.calls.borrow_mut().push(call.clone());
        self.pending.borrow_mut().push_back(call);
    }
}

impl Backend for std::rc::Rc<FakeBackend> {
    fn submit(&self, call: Call) {
        (**self).submit(call)
    }
}

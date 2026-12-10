//! Off-loop RPC: one worker per request so drawing, keys and resize never wait
//! on the daemon. Replies carry the request they answer, so a late answer for a
//! session that is no longer on screen is applied to that session's view.

use anyhow::Result;
use kai_client::Client;
use serde_json::Value;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

#[derive(Debug)]
pub enum RequestKind {
    Sessions,
    Status,
    Create,
    Load(String),
    Send {
        sid: String,
        request_id: String,
        prompt: String,
    },
    Approvals {
        sid: String,
        revision: u64,
    },
    Decide {
        sid: String,
        approval_id: String,
        approve: bool,
    },
    Cancel {
        sid: String,
        run_id: String,
    },
}

pub enum Reply {
    Call(RequestKind, Result<Value>),
    Connected(Result<Client>),
}

type Job = (RequestKind, Arc<Client>, &'static str, Value, Duration);

pub struct Rpc {
    requests: mpsc::Sender<Job>,
    replies: mpsc::Sender<Reply>,
}

impl Rpc {
    pub fn new() -> (Self, mpsc::Receiver<Reply>) {
        let (reply_tx, reply_rx) = mpsc::channel();
        let (request_tx, request_rx) = mpsc::channel::<Job>();
        let replies_for_jobs = reply_tx.clone();
        thread::spawn(move || {
            while let Ok((kind, client, method, params, timeout)) = request_rx.recv() {
                let result = client.call_timeout(method, params, timeout);
                if replies_for_jobs.send(Reply::Call(kind, result)).is_err() {
                    break;
                }
            }
        });
        (
            Self {
                requests: request_tx,
                replies: reply_tx,
            },
            reply_rx,
        )
    }

    pub fn call(
        &self,
        client: &Arc<Client>,
        kind: RequestKind,
        method: &'static str,
        params: Value,
    ) {
        let timeout = match kind {
            RequestKind::Decide { .. } | RequestKind::Cancel { .. } => Duration::from_secs(10),
            RequestKind::Send { .. } => Duration::from_secs(15),
            _ => Duration::from_secs(30),
        };
        let _ = self
            .requests
            .send((kind, Arc::clone(client), method, params, timeout));
    }

    /// Reconnect never shares the request loop: a dead socket must not block a key.
    pub fn reconnect(&self, client: &Arc<Client>) {
        let client = Arc::clone(client);
        let replies = self.replies.clone();
        thread::spawn(move || {
            let _ = replies.send(Reply::Connected(client.reconnect()));
        });
    }
}

//! Agent operations at the server boundary, before transport-specific encoding.

use crate::{Launch, Result};
use async_trait::async_trait;
use serde_json::{Number, Value};
use std::{collections::BTreeMap, future::Future, path::Path, pin::Pin, sync::Arc};
use tokio::sync::{mpsc, oneshot};

#[async_trait]
pub trait AgentConnector: Send + Sync {
    fn validate_work_input(&self, key: &str, content: &[Value]) -> Result<()>;
    async fn connect(&self, launch: Launch, secrets: BTreeMap<String, String>)
    -> Result<Connected>;
}

pub struct Connected {
    pub backend: Arc<dyn AgentBackend>,
    pub events: mpsc::Receiver<Incoming>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InputDelivery {
    /// The server journals input before running the serialized turn.
    Journal,
    /// The agent returns an insertion receipt carrying its message ID.
    Receipt,
}

pub enum PreparedInput {
    Journal,
    Receipt(PreparedCall<Option<Value>>),
}

pub struct StdioServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug)]
pub enum RequestError {
    Rejected(Value),
    Lost,
}

pub type Reply<T = Value> = std::result::Result<T, RequestError>;

/// A driver reserves the correlation data before the server commits dispatch.
pub struct PreparedCall<T> {
    pub id: i64,
    pub method: &'static str,
    reply: Pin<Box<dyn Future<Output = Reply<T>> + Send>>,
}

impl<T> PreparedCall<T> {
    pub fn new(
        id: i64,
        method: &'static str,
        send: impl Future<Output = Reply<T>> + Send + 'static,
    ) -> Self {
        Self {
            id,
            method,
            reply: Box::pin(send),
        }
    }

    pub async fn send(self) -> Reply<T> {
        self.reply.await
    }
}

pub struct Resume {
    pub call: PreparedCall<()>,
    pub replaces_view: bool,
}

#[derive(Clone)]
pub enum CallbackId {
    String(String),
    Number(Number),
}

impl CallbackId {
    pub fn audit_key(&self) -> (String, String) {
        match self {
            Self::String(id) => ("string".into(), id.clone()),
            Self::Number(id) => ("number".into(), id.to_string()),
        }
    }
}

pub enum InteractionReply {
    Answer(Value),
    Invalid(String),
}

pub enum AgentEvent {
    Interaction {
        id: CallbackId,
        kind: &'static str,
        question: Value,
    },
    InteractionCancelled(CallbackId),
    Update {
        session: String,
        body: Value,
    },
}

pub struct Incoming {
    pub event: Result<AgentEvent>,
    /// The driver waits before processing the next frame from this connection.
    pub committed: oneshot::Sender<()>,
}

#[async_trait]
pub trait AgentBackend: Send + Sync {
    fn protocol_version(&self) -> u8;
    fn initialized(&self) -> &Value;
    fn input_delivery(&self) -> InputDelivery;
    fn supports_stdio_mcp(&self) -> bool;

    fn login(&self, method: &str) -> Result<PreparedCall<()>>;
    fn open(&self, cwd: &Path, tools: Option<&StdioServer>) -> PreparedCall<Option<String>>;
    fn resume(
        &self,
        session: &str,
        cwd: &Path,
        tools: Option<&StdioServer>,
        full: bool,
    ) -> Result<Resume>;
    fn defer_restore_updates(&self) -> Option<Box<dyn Send + '_>>;
    fn close(&self, session: &str) -> Option<PreparedCall<()>>;

    fn validate_input(&self, session: &str, content: &[Value]) -> Result<()>;
    fn prepare_input(&self, session: &str, content: &[Value], key: &str) -> Result<PreparedInput>;
    fn reserve_request_id(&self) -> i64;
    fn start_turn(&self);
    async fn run_queued_input(&self, id: i64, session: &str, content: &[Value]) -> Option<String>;

    async fn cancel(&self, session: &str) -> Result<()>;
    async fn answer(&self, id: CallbackId, reply: InteractionReply) -> Result<()>;
    async fn stop(&self);
}

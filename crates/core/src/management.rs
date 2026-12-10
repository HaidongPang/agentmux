use crate::api::{Action, Operation, RELEASE, SessionEventsQuery};
use crate::{Cursor, ErrorKind, Event, Fault, Identity, Result};
use async_trait::async_trait;
use futures_core::Stream;
use serde_json::{Value, json};
use std::{pin::Pin, sync::Arc};

pub const MEMBER_TOKEN_ENV: &str = "AGENTMUX_MEMBER_TOKEN";

pub enum DeviceOperation {
    List,
    Create { name: String },
    Revoke { id: String },
}

pub enum StreamEvent {
    Committed { event: Box<Event>, cursor: Cursor },
    CursorReset,
}

pub type EventStream = Pin<Box<dyn Stream<Item = Result<StreamEvent>> + Send>>;

#[async_trait]
pub trait ManagementApi: Send + Sync {
    async fn info(&self) -> Result<Value>;
    async fn refresh_info(&self) -> Result<Value> {
        self.info().await
    }
    fn permits(&self, _operation: Operation) -> bool {
        true
    }
    async fn execute(&self, action: Action) -> Result<Value>;
    async fn device(&self, _operation: DeviceOperation) -> Result<Value> {
        Err(Fault::new(
            ErrorKind::Forbidden,
            "this operation requires owner access",
        ))
    }
    async fn follow_events(&self, _query: SessionEventsQuery) -> Result<EventStream> {
        Err(Fault::new(
            ErrorKind::Forbidden,
            "this operation requires owner access",
        ))
    }
}
pub type Endpoint = Arc<dyn ManagementApi>;
pub fn server_info(identity: &Identity) -> Value {
    json!({"serverVersion":RELEASE,"apiVersion":"v1","tools":Operation::ALL.iter().filter(|x| **x != Operation::GetWorkMemberContext).map(|x|x.tool_name()).collect::<Vec<_>>(),"identity":identity})
}

fn unauthorized() -> Fault {
    Fault::new(
        ErrorKind::Unauthorized,
        "valid endpoint credential required",
    )
}
pub fn bearer_token<'a>(mut v: impl Iterator<Item = Option<&'a str>>) -> Result<&'a str> {
    let text = v.next().flatten().ok_or_else(unauthorized)?;
    let (scheme, token) = text.split_once(' ').ok_or_else(unauthorized)?;
    if v.next().is_some()
        || !scheme.eq_ignore_ascii_case("Bearer")
        || token.is_empty()
        || token.bytes().any(|b| b.is_ascii_whitespace())
    {
        return Err(unauthorized());
    }
    Ok(token)
}

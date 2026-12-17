//! Forward the state port to the existing SQLite transactions.

use crate::Store;
use agentmux_core::{
    Control, EventPage, Identity, Launch, Position, Result, WorkspacePolicy,
    intake::ProjectEvent,
    persistence::{
        CleanupTarget, Dispatch, EntryRegistration, EntryRequest, MemberGrant, MemberOpen,
        MessageRegistration, NewMessage, NewWork, PendingEvent, PlannedSubscription, PublishResult,
        Queued, Registration, Session, StateRepository, TreeView, TreeWrite, WorkRegistration,
        WorkTreeRegistration, WorkTreeRequest,
    },
};
use async_trait::async_trait;
use serde_json::Value;
use std::path::PathBuf;
use tokio::sync::watch;

macro_rules! implement_repository {
    ($(async fn $name:ident(&self $(, $arg:ident: $ty:ty)* $(,)?) -> $ret:ty;)*) => {
        #[async_trait]
        impl StateRepository for Store {
            fn subscribe(&self) -> watch::Receiver<u64> {
                Store::subscribe(self)
            }

            $(
                async fn $name(&self $(, $arg: $ty)*) -> $ret {
                    Store::$name(self $(, $arg)*).await
                }
            )*
        }
    };
}

agentmux_core::state_repository_methods!(implement_repository);

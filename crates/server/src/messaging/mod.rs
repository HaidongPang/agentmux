//! Addressed Work messages and dispatch to member sessions.
use crate::{application::Application, contract::CreateWorkMessageInput};
use agentmux_core::{
    Identity, Result,
    persistence::{MemberGrant, NewMessage},
};
use serde_json::Value;

impl Application {
    pub(crate) async fn send_message(
        &self,
        input: CreateWorkMessageInput,
        actor: Identity,
        member: Option<MemberGrant>,
    ) -> Result<Value> {
        let message = self
            .store
            .send_message(NewMessage {
                work: input.work_id,
                recipient: input.recipient_id,
                request_key: input.request_key,
                text: input.text,
                actor,
                member,
            })
            .await?;
        for target in message.dispatch {
            self.queue_delivery(target, message.content.clone());
        }
        Ok(message.receipt)
    }
}

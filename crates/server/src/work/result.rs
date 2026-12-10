//! Publish the conclusion of a Work.
use crate::{application::Application, contract::UpdateWorkResultInput};
use agentmux_core::{
    Fault, Identity, Result,
    persistence::{MemberGrant, PublishResult},
};
use serde_json::Value;

impl Application {
    pub(crate) async fn publish_result(
        &self,
        input: UpdateWorkResultInput,
        actor: Identity,
        member: Option<MemberGrant>,
    ) -> Result<Value> {
        let revision = match input.expected_revision {
            Some(revision) => revision,
            None => {
                let snapshot = if let Some(grant) = &member {
                    self.store
                        .member_work(grant.clone(), input.work_id.clone())
                        .await?
                } else {
                    self.store.work(input.work_id.clone()).await?
                };
                snapshot["revision"]
                    .as_i64()
                    .ok_or_else(|| Fault::internal("Work snapshot has no revision"))?
            }
        };
        self.store
            .publish_result(PublishResult {
                work: input.work_id,
                request_key: input.request_key,
                expected_revision: revision,
                text: input.result.text,
                actor,
                member,
            })
            .await
    }
}

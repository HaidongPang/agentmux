//! Configuration matching and asynchronous dispatch for normalized project events.
use crate::{
    application::Application,
    contract::{CreateProjectEventInput, CreateWorkEntryInput, CreateWorkInput},
};
use agentmux_core::persistence::{PendingEvent, PlannedSubscription};
use agentmux_core::{ErrorKind, Fault, Identity, Result, intake::ProjectEvent};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;

impl Subscription {
    fn plan(&self, event: &ProjectEvent) -> PlannedSubscription {
        let correlation =
            (self.enabled && self.source == event.source && self.event_type == event.event_type)
                .then(|| {
                    self.correlation_key
                        .as_deref()
                        .map(|pattern| pattern.replace("{subject}", &event.subject))
                        .unwrap_or_else(|| format!("{}:{}", self.id, event.subject))
                });
        PlannedSubscription {
            id: self.id.clone(),
            correlation,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscription {
    pub id: String,
    pub project: String,
    pub source: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub tree_spec: PathBuf,
    pub correlation_key: Option<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

impl Application {
    pub(crate) async fn create_project_event(
        &self,
        input: CreateProjectEventInput,
        actor: Identity,
    ) -> Result<Value> {
        let plans = self
            .subscriptions
            .iter()
            .filter(|subscription| subscription.project == input.project_id)
            .map(|subscription| subscription.plan(&input.event))
            .collect();
        let receipt = self
            .store
            .admit_event(input.project_id, input.event, actor, plans)
            .await?;
        self.event_wakeup.notify_one();
        Ok(receipt)
    }

    async fn assign(&self, pending: &PendingEvent) -> Result<String> {
        let work = match self.store.event_work(pending.assignment.clone()).await? {
            Some(work) => work,
            None => {
                let subscription = self
                    .subscriptions
                    .iter()
                    .find(|s| {
                        s.project == pending.project && s.id == pending.subscription && s.enabled
                    })
                    .ok_or_else(|| {
                        Fault::conflict("subscription was removed or disabled before assignment")
                    })?;
                let bytes = tokio::fs::read(&subscription.tree_spec)
                    .await
                    .map_err(|err| {
                        Fault::unavailable(format!("cannot read subscription TreeSpec: {err}"))
                    })?;
                let tree = serde_json::from_slice(&bytes).map_err(|err| {
                    Fault::invalid(format!("invalid subscription TreeSpec: {err}"))
                })?;
                let work = self
                    .create_work_scoped(
                        CreateWorkInput {
                            project_id: pending.project.clone(),
                            agent_id: None,
                            tree: Some(tree),
                            request_key: format!("event-work-{}", pending.assignment),
                            workspace: None,
                            content: None,
                        },
                        pending.actor.clone(),
                        Some(pending.assignment.clone()),
                    )
                    .await?;
                work["workId"]
                    .as_str()
                    .ok_or_else(|| Fault::internal("new Work has no ID"))?
                    .into()
            }
        };
        let event = serde_json::to_string_pretty(&pending.event)
            .map_err(|err| Fault::internal(err.to_string()))?;
        let entry = self
            .append_entry(
                CreateWorkEntryInput {
                    work_id: work,
                    request_key: format!("event-entry-{}", pending.assignment),
                    recipients: None,
                    content: vec![json!({"type":"text","text":event})],
                },
                pending.actor.clone(),
            )
            .await?;
        entry["entryId"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Fault::internal("event entry has no ID"))
    }

    pub async fn maintain_events(&self, stop: CancellationToken) {
        // The durable queue, rather than a client request, owns pending assignments.
        loop {
            if stop.is_cancelled() {
                return;
            }
            let pending = match self.store.pending_events().await {
                Ok(pending) => pending,
                Err(error) => {
                    tracing::warn!(error=%error,"could not load pending project events");
                    Vec::new()
                }
            };
            let mut progress = false;
            for pending in pending {
                if stop.is_cancelled() {
                    return;
                }
                let outcome = match self.assign(&pending).await {
                    Ok(entry) => Ok(entry),
                    Err(error) if error.kind == ErrorKind::Internal => {
                        tracing::warn!(error=%error,assignment=%pending.assignment,"project event assignment remains pending");
                        continue;
                    }
                    Err(error) => Err(error.message),
                };
                if let Err(error) = self.store.settle_event(pending.assignment, outcome).await {
                    tracing::warn!(error=%error,"could not record project event outcome");
                } else {
                    progress = true;
                }
            }
            if progress {
                continue;
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = self.event_wakeup.notified() => {},
                _ = tokio::time::sleep(Duration::from_secs(2)) => {},
            }
        }
    }
}

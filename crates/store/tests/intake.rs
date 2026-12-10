use agentmux_core::{Identity, Project, WorkspaceMode, id, intake::ProjectEvent, tree::TreeSpec};
use agentmux_store::{EntryRequest, PlannedSubscription, Store, WorkTreeRequest};
use serde_json::json;
use tempfile::tempdir;

#[tokio::test]
async fn pending_event_recovers_the_same_work_and_entry() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let directory = root.join("state");
    let project: Project = serde_json::from_value(json!({
        "id":"demo","name":"Demo","root":root,
        "profiles":[{"id":"fixture","executable":"/bin/true"}],
        "agents":[{"id":"reviewer","name":"Reviewer","profile_id":"fixture"}],
    }))
    .unwrap();
    let first = Store::open(&directory).unwrap();
    first.configure(vec![project]).await.unwrap();
    let event: ProjectEvent = serde_json::from_value(json!({
        "source":"ci","id":"external-1","type":"pr.changed","subject":"demo#42",
        "data":{"revision":"one"},
    }))
    .unwrap();
    let registered = first
        .admit_event(
            "demo".into(),
            event.clone(),
            Identity::owner(),
            vec![PlannedSubscription {
                id: "review".into(),
                correlation: Some("review:demo#42".into()),
            }],
        )
        .await
        .unwrap();
    let event_id = registered["eventId"].as_str().unwrap().to_owned();
    assert_eq!(registered["dispositions"][0]["state"], "pending");
    drop(first);

    let second = Store::open(&directory).unwrap();
    let pending = second.pending_events().await.unwrap().pop().unwrap();
    assert_eq!(pending.event.id, "external-1");
    let work = id();
    let tree: TreeSpec = serde_json::from_value(json!({
        "nodes":[{"key":"review","agentId":"reviewer"}],
        "roots":["review"],"adjacency":{"review":[]},
    }))
    .unwrap();
    let work_receipt = second
        .register_tree_work(WorkTreeRequest {
            id: work.clone(),
            project: "demo".into(),
            key: "work-1".into(),
            params: json!({}),
            mode: WorkspaceMode::Existing,
            directory: root.to_str().unwrap().into(),
            retention_ms: 0,
            plan: Some(tree.normalize().unwrap()),
            content: None,
            actor: Identity::owner(),
            event_assignment: Some(pending.assignment.clone()),
        })
        .await
        .unwrap();
    assert_eq!(work_receipt.work, work);
    let request = EntryRequest {
        work: work.clone(),
        key: format!("event-entry-{}", pending.assignment),
        recipients: None,
        content: vec![json!({"type":"text","text":"review the PR"})],
        actor: Identity::owner(),
    };
    let entry = second.append_entry(request.clone()).await.unwrap();
    let entry_id = entry.receipt["entryId"].as_str().unwrap().to_owned();
    assert_eq!(entry.dispatch.len(), 1);
    // A crash may leave both records committed while disposition is pending.
    drop(second);

    let third = Store::open(&directory).unwrap();
    assert_eq!(
        third.event_work(pending.assignment.clone()).await.unwrap(),
        Some(work.clone())
    );
    let replayed = third.append_entry(request).await.unwrap();
    assert_eq!(replayed.receipt["entryId"], entry_id);
    assert_eq!(replayed.receipt["deliveries"][0]["status"], "registered");
    assert!(replayed.dispatch.is_empty());
    assert_eq!(third.pending_deliveries().await.unwrap().len(), 1);
    third
        .settle_event(pending.assignment, Ok(entry_id.clone()))
        .await
        .unwrap();
    let receipt = third
        .admit_event("demo".into(), event, Identity::owner(), vec![])
        .await
        .unwrap();
    assert_eq!(receipt["eventId"], event_id);
    assert_eq!(receipt["dispositions"][0]["workId"], work);
    assert_eq!(receipt["dispositions"][0]["entryId"], entry_id);
    assert_eq!(receipt["dispositions"][0]["state"], "admitted");
}

//! Human output for the management CLI. Machine output is one JSON value per line.
use serde_json::Value;

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or("")
}

pub fn render(v: &Value, json: bool) {
    if json {
        println!("{v}");
        return;
    }
    if v.get("entities").is_some() {
        snapshot(v);
        return;
    }
    if v.get("workId").is_some() && v["workspace"].is_object() {
        work(v);
        return;
    }
    if let Some(nodes) = v["nodes"].as_array()
        && let Some(revision) = v["treeRevision"].as_i64()
    {
        tree(&v["workId"], revision, nodes);
        return;
    }
    if let Some(messages) = v["messages"].as_array() {
        if messages.is_empty() {
            println!("No messages.");
        }
        for message in messages {
            render_message(message);
        }
        println!("Mailbox cursor  {}", v["nextAfter"]);
        return;
    }
    if v["messageId"].is_string() && v["recipientId"].is_string() {
        render_message(v);
        return;
    }
    if let Some(rows) = v["projects"].as_array() {
        if rows.is_empty() {
            println!("No projects.");
        }
        for p in rows {
            println!("{}  {}", field(p, "projectId"), field(p, "name"));
            for a in p["agents"].as_array().into_iter().flatten() {
                print!(
                    "  {}  {}  [{}]",
                    field(a, "agentId"),
                    field(a, "name"),
                    field(a, "profileId")
                );
                if let Some(reason) = a["unavailableReason"].as_str() {
                    print!("  {reason}");
                }
                println!();
            }
        }
    } else if let Some(rows) = v["sessions"].as_array() {
        if rows.is_empty() {
            println!("No sessions.");
        }
        for s in rows {
            println!(
                "{}  {}  {}",
                field(s, "sessionId"),
                field(s, "agentId"),
                field(s, "lifecycle")
            );
        }
    } else if let Some(rows) = v["devices"].as_array() {
        if rows.is_empty() {
            println!("No paired devices.");
        }
        for d in rows {
            println!(
                "{}  {}  {}",
                field(d, "deviceId"),
                field(d, "name"),
                if d["revokedAt"].is_null() {
                    "active"
                } else {
                    "revoked"
                }
            );
        }
    } else if let Some(rows) = v["interactions"].as_array() {
        if rows.is_empty() {
            println!("No pending interactions.");
        }
        for q in rows {
            question(q);
        }
    } else if let Some(events) = v["events"].as_array() {
        for e in events {
            event(e);
        }
        println!("Next cursor  {}", v["nextCursor"]);
    } else if v.get("seq").is_some() {
        event(v);
    } else if v.get("operationId").is_some() {
        println!(
            "{}  {}  {}",
            field(v, "kind"),
            field(v, "status"),
            field(v, "operationId")
        );
        println!("Session  {}", field(v, "sessionId"));
        if let Some(message) = v["messageId"].as_str() {
            println!("Message  {message}");
        }
        if let Some(state) = v.pointer("/execution/state").and_then(Value::as_str) {
            println!("Execution  {state}");
        }
        if let Some(reason) = v.pointer("/result/reason").and_then(Value::as_str) {
            println!("{reason}");
        }
    } else {
        println!("{}", serde_json::to_string_pretty(v).expect("JSON value"));
    }
}
fn tree(work: &Value, revision: i64, nodes: &[Value]) {
    use std::collections::{HashMap, HashSet};
    let visible = nodes
        .iter()
        .filter_map(|node| node["agentInstanceId"].as_str())
        .collect::<HashSet<_>>();
    let mut by_parent = HashMap::<Option<&str>, Vec<&Value>>::new();
    for node in nodes {
        let parent = node["parentId"]
            .as_str()
            .filter(|parent| visible.contains(parent));
        by_parent.entry(parent).or_default().push(node);
    }
    println!(
        "Work {}  tree revision {revision}",
        work.as_str().unwrap_or("")
    );
    let mut todo = Vec::new();
    if let Some(roots) = by_parent.remove(&None) {
        let length = roots.len();
        for (index, node) in roots.into_iter().enumerate().rev() {
            todo.push((node, String::new(), index + 1 == length));
        }
    }
    while let Some((node, prefix, last)) = todo.pop() {
        let branch = if last { "└─" } else { "├─" };
        println!(
            "{prefix}{branch} {}  {}",
            field(node, "name"),
            field(node, "agentInstanceId")
        );
        if let Some(children) = by_parent.remove(&node["agentInstanceId"].as_str()) {
            let indent = if last { "   " } else { "│  " };
            let length = children.len();
            for (index, child) in children.into_iter().enumerate().rev() {
                todo.push((child, format!("{prefix}{indent}"), index + 1 == length));
            }
        }
    }
}
fn render_message(value: &Value) {
    println!(
        "Message  {}  {} → {}  {}",
        field(value, "messageId"),
        value["senderId"].as_str().unwrap_or("operator"),
        field(value, "recipientId"),
        field(&value["delivery"], "status")
    );
    println!("{}", field(value, "text"));
}

fn work(v: &Value) {
    println!(
        "Work  {}  {}  revision {}",
        field(v, "workId"),
        field(v, "state"),
        v["revision"]
    );
    if let Some(text) = v["result"]["text"].as_str() {
        println!(
            "Result
{text}"
        );
    }
    let space = &v["workspace"];
    println!(
        "Workspace  {}  {}  {}",
        field(space, "mode"),
        field(space, "state"),
        space["path"]
            .as_str()
            .or(space["reservedPath"].as_str())
            .unwrap_or("")
    );
    if let Some(reason) = space["reason"].as_str() {
        println!("  {reason}");
    }
    let cleanup = &space["cleanup"];
    if cleanup.is_object() {
        println!(
            "Cleanup  {}  {}",
            field(cleanup, "state"),
            field(cleanup, "reason")
        );
        if let Some(detail) = cleanup.pointer("/evidence/detail").and_then(Value::as_str) {
            println!("  {detail}");
        }
    }
    let member = &v["member"];
    if member["agentId"].is_string() {
        println!(
            "Member  {}  {}  {}",
            field(member, "agentId"),
            field(member, "sessionId"),
            field(member, "lifecycle")
        );
        if let Some(reason) = member.pointer("/open/reason").and_then(Value::as_str) {
            println!("  {reason}");
        }
    } else if v["treeRevision"]
        .as_i64()
        .is_some_and(|revision| revision > 0)
    {
        println!("Tree  revision {}", v["treeRevision"]);
    }
    if let Some(entry) = v["initialEntryId"].as_str() {
        println!("Initial entry  {entry}");
    }
    let input = &v["initialInput"];
    if input.is_object() {
        println!(
            "Input  {}  {}",
            field(input, "status"),
            field(input, "submissionId")
        );
        if let Some(message) = input["messageId"].as_str() {
            println!("Message  {message}");
        }
        if let Some(reason) = input["reason"].as_str() {
            println!("  {reason}");
        }
    }
}
fn snapshot(v: &Value) {
    println!(
        "{}  {}  {}",
        field(v, "sessionId"),
        field(v, "agentId"),
        field(v, "lifecycle")
    );
    let state = &v["foreground"];
    println!(
        "Foreground  {} {}  ({})",
        field(state, "state"),
        field(state, "stopReason"),
        field(v, "freshness")
    );
    for entity in v["entities"].as_array().into_iter().flatten() {
        let value = &entity["value"];
        match field(entity, "kind") {
            "message" => {
                let blocks = value["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|b| {
                        b["text"]
                            .as_str()
                            .or(b["uri"].as_str())
                            .or(b["type"].as_str())
                            .unwrap_or("")
                    })
                    .collect::<Vec<_>>();
                println!("{}  {}", field(value, "sessionUpdate"), blocks.join(""));
            }
            "tool" => println!(
                "Tool  {}  {}",
                field(value, "title"),
                field(value, "status")
            ),
            "child" => println!(
                "Child  {}  {}",
                field(value, "platformSessionId"),
                field(value, "title")
            ),
            _ => {}
        }
    }
    for q in v["interactions"].as_array().into_iter().flatten() {
        question(q);
    }
    for op in v["operations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|op| op["status"] == "unknown" || op["status"] == "rejected")
    {
        println!(
            "{}  {}  {}  {}",
            field(op, "kind"),
            field(op, "status"),
            field(op, "operationId"),
            field(&op["result"], "reason")
        );
    }
}
fn question(q: &Value) {
    let content = &q["question"];
    println!(
        "{}  {}  {}",
        field(q, "interactionId"),
        field(q, "kind"),
        content["title"]
            .as_str()
            .or(content["message"].as_str())
            .unwrap_or("")
    );
    for opt in content["options"].as_array().into_iter().flatten() {
        println!("  {}  {}", field(opt, "optionId"), field(opt, "name"));
    }
    if let Some(url) = content["url"].as_str() {
        println!("  {url}");
    }
    if let Some(schema) = content.get("requestedSchema") {
        println!("  Form  {schema}");
    }
}
fn event(e: &Value) {
    println!("{}  {}  {}", e["seq"], field(e, "kind"), e["body"]);
}

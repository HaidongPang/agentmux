//! A TreeSpec is an input document. Persistence uses normalized parent links.
use crate::{Fault, Result, validate_key};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeSpec {
    pub nodes: Vec<TreeNodeSpec>,
    pub roots: Vec<String>,
    pub adjacency: Option<BTreeMap<String, Vec<String>>>,
    pub matrix: Option<Vec<Vec<u8>>>,
    pub result_member_key: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeNodeSpec {
    pub key: String,
    pub agent_id: Option<String>,
    pub agent_instance_id: Option<String>,
    pub name: Option<String>,
    pub responsibility: Option<String>,
    pub subtree_name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TreePlan {
    pub nodes: Vec<TreeNodeSpec>,
    pub parents: Vec<Option<usize>>,
    pub result_member: Option<usize>,
}

impl TreeSpec {
    pub fn normalize(self) -> Result<TreePlan> {
        if self.nodes.is_empty() || self.roots.is_empty() {
            return Err(Fault::invalid(
                "a tree needs nodes and one root per connected component",
            ));
        }
        let mut indices = BTreeMap::new();
        let mut instances = BTreeSet::new();
        for (index, node) in self.nodes.iter().enumerate() {
            validate_key(&node.key)?;
            if indices.insert(node.key.as_str(), index).is_some() {
                return Err(Fault::invalid("duplicate tree node key"));
            }
            match (&node.agent_id, &node.agent_instance_id) {
                (Some(id), None) if !id.is_empty() => {}
                (None, Some(id)) if !id.is_empty() && instances.insert(id) => {}
                _ => {
                    return Err(Fault::invalid(
                        "each node must name one configured agent or a unique retained member",
                    ));
                }
            }
        }
        let mut graph = vec![BTreeSet::new(); self.nodes.len()];
        let index = |key: &str| {
            indices
                .get(key)
                .copied()
                .ok_or_else(|| Fault::invalid(format!("unknown tree node {key}")))
        };
        match (self.adjacency, self.matrix) {
            (Some(adjacency), None) if adjacency.len() == graph.len() => {
                for (key, neighbors) in adjacency {
                    let from = index(&key)?;
                    for neighbor in neighbors {
                        let to = index(&neighbor)?;
                        if to == from || !graph[from].insert(to) {
                            return Err(Fault::invalid(
                                "tree edges cannot repeat or join a node to itself",
                            ));
                        }
                    }
                }
            }
            (None, Some(matrix)) if matrix.len() == graph.len() => {
                for (from, row) in matrix.into_iter().enumerate() {
                    if row.len() != graph.len() {
                        return Err(Fault::invalid("tree matrix must be square"));
                    }
                    for (to, edge) in row.into_iter().enumerate() {
                        match edge {
                            0 => {}
                            1 if from != to => {
                                graph[from].insert(to);
                            }
                            _ => {
                                return Err(Fault::invalid(
                                    "tree matrix must be binary with a zero diagonal",
                                ));
                            }
                        }
                    }
                }
            }
            _ => {
                return Err(Fault::invalid(
                    "supply one adjacency list or matrix covering all nodes",
                ));
            }
        }
        for (from, neighbors) in graph.iter().enumerate() {
            if neighbors.iter().any(|&to| !graph[to].contains(&from)) {
                return Err(Fault::invalid("tree edges must be symmetric"));
            }
        }
        let mut visited = vec![false; graph.len()];
        let mut parents = vec![None; graph.len()];
        let mut todo = VecDeque::new();
        for root in &self.roots {
            let next = index(root)?;
            if std::mem::replace(&mut visited[next], true) {
                return Err(Fault::invalid("tree roots must be distinct"));
            }
            todo.push_back(next);
        }
        while let Some(from) = todo.pop_front() {
            for &to in &graph[from] {
                if parents[from] == Some(to) {
                    continue;
                }
                if std::mem::replace(&mut visited[to], true) {
                    return Err(Fault::invalid(
                        "tree has a cycle or multiple roots in one component",
                    ));
                }
                parents[to] = Some(from);
                todo.push_back(to);
            }
        }
        if visited.iter().any(|seen| !seen) {
            return Err(Fault::invalid("every tree component needs a declared root"));
        }
        let result_member = self.result_member_key.as_deref().map(index).transpose()?;
        Ok(TreePlan {
            nodes: self.nodes,
            parents,
            result_member,
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeNodePatch {
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_id: Option<Option<String>>,
    pub name: Option<String>,
    pub responsibility: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub subtree_name: Option<Option<String>>,
}

fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TreeNodeInput {
    pub agent_id: String,
    pub parent_id: Option<String>,
    pub name: Option<String>,
    pub responsibility: Option<String>,
    pub subtree_name: Option<String>,
}

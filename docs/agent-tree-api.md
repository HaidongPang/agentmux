# Agent tree management API

A Work owns at most one live Agent tree, addressed at `/api/works/{workId}/tree`. Each real node is a running or dormant member of that Work. A tree may have one member, a branch of any depth or several top-level branches. The Work acts as a virtual root for display. Its identifier is sufficient to find its tree from any client. [Work results and closure](architecture.md#work-results-and-closure)

## Resources and operations

Use `T` for `/api/works/{workId}/tree`, `N` for `T/nodes/{agentInstanceId}`, and `W` and `ID` for their CLI arguments. All CLI commands below begin with `agentmux tree`. The MCP tools invoke the same management operations. The daemon serves these routes.

| Intent | REST | CLI | MCP tool |
| --- | --- | --- | --- |
| Read the whole topology | `GET T` | `get W` | `agentmux_get_tree` |
| Instantiate a tree | `PUT T` with `If-None-Match: *` | `create W --spec FILE` | `agentmux_create_tree` |
| Replace the complete topology atomically | `PUT T` with `If-Match` | `replace W --spec FILE` | `agentmux_replace_tree` |
| Remove the live tree | `DELETE T` | `delete W` | `agentmux_delete_tree` |
| Discover members and responsibilities | `GET T/nodes` | `node list W` | `agentmux_list_tree_nodes` |
| Add a member | `POST T/nodes` | `node create W --agent AGENT [--parent ID]` | `agentmux_create_tree_node` |
| Read one member | `GET N` | `node get W ID` | `agentmux_get_tree_node` |
| Rename a node or its group, edit its responsibility, or move its branch | `PATCH N` | `node update W ID` with `--name`, `--subtree-name`, `--responsibility`, `--parent` or `--root` | `agentmux_update_tree_node` |
| Remove one leaf | `DELETE N` | `node delete W ID` | `agentmux_delete_tree_node` |
| Read the branch rooted at this member | `GET N/subtree` | `subtree get W ID` | `agentmux_get_subtree` |
| Remove the root and its descendants together | `DELETE N/subtree` | `subtree delete W ID` | `agentmux_delete_subtree` |

List Work IDs and their `treeHref` links with `GET /api/projects/{projectId}/works`. Start a Work at `POST /api/works` with an inline `tree` or a single `agentId`. The two fields are mutually exclusive. Omitting both leaves the Work ready for a later `PUT T`. A subscription uses the same tree constructor.

## Create and read a tree

For PR #42, start with a review lead, an API reviewer, a test reviewer and an SDK specialist. This is a valid body for `PUT /api/works/w42/tree` on a Work with no live tree.

```json
{
  "nodes": [
    {"key": "review", "agentId": "reviewer", "subtreeName": "PR review"},
    {"key": "api", "agentId": "api-reviewer", "subtreeName": "API review"},
    {"key": "test", "agentId": "test-reviewer"},
    {"key": "sdk", "agentId": "sdk-reviewer"}
  ],
  "roots": ["review"],
  "resultMemberKey": "review",
  "adjacency": {
    "review": ["api", "test"],
    "api": ["review", "sdk"],
    "test": ["review"],
    "sdk": ["api"]
  }
}
```

For the same node order, the equivalent `matrix` is `[[0,1,1,0],[1,0,0,1],[1,0,0,0],[0,1,0,0]]`. Supply exactly one of `adjacency` and `matrix`. Both describe undirected edges. The daemon validates unique keys, symmetric edges, distinct known neighbors, no self-loops, and one declared root per acyclic connected component. A matrix is square, binary and has a zero diagonal. A single-node tree uses one root and an empty neighbor list for that key. Validation covers the entire request before any member or backend session is created.

The CLI reads a TreeSpec on its host. A subscription reads its configured file on the daemon host when it first needs a tree. REST and MCP accept the expanded structure. The daemon stores effective member settings, member IDs, names and topology. New members inherit omitted display fields from their configured agent. File paths, source document identities and request-local node keys have no role in recovery. Keys are returned in the write receipt to match the caller's input to newly allocated IDs. On creation, an optional `resultMemberKey` records a designated member in the Work snapshot. In the example this is the review lead. The designated member can publish a result or close the Work using its connected membership.

`GET T` returns a consistent snapshot with `workId`, `treeRevision` and `nodes`. Each node exposes `agentInstanceId`, its configured project `agentId`, `parentId`, `name`, `responsibility`, optional `subtreeName` and the bound `sessionId`. A null parent marks a top-level member. The designated roots orient the undirected tree for display and edits. A named subtree is identified by its root member's immutable instance ID, so renaming or moving that group keeps its leader. `GET T/nodes` gives a flat directory with the same member IDs and references to any registered tasks. A client can refresh the directory with its last ETag in `If-None-Match`. A newly added member appears with its assigned ID and responsibility as soon as the addition commits. An unchanged view returns `304`. Address an Entry to one or more of those IDs with `POST /api/works/{workId}/entries`.

## Move, replace and remove

Suppose the create receipt maps the four keys to `ai_review`, `ai_api`, `ai_test` and `ai_sdk`. To have the test reviewer coordinate API verification, read the API node and send this body to `PATCH /api/works/w42/tree/nodes/ai_api` with the observed validator.

```json
{"parentId": "ai_test"}
```

```text
Before                      After
review                      review
├── api                     └── test
│   └── sdk                     └── api
└── test                            └── sdk
```

The SDK specialist follows its parent. Both members retain their IDs, sessions and pending deliveries. A null `parentId` promotes the branch to the top level. Omitting `parentId` preserves its position. A self-parent, a move under a descendant or a parent from another Work fails atomically. An authorized caller can still address either member by its instance ID.

**Whole-tree replacement.** Give each input node a unique key within the request. Reference each retained member by `agentInstanceId` and each new member by its configured `agentId`. A retained member keeps its session, identity and any omitted metadata. A referenced instance must already belong to this live tree. A replacement preserves an existing result member by instance ID while it remains in the tree. Supplying the creation-only `resultMemberKey` on replacement returns `400`. Names and input keys never match or revive members. Replacing a tree using exclusively project agent IDs creates an entirely new roster. Members omitted from the submitted topology are retired under the same rules as subtree removal. A successful PUT returns the resulting snapshot and the key-to-instance-ID map.

**Removal.** Deleting a node that still has children returns `409`. A caller can instead move those children or explicitly delete the subtree. Removing the last member or deleting the whole tree leaves the Work, its result and its audit history in place. A read of the absent live tree returns `404`. A later creation in an active Work allocates fresh member IDs. A Work without a tree can be inspected or closed. An input requiring member delivery needs a current recipient.

A retired member is removed from the live directory. New Entries addressed to its ID fail validation. The daemon cancels its unclaimed Work deliveries in the retirement transaction. Already claimed deliveries, session history and approvals remain readable. Retirement does not stop the backend. Its process still counts toward managed workspace cleanup. [Session behavior](session-contract.md)

## Concurrent clients and authority

- Authenticated management callers read and edit the tree under the daemon's existing authorization rules.
- Tree reads return a strong ETag for the selected resource. Each structural or directory-metadata change increments a Work-local `treeRevision` exactly once, including a batch replace or prune. The counter survives deleting and recreating a tree. Every topology view invalidates its earlier validator when this revision advances. Session output and new Work Entries do not advance it. The daemon also advances the revision when a managed workspace assigns sessions to its directory entries.
- Use the ETag from the GET of the target URI as `If-Match` for an existing resource. To add a member use the validator from `GET T/nodes`. First creation uses `If-None-Match: *`. CLI and MCP can pin `--if-revision` or `expectedTreeRevision`. The frontend checks that revision when obtaining the target validator. A stale condition returns `412`, and a missing condition returns `428`. Structural changes in a closed Work return `409`. Its retained topology stays readable.
- All mutations carry `Idempotency-Key` (the client contract's `requestKey`) and the negotiated daemon version header. After authentication, an identical retry by the same caller with a stored receipt returns the committed response before testing the old write condition. Reusing a key with different intent returns `409`. Serialize tree changes, closure, mailbox admission and claims at commit. Commit the tree update, its audit record and any affected delivery state together.

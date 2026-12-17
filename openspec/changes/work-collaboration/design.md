## Member communication

The daemon gives each connected Work member a short-lived credential scoped to its Work, member ID and live connection. ACP session setup supplies an AgentMux MCP server over stdio using the same executable and the daemon's local Unix socket. The relay publishes only authorized operations. SQLite rechecks scope at message admission and result writes. A disconnected, retired or closed membership cannot authorize new calls.

Store a message and its receipt with the authenticated sender and explicit recipient. Reuse the durable session submission path for delivery. The recipient or sender can read the message and its delivery evidence. A project caller can inspect the Work's mailbox. Retries by the same sender replay the same message record. Apply the existing Work closure and retirement rules to unclaimed deliveries.

## Work results

Expose the result in the Work snapshot and publish through PATCH on that Work. New input, tree editing, publication and closure advance the Work revision. A result records the author, time and latest Work input Entry at the observed revision. Internal message deliveries use the same queue and do not become the result's reviewed round. Later input preserves the last result. Verify write authorization, then reconcile the idempotency key before testing a stale validator. Preserve the conclusion on closure.

## REST and SDK

Keep transport-independent action types separate from HTTP route and client types. Register Axum routes against the same descriptions used by the utoipa-axum exporter. Export the document from a small tool that does not build the daemon or its SDK. Generate the Rust client from this document with the pinned OpenAPI Generator. The remote frontend uses the generated client with the existing Unix and network transports. It validates the server version before decoding a response body. Publish the contract from the daemon and provide a reproducible artifact check.

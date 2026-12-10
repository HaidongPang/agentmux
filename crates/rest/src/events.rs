use super::failure;
use agentmux_core::Fault;
use agentmux_core::{
    api::SessionEventsQuery,
    management::{Endpoint, StreamEvent},
};
use axum::response::{
    IntoResponse, Response,
    sse::{Event, KeepAlive, Sse},
};
use futures_util::StreamExt;

pub(super) async fn serve(endpoint: Endpoint, query: SessionEventsQuery) -> Response {
    let stream = match endpoint.follow_events(query).await {
        Ok(stream) => stream,
        Err(error) => return failure(error),
    };
    Sse::new(stream.map(|update| {
        let frame = match update? {
            StreamEvent::Committed { event, cursor } => Event::default()
                .event(&event.kind)
                .id(serde_json::to_string(&cursor).expect("serializable cursor"))
                .json_data(&event)
                .expect("serializable event"),
            StreamEvent::CursorReset => Event::default()
                .event("cursor_reset")
                .data("refresh snapshot"),
        };
        Ok::<_, Fault>(frame)
    }))
    .keep_alive(KeepAlive::default())
    .into_response()
}

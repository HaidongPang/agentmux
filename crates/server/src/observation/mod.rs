use agentmux_core::persistence::StateStore;
use agentmux_core::{
    Identity, Position, Result,
    api::SessionEventsQuery,
    management::{EventStream, StreamEvent},
};

pub(super) async fn follow(
    store: StateStore,
    who: Identity,
    query: SessionEventsQuery,
) -> Result<EventStream> {
    let start = query.position();
    let session = query.session_id;
    let mut changed = store.subscribe();
    let limit = query.limit.unwrap_or(64);
    let mut page = store.events(session.clone(), start, limit).await?;
    let stream = async_stream::stream! {
        loop {
            if let Some(device) = &who.credential_id
                && !store.device_active(device.clone()).await.unwrap_or(false) {
                break;
            }
            let count = page.events.len();
            let replaced = page.events.last().is_some_and(|event| event.kind == "view_replaced");
            for event in page.events {
                let mut cursor = page.next_cursor.clone();
                cursor.seq = event.seq;
                yield Ok(StreamEvent::Committed { event: Box::new(event), cursor });
            }
            if replaced || (count < usize::from(limit) && changed.changed().await.is_err()) {
                break;
            }
            page = match store.events(session.clone(), Position::Cursor(page.next_cursor), limit).await {
                Ok(next) => next,
                Err(_) => {
                    yield Ok(StreamEvent::CursorReset);
                    break;
                }
            };
        }
    };
    Ok(Box::pin(stream))
}

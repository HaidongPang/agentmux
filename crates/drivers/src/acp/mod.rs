//! Version-negotiated ACP over private stdio.
mod backend;
mod connection;
mod transport;

use agent_client_protocol::{
    Agent, Channel, Client, ConnectTo, Error, RawJsonRpcMessage, TransportFrame,
};
use agentmux_core::{
    Fault, Launch, Result,
    driver::{AgentConnector, Connected, Incoming, Reply, RequestError},
};
use async_trait::async_trait;
use connection::AcpConnection;
use futures::{StreamExt, channel::mpsc::UnboundedSender};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use transport::{Process, Writes};

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Reply>>>>;

#[derive(Clone)]
struct Peer(Arc<Connection>);
struct Connection {
    tx: UnboundedSender<TransportFrame>,
    pending: Pending,
    next: AtomicI64,
    writes: Writes,
    stop: CancellationToken,
    ended: CancellationToken,
    children: watch::Receiver<usize>,
}
impl Peer {
    fn next_id(&self) -> i64 {
        self.0.next.fetch_add(1, Ordering::Relaxed)
    }
    fn send(&self, frame: &Value) -> Result<()> {
        let message: RawJsonRpcMessage =
            serde_json::from_value(frame.clone()).map_err(|e| Fault::invalid(e.to_string()))?;
        self.0
            .tx
            .unbounded_send(TransportFrame::Single(message))
            .map_err(|_| Fault::unavailable("ACP connection closed"))
    }
    async fn request(&self, id: i64, method: &str, params: Value) -> Reply {
        let (tx, rx) = oneshot::channel();
        self.0.pending.lock().unwrap().insert(id, tx);
        if self
            .send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .is_err()
        {
            self.0.pending.lock().unwrap().remove(&id);
            return Err(RequestError::Lost);
        }
        tokio::select! { r=rx=>r.unwrap_or(Err(RequestError::Lost)), _=self.0.ended.cancelled()=>Err(RequestError::Lost) }
    }
    async fn confirmed(&self, frame: Value) -> Result<()> {
        let wait = self.0.writes.expect(&frame);
        self.send(&frame)?;
        tokio::select! { r=wait=>r.map_err(|_|Fault::unavailable("ACP write was not confirmed")), _=self.0.ended.cancelled()=>Err(Fault::unavailable("ACP connection closed")) }
    }
    async fn cancel(&self, session: &str) -> Result<()> {
        self.confirmed(
            json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}}),
        )
        .await
    }
    async fn answer(&self, id: Value, answer: std::result::Result<Value, Value>) -> Result<()> {
        let frame = match answer {
            Ok(v) => json!({"jsonrpc":"2.0","id":id,"result":v}),
            Err(e) => json!({"jsonrpc":"2.0","id":id,"error":e}),
        };
        self.confirmed(frame).await
    }
    async fn stop(&self) {
        self.0.stop.cancel();
        self.0.ended.cancelled().await;
        let mut children = self.0.children.clone();
        let _ = children.wait_for(|n| *n == 0).await;
    }
}
type Ready = Arc<Mutex<Option<oneshot::Sender<Connected>>>>;
#[derive(Clone)]
struct Side {
    version: u8,
    ready: Ready,
    writes: Writes,
    stop: CancellationToken,
    ended: CancellationToken,
    children: watch::Receiver<usize>,
}
impl ConnectTo<Agent> for Side {
    async fn connect_to(self, agent: impl ConnectTo<Client>) -> std::result::Result<(), Error> {
        let (channel, driver) = ConnectTo::<Client>::into_channel_and_future(agent);
        let drive = async move {
            match driver {
                Some(driver) => driver.await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {out=self.run(channel)=>out,out=drive=>out}
    }
}
impl Side {
    async fn run(self, mut channel: Channel) -> std::result::Result<(), Error> {
        let info = json!({"name":"agentmux","version":env!("CARGO_PKG_VERSION")});
        let caps = json!({"elicitation":{"form":{},"url":{}}});
        let hello = if self.version == 2 {
            json!({"protocolVersion":2,"info":info,"capabilities":caps})
        } else {
            json!({"protocolVersion":1,"clientInfo":info,"clientCapabilities":{}})
        };
        let request = serde_json::from_value(
            json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":hello}),
        )
        .map_err(Error::into_internal_error)?;
        channel
            .tx
            .unbounded_send(TransportFrame::Single(request))
            .map_err(Error::into_internal_error)?;
        let Some(TransportFrame::Single(frame)) = channel.rx.next().await else {
            return Err(Error::internal_error().data("ACP initialization ended"));
        };
        let frame = serde_json::to_value(frame).map_err(Error::into_internal_error)?;
        let info = frame
            .get("result")
            .filter(|r| r["protocolVersion"] == self.version)
            .cloned()
            .ok_or_else(|| {
                Error::internal_error().data("unexpected ACP initialization response")
            })?;
        if self.version == 2 && !info["capabilities"]["session"].is_object() {
            return Err(Error::internal_error().data("agent did not advertise session capability"));
        }
        let pending = Pending::default();
        let peer = Peer(Arc::new(Connection {
            tx: channel.tx,
            pending: pending.clone(),
            next: AtomicI64::new(1),
            writes: self.writes,
            stop: self.stop,
            ended: self.ended,
            children: self.children,
        }));
        let connection = Arc::new(AcpConnection {
            protocol: backend::negotiated(self.version, info),
            peer,
        });
        let backend = Arc::downgrade(&connection);
        let (events, rx) = mpsc::channel(64);
        if let Some(ready) = self.ready.lock().unwrap().take() {
            ready
                .send(Connected {
                    backend: connection,
                    events: rx,
                })
                .map_err(|_| {
                    Error::internal_error().data("daemon stopped during ACP initialization")
                })?;
        } else {
            return Err(Error::internal_error().data("ACP connection was already initialized"));
        }
        while let Some(frame) = channel.rx.next().await {
            let TransportFrame::Single(frame) = frame else {
                return Err(Error::invalid_request().data("invalid ACP frame"));
            };
            let frame = serde_json::to_value(frame).map_err(Error::into_internal_error)?;
            if frame.get("method").is_some() {
                let Some(connection) = backend.upgrade() else {
                    break;
                };
                let event = match connection.event(frame).await {
                    Ok(None) => continue,
                    Ok(Some(event)) => Ok(event),
                    Err(error) => Err(error),
                };
                drop(connection);
                let (committed, done) = oneshot::channel();
                if events.send(Incoming { event, committed }).await.is_err() || done.await.is_err()
                {
                    break;
                }
            } else if let Some(id) = frame["id"].as_i64()
                && let Some(wait) = pending.lock().unwrap().remove(&id)
            {
                let result = match frame.get("error") {
                    Some(e) => Err(RequestError::Rejected(e.clone())),
                    None => Ok(frame["result"].clone()),
                };
                let _ = wait.send(result);
            }
        }
        Ok(())
    }
}
async fn connect(launch: Launch, secrets: BTreeMap<String, String>) -> Result<Connected> {
    let (tx, rx) = oneshot::channel();
    let ready = Arc::new(Mutex::new(Some(tx)));
    let writes = Writes::default();
    let stop = CancellationToken::new();
    let ended = CancellationToken::new();
    let (children, watch) = watch::channel(0);
    let physical = Process {
        launch: Arc::new(launch),
        secrets: Arc::new(secrets),
        writes: writes.clone(),
        children,
    };
    let v1 = Side {
        version: 1,
        ready: ready.clone(),
        writes: writes.clone(),
        stop: stop.clone(),
        ended: ended.clone(),
        children: watch,
    };
    let v2 = Side {
        version: 2,
        ..v1.clone()
    };
    let abort = stop.clone();
    let finished = ended.clone();
    let mut running = v1.children.clone();
    let (failure, reason) = oneshot::channel();
    tokio::spawn(async move {
        let connector = Client
            .protocol_connector()
            .with_v1(move || v1.clone())
            .with_v2(move || v2.clone());
        let result = tokio::select! {
            result = connector.connect_to(move || physical.clone()) => result,
            _ = abort.cancelled() => Ok(()),
        };
        writes.clear();
        ended.cancel();
        let _ = failure.send(
            result
                .err()
                .map(|e| e.to_string())
                .unwrap_or_else(|| "ACP disconnected".into()),
        );
        drop(ready);
    });
    let result = tokio::select! {
        r=rx=>r.map_err(|_|Fault::unavailable("ACP initialization interrupted")),
        r=reason=>Err(Fault::unavailable(r.unwrap_or_else(|_|"ACP initialization failed".into()))),
        _=tokio::time::sleep(Duration::from_secs(30))=>Err(Fault::unavailable("ACP initialization timed out"))
    };
    if result.is_err() {
        // A failed attempt is reported only after every process it started has exited.
        stop.cancel();
        finished.cancelled().await;
        let _ = running.wait_for(|n| *n == 0).await;
    }
    result
}

/// Before negotiation, accept a Work input supported by either session backend.
fn validate_work_prompt(key: &str, content: &[Value]) -> Result<()> {
    use agent_client_protocol_schema::{v1, v2};
    let native = json!({"sessionId":"work","prompt":content,"idempotencyKey":key});
    let legacy = json!({"sessionId":"work","prompt":content});
    backend::validate::<v2::PromptRequest>(&native)
        .or_else(|error| backend::validate::<v1::PromptRequest>(&legacy).map_err(|_| error))
}

/// Launches ACP agents and selects a session protocol during initialization.
pub struct AcpConnector;

#[async_trait]
impl AgentConnector for AcpConnector {
    fn validate_work_input(&self, key: &str, content: &[Value]) -> Result<()> {
        validate_work_prompt(key, content)
    }

    async fn connect(
        &self,
        launch: Launch,
        secrets: BTreeMap<String, String>,
    ) -> Result<Connected> {
        connect(launch, secrets).await
    }
}

mod callbacks;
mod dispatch;
use crate::{contract::CreateSessionSubmissionInput, member::MemberTools};
use agentmux_core::{
    Fault, Result,
    driver::{
        AgentBackend, AgentConnector, Connected, Incoming, InputDelivery, PreparedCall, Reply,
        RequestError, StdioServer,
    },
    id,
    persistence::{MemberGrant, Session, StateStore},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex as StdMutex, Weak},
};
use tokio::sync::{Mutex, OwnedMutexGuard, RwLock};

#[derive(Clone)]
pub struct Backends(Arc<Runtime>);
struct Runtime {
    store: StateStore,
    connector: Arc<dyn AgentConnector>,
    resolve_secret: fn(&str) -> Result<String>,
    live: RwLock<HashMap<String, Arc<Live>>>,
    gates: StdMutex<HashMap<String, Weak<Mutex<()>>>>,
    callbacks: Mutex<HashMap<String, callbacks::Callback>>,
    member_tools: Option<MemberTools>,
}
struct Binding {
    native: Option<String>,
    early: Vec<(String, Value)>,
}
struct Live {
    session: String,
    conn: String,
    backend: Arc<dyn AgentBackend>,
    member_tools: tokio::sync::OnceCell<Option<StdioServer>>,
    binding: Mutex<Binding>,
    control: Mutex<()>,
}
struct Exchange<T> {
    attempt: String,
    reply: Reply<T>,
}
impl Backends {
    pub(crate) fn new(
        store: StateStore,
        connector: Arc<dyn AgentConnector>,
        resolve_secret: fn(&str) -> Result<String>,
        member_tools: Option<MemberTools>,
    ) -> Self {
        Self(Arc::new(Runtime {
            store,
            connector,
            resolve_secret,
            live: Default::default(),
            gates: Default::default(),
            callbacks: Default::default(),
            member_tools,
        }))
    }
    pub(crate) fn validate_work_input(&self, key: &str, content: &[Value]) -> Result<()> {
        self.0.connector.validate_work_input(key, content)
    }

    fn gate(&self, id: &str) -> Arc<Mutex<()>> {
        let mut gates = self.0.gates.lock().unwrap();
        gates.retain(|_, v| v.strong_count() > 0);
        if let Some(lock) = gates.get(id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        gates.insert(id.to_owned(), Arc::downgrade(&lock));
        lock
    }
    /// Keep a session from opening or resuming while its workspace is inspected.
    /// A busy gate means the session is doing exactly that.
    pub fn try_hold(&self, session: &str) -> Option<OwnedMutexGuard<()>> {
        self.gate(session).try_lock_owned().ok()
    }
    pub async fn is_live(&self, session: &str) -> bool {
        self.0.live.read().await.contains_key(session)
    }
    async fn live(&self, s: &str) -> Result<Arc<Live>> {
        self.0
            .live
            .read()
            .await
            .get(s)
            .cloned()
            .ok_or_else(|| Fault::conflict("session is disconnected; resume the original session"))
    }
    pub async fn recover(&self) -> Result<()> {
        for op in self.0.store.registered(None).await? {
            let s = op["session"].as_str().unwrap().to_owned();
            let id = op["id"].as_str().unwrap().to_owned();
            match op["kind"].as_str() {
                Some("open") => self.open(s, id),
                Some("close" | "cancel") => {
                    self.0
                        .store
                        .finish(
                            id,
                            "cancelled_before_send",
                            json!({"reason":"control target no longer connected"}),
                        )
                        .await?
                }
                _ => {}
            }
        }
        Ok(())
    }
    pub fn open(&self, s: String, op: String) {
        let this = self.clone();
        tokio::spawn(async move {
            let gate = this.gate(&s);
            let _guard = gate.lock().await;
            if let Err(error) = this.open_inner(&s, &op).await {
                let status = this.0.store.operation(op.clone()).await.ok();
                let phase = if status
                    .as_ref()
                    .is_some_and(|o| o["status"] == "dispatching" || o["status"] == "unknown")
                {
                    "unknown"
                } else {
                    "rejected"
                };
                let _ = this
                    .0
                    .store
                    .fail_open(s, op, phase, error.to_string())
                    .await;
            }
        });
    }
    async fn connect(&self, s: &Session) -> Result<Arc<Live>> {
        self.0.store.authorize_launch(s.launch.clone()).await?;
        let secrets = s
            .launch
            .profile
            .secret_refs
            .iter()
            .map(|(name, reference)| Ok((name.clone(), (self.0.resolve_secret)(reference)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        // A Work's workspace counts as used before any process can start in it.
        self.0.store.launching(s.id.clone()).await?;
        let Connected {
            backend,
            mut events,
        } = match self.0.connector.connect(s.launch.clone(), secrets).await {
            Ok(connected) => connected,
            Err(error) => {
                // A failed attempt returns after its processes have exited.
                self.0.store.released(s.id.clone()).await.ok();
                return Err(error);
            }
        };
        let live = Arc::new(Live {
            session: s.id.clone(),
            conn: id(),
            backend,
            member_tools: Default::default(),
            binding: Mutex::new(Binding {
                native: s.backend.clone(),
                early: vec![],
            }),
            control: Default::default(),
        });
        if let Err(e) = self
            .0
            .store
            .attach(
                s.id.clone(),
                live.conn.clone(),
                live.backend.protocol_version(),
                live.backend.initialized().clone(),
            )
            .await
        {
            live.backend.stop().await;
            self.0.store.released(s.id.clone()).await.ok();
            return Err(e);
        }
        self.0.live.write().await.insert(s.id.clone(), live.clone());
        let this = self.clone();
        let l = live.clone();
        tokio::spawn(async move {
            while let Some(Incoming { event, committed }) = events.recv().await {
                let result = match event {
                    Ok(event) => this.incoming(&l, event).await,
                    Err(error) => Err(error),
                };
                if let Err(e) = result {
                    tracing::warn!(session=%l.session,connection=%l.conn,kind=?e.kind,"ACP event rejected");
                    if e.kind == agentmux_core::ErrorKind::Internal {
                        break;
                    }
                }
                let _ = committed.send(());
            }
            // Wait for the process to exit. Only an observed exit releases a Work's workspace.
            l.backend.stop().await;
            this.0
                .store
                .disconnect(Some(l.conn.clone()), "ACP connection ended".into(), true)
                .await
                .ok();
            if let Some(tools) = &this.0.member_tools {
                tools.revoke(&l.conn);
            }
            this.0
                .callbacks
                .lock()
                .await
                .retain(|_, v| v.conn != l.conn);
            let mut map = this.0.live.write().await;
            if map.get(&l.session).is_some_and(|v| v.conn == l.conn) {
                map.remove(&l.session);
            }
        });
        Ok(live)
    }
    async fn member_server<'a>(&self, live: &'a Live) -> Result<Option<&'a StdioServer>> {
        let server = live
            .member_tools
            .get_or_try_init(|| async {
                let Some(tools) = &self.0.member_tools else {
                    return Ok(None);
                };
                if !live.backend.supports_stdio_mcp() {
                    return Ok(None);
                }
                self.0
                    .store
                    .member_for_session(live.session.clone(), live.conn.clone())
                    .await?
                    .map(|member| tools.server(member))
                    .transpose()
            })
            .await?;
        Ok(server.as_ref())
    }

    pub(crate) fn member_token(&self, token: &str) -> Result<MemberGrant> {
        self.0
            .member_tools
            .as_ref()
            .and_then(|tools| tools.get(token))
            .ok_or_else(|| {
                Fault::new(
                    agentmux_core::ErrorKind::Unauthorized,
                    "valid membership credential required",
                )
            })
    }

    async fn bind(&self, l: &Live, backend: &str) -> Result<()> {
        let mut b = l.binding.lock().await;
        if b.native.as_deref().is_some_and(|n| n != backend) {
            return Err(Fault::conflict("ACP returned a different session"));
        }
        b.native = Some(backend.into());
        for (id, update) in std::mem::take(&mut b.early) {
            if id == backend {
                self.0
                    .store
                    .observe(
                        l.session.clone(),
                        l.conn.clone(),
                        update,
                        l.backend.protocol_version(),
                    )
                    .await?;
            }
        }
        Ok(())
    }
    async fn exchange<T>(
        &self,
        l: &Live,
        op: Option<String>,
        call: PreparedCall<T>,
    ) -> Result<Exchange<T>> {
        let read_only_attempt = op.is_none();
        let attempt = self
            .0
            .store
            .claim(
                op,
                l.session.clone(),
                l.conn.clone(),
                call.method.to_owned(),
                Some(("number".into(), call.id.to_string())),
            )
            .await?;
        let reply = call.send().await;
        let phase = match &reply {
            Ok(_) => "replied",
            Err(RequestError::Rejected(_)) => "rejected",
            Err(RequestError::Lost) => "unknown",
        };
        if read_only_attempt {
            self.0
                .store
                .end_attempt(attempt.clone(), phase, None)
                .await?;
        }
        Ok(Exchange { attempt, reply })
    }
    async fn login(&self, l: &Live, method: Option<&str>) -> Result<()> {
        let Some(method) = method else { return Ok(()) };
        let request = l.backend.login(method)?;
        let reply = self.exchange(l, None, request).await?;
        match reply.reply {
            Ok(_) => Ok(()),
            Err(RequestError::Rejected(_)) => Err(Fault::unavailable("agent rejected login")),
            Err(RequestError::Lost) => Err(Fault::unavailable("agent disconnected during login")),
        }
    }
    async fn open_inner(&self, s: &str, op: &str) -> Result<()> {
        if self.0.store.operation(op.into()).await?["status"] != "registered" {
            return Ok(());
        }
        let session = self.0.store.session(s.into()).await?;
        let l = self.connect(&session).await?;
        let result = async {
            self.login(&l, session.launch.profile.auth_method.as_deref())
                .await?;
            let request = l
                .backend
                .open(&session.launch.directory, self.member_server(&l).await?);
            let exchange = self.exchange(&l, Some(op.into()), request).await?;
            let value = match exchange.reply {
                Ok(v) => v,
                Err(RequestError::Rejected(e)) => {
                    self.0
                        .store
                        .settle_operation(
                            op.into(),
                            exchange.attempt,
                            "rejected",
                            "rejected",
                            json!({"reason":e["message"]}),
                        )
                        .await?;
                    return Err(Fault::invalid("agent rejected session/new"));
                }
                Err(RequestError::Lost) => {
                    return Err(Fault::unavailable("lost session/new reply"));
                }
            };
            let native = value.ok_or_else(|| Fault::unavailable("missing backend session ID"))?;
            self.bind(&l, &native).await?;
            // A Work's first input was registered before the backend was known. Check it
            // against this backend now, as `submission create` does before it registers.
            if session.launch.workspace.is_some() {
                self.refuse_unsupported(s).await?;
            }
            self.0
                .store
                .activate(
                    s.into(),
                    l.conn.clone(),
                    native,
                    l.backend.protocol_version(),
                    Some((op.into(), exchange.attempt)),
                )
                .await
        }
        .await;
        if result.is_err() {
            l.backend.stop().await;
            return result;
        }
        // The open is settled. A Work registers its first input together with its
        // member, and that input now takes the normal submission path with its own outcome.
        let backend = l.binding.lock().await.native.clone();
        if session.launch.workspace.is_some()
            && let Some(backend) = backend
            && let Err(error) = self.dispatch_registered(&l, s, &backend).await
        {
            tracing::warn!(session=%s,error=%error,"registered input was not dispatched");
        }
        Ok(())
    }
    fn registered_input(s: &str, record: &Value) -> Result<CreateSessionSubmissionInput> {
        Ok(CreateSessionSubmissionInput {
            session_id: s.into(),
            request_key: record["key"].as_str().unwrap().into(),
            content: serde_json::from_value(record["input"]["content"].clone())
                .map_err(|e| Fault::internal(e.to_string()))?,
        })
    }
    /// Reject registered submissions that the connected backend cannot take.
    /// They keep their record and never reach the agent.
    async fn refuse_unsupported(&self, s: &str) -> Result<()> {
        for record in self.0.store.registered(Some(s.into())).await? {
            if record["kind"] == "send"
                && let Err(error) = self
                    .validate_input(&Self::registered_input(s, &record)?)
                    .await
            {
                self.0
                    .store
                    .finish(
                        record["id"].as_str().unwrap().into(),
                        "rejected",
                        json!({"reason":error.message}),
                    )
                    .await?;
            }
        }
        Ok(())
    }
    /// Hand every registered submission of an active session to its agent.
    async fn dispatch_registered(&self, l: &Arc<Live>, s: &str, backend: &str) -> Result<()> {
        for record in self.0.store.registered(Some(s.into())).await? {
            if record["kind"] == "send" {
                let input = Self::registered_input(s, &record)?;
                self.send(input, record["id"].as_str().unwrap().into())
                    .await?;
            }
        }
        if l.backend.input_delivery() == InputDelivery::Journal {
            self.journal_worker(l.clone(), backend.into());
        }
        Ok(())
    }
    pub async fn deliver_entry(&self, input: CreateSessionSubmissionInput, operation: String) {
        let Ok(session) = self.0.store.session(input.session_id.clone()).await else {
            return;
        };
        match session.lifecycle.as_str() {
            "active" => {
                let _ = self.send(input, operation).await;
            }
            "disconnected" if session.backend.is_some() => {
                // Resume also dispatches the registered submissions in the session.
                let _ = self.resume(input.session_id, false).await;
            }
            "disconnected" | "closed" | "closing" => {
                let _ = self
                    .0
                    .store
                    .reject_pending_delivery(
                        operation,
                        "member session cannot receive further input".into(),
                    )
                    .await;
            }
            _ => {} // Opening sessions dispatch after activation.
        }
    }

    pub async fn resume(&self, s: String, full: bool) -> Result<Value> {
        let gate = self.gate(&s);
        let _guard = gate.lock().await;
        let current = self.0.store.session(s.clone()).await?;
        if self.0.store.child_target(s.clone()).await?.is_some() {
            return Err(Fault::conflict("resume the root session"));
        }
        if current.lifecycle == "closed" || current.lifecycle == "closing" {
            return Err(Fault::conflict("session was closed"));
        }
        let backend = current
            .backend
            .as_deref()
            .ok_or_else(|| Fault::conflict("no confirmed backend session to resume"))?;
        let l = match self.live(&s).await {
            Ok(l) if !full => return self.0.store.snapshot(l.session.clone()).await,
            Ok(l) => l,
            Err(_) => self.connect(&current).await?,
        };
        let result = async {
            if current.connection.as_ref() != Some(&l.conn) {
                self.login(&l, current.launch.profile.auth_method.as_deref())
                    .await?;
            }
            let resume = l.backend.resume(
                backend,
                &current.launch.directory,
                self.member_server(&l).await?,
                full,
            )?;
            if resume.replaces_view {
                self.0.store.start_replay(s.clone(), l.conn.clone()).await?;
            }
            let deferral = l.backend.defer_restore_updates();
            let exchange = self.exchange(&l, None, resume.call).await;
            drop(deferral);
            let success = exchange?.reply.is_ok();
            if resume.replaces_view {
                self.0
                    .store
                    .end_replay(s.clone(), l.conn.clone(), success)
                    .await?;
            }
            if !success {
                return Err(Fault::conflict(
                    "agent did not restore the original context",
                ));
            }
            self.0
                .store
                .activate(
                    s.clone(),
                    l.conn.clone(),
                    backend.into(),
                    l.backend.protocol_version(),
                    None,
                )
                .await?;
            self.dispatch_registered(&l, &s, backend).await?;
            self.0.store.snapshot(s.clone()).await
        }
        .await;
        if result.is_err() && current.connection.as_ref() != Some(&l.conn) {
            l.backend.stop().await;
        }
        result
    }
    pub async fn stop_all(&self) {
        let live = self
            .0
            .live
            .read()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        futures_util::future::join_all(live.iter().map(|l| l.backend.stop())).await;
        // Every process has exited. Record it before the daemon leaves, because
        // the connection tasks may not run again.
        for l in live {
            self.0
                .store
                .disconnect(Some(l.conn.clone()), "ACP connection ended".into(), true)
                .await
                .ok();
        }
    }
}

use agent_client_protocol::{Agent, Client, ConnectTo, Error, Lines};
use agentmux_core::Launch;
use futures::{StreamExt, sink};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io,
    process::Stdio,
    sync::{Arc, Mutex},
};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    sync::{oneshot, watch},
};
use tokio_util::{
    codec::{FramedRead, LinesCodec},
    sync::CancellationToken,
};

type Waiters = HashMap<String, VecDeque<oneshot::Sender<()>>>;
#[derive(Clone, Default)]
pub(crate) struct Writes(Arc<Mutex<Waiters>>);

fn receipt_key(message: &Value) -> Option<String> {
    match (message.get("method"), message.get("id")) {
        (Some(method), None) => Some(format!("notification:{method}")),
        (None, Some(id)) => Some(format!("answer:{id}")),
        _ => None,
    }
}
impl Writes {
    pub fn expect(&self, frame: &Value) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        self.0
            .lock()
            .unwrap()
            .entry(receipt_key(frame).expect("answer or notification"))
            .or_default()
            .push_back(tx);
        rx
    }
    fn flushed(&self, wire: &str) {
        let Ok(frame) = serde_json::from_str::<Value>(wire) else {
            return;
        };
        let Some(key) = receipt_key(&frame) else {
            return;
        };
        let mut waiters = self.0.lock().unwrap();
        if let Some(queue) = waiters.get_mut(&key) {
            if let Some(tx) = queue.pop_front() {
                let _ = tx.send(());
            }
            if queue.is_empty() {
                waiters.remove(&key);
            }
        }
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// The SDK owns version selection and JSON-RPC framing. The physical transport
/// owns cwd, child lifetime and the distinction between queued and flushed.
#[derive(Clone)]
pub(crate) struct Process {
    pub launch: Arc<Launch>,
    pub secrets: Arc<BTreeMap<String, String>>,
    pub writes: Writes,
    pub children: watch::Sender<usize>,
}
impl ConnectTo<Client> for Process {
    async fn connect_to(self, client: impl ConnectTo<Agent>) -> Result<(), Error> {
        let mut command = Command::new(&self.launch.profile.executable);
        command.env_clear().process_group(0);
        for key in [
            "PATH",
            "HOME",
            "USER",
            "LOGNAME",
            "LANG",
            "LC_ALL",
            "TMPDIR",
            "TMP",
            "TEMP",
            "SHELL",
            "SystemRoot",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let canonical = self
            .launch
            .directory
            .canonicalize()
            .map_err(Error::into_internal_error)?;
        if canonical != self.launch.directory {
            return Err(Error::invalid_params().data("project directory changed"));
        }
        let mut child = command
            .args(&self.launch.profile.argv)
            .envs(&self.launch.profile.env)
            .envs(self.secrets.iter())
            .current_dir(&self.launch.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(Error::into_internal_error)?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let cancel = CancellationToken::new();
        let _guard = cancel.clone().drop_guard();
        let children = self.children;
        children.send_modify(|n| *n += 1);
        let group = child.id().expect("spawned process") as libc::pid_t;
        tokio::spawn(async move {
            tokio::select! {
                _=child.wait()=>{},
                _=cancel.cancelled()=>{
                    // The child is the leader of a new group owned by this connection.
                    unsafe { libc::killpg(group,libc::SIGKILL); }
                    let _=child.wait().await;
                }
            }
            children.send_modify(|n| *n -= 1);
        });
        let outgoing = sink::unfold(
            (stdin, self.writes),
            |(mut stdin, writes), line: String| async move {
                stdin.write_all(line.as_bytes()).await?;
                stdin.write_all(b"\n").await?;
                stdin.flush().await?;
                writes.flushed(&line);
                Ok::<_, io::Error>((stdin, writes))
            },
        );
        let incoming = FramedRead::new(stdout, LinesCodec::new_with_max_length(8 * 1024 * 1024))
            .map(|v| v.map_err(io::Error::other));
        ConnectTo::<Client>::connect_to(Lines::new(Box::pin(outgoing), Box::pin(incoming)), client)
            .await
    }
}

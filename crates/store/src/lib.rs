//! SQLite is owned by one writer thread. Network waits never cross a transaction.
mod catalog;
mod children;
mod closure;
mod collaboration;
mod compat;
mod credentials;
mod entries;
mod intake;
mod interactions;
mod messages;
mod migration;
mod observation;
mod payload;
mod projection;
mod recovery;
mod repository;
mod results;
mod sessions;
mod trees;
mod works;
pub use agentmux_core::persistence::{
    CleanupTarget, Dispatch, EntryRegistration, EntryRequest, MemberGrant, MemberOpen,
    MessageRegistration, NewMessage, NewWork, PendingEvent, PlannedSubscription, PublishResult,
    Queued, Registration, Session, TreeChange, TreeView, TreeWrite, WorkRegistration,
    WorkTreeRegistration, WorkTreeRequest,
};

use agentmux_core::{Fault, Result as DomainResult};
use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use rusqlite::{Connection, OpenFlags, Transaction};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Semaphore, oneshot, watch};

pub use migration::SCHEMA_VERSION;
type Job = Box<dyn FnOnce(&mut Connection, &Path) + Send>;
#[derive(Clone)]
pub struct Store(Arc<Database>);
struct Database {
    writer: Option<tokio::sync::mpsc::Sender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
    readers: Arc<Semaphore>,
    database: PathBuf,
    dir: PathBuf,
    changes: watch::Sender<u64>,
    _lock: Arc<File>,
}
pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn fault(error: anyhow::Error) -> Fault {
    error
        .downcast_ref::<Fault>()
        .cloned()
        .unwrap_or_else(|| Fault::internal(error.to_string()))
}
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let meta = fs::symlink_metadata(dir)?;
        // The user's config directory may have been created with the usual 0755 umask.
        // Only tighten the application's own directory and only if this user owns it.
        let uid = unsafe { libc::geteuid() };
        ensure!(
            meta.is_dir() && meta.uid() == uid,
            "data directory must be owned by the current user"
        );
        if meta.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        let private = |p: &Path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(p)
        };
        let lock = Arc::new(private(&dir.join("daemon.lock"))?);
        FileExt::try_lock_exclusive(&*lock).context("another daemon owns this data directory")?;
        let database = dir.join("agentmux.db");
        let file = private(&database)?;
        ensure!(
            file.metadata()?.is_file(),
            "management database must be a regular file"
        );
        let mut conn = Connection::open_with_flags(
            &database,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migration::upgrade(&mut conn).with_context(|| format!("open {}", database.display()))?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(dir.join("payloads"))?;
        let blobs = fs::symlink_metadata(dir.join("payloads"))?;
        ensure!(
            blobs.is_dir() && blobs.uid() == uid,
            "payloads must be an owner-controlled directory"
        );
        let (writer, mut receiver) = tokio::sync::mpsc::channel::<Job>(256);
        let owned_dir = dir.to_owned();
        let guard = lock.clone();
        let thread = std::thread::Builder::new()
            .name("agentmux-sqlite".into())
            .spawn(move || {
                let _guard = guard;
                while let Some(job) = receiver.blocking_recv() {
                    job(&mut conn, &owned_dir);
                }
            })?;
        let (changes, _) = watch::channel(0);
        Ok(Self(Arc::new(Database {
            writer: Some(writer),
            thread: Some(thread),
            readers: Arc::new(Semaphore::new(8)),
            database,
            dir: dir.to_owned(),
            changes,
            _lock: lock,
        })))
    }
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.0.changes.subscribe()
    }
    pub(crate) async fn write<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Transaction<'_>, &Path) -> Result<T> + Send + 'static,
    ) -> DomainResult<T> {
        let (tx, rx) = oneshot::channel();
        let changes = self.0.changes.clone();
        self.0
            .writer
            .as_ref()
            .expect("live writer")
            .send(Box::new(move |db, dir| {
                let result = (|| {
                    let txn = db.transaction()?;
                    let value = f(&txn, dir)?;
                    txn.commit()?;
                    changes.send_modify(|n| *n = n.wrapping_add(1));
                    Ok(value)
                })();
                let _ = tx.send(result);
            }))
            .await
            .map_err(|_| Fault::unavailable("database writer stopped"))?;
        rx.await
            .map_err(|_| Fault::unavailable("database writer stopped"))?
            .map_err(fault)
    }
    pub(crate) async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Transaction<'_>, &Path) -> Result<T> + Send + 'static,
    ) -> DomainResult<T> {
        let db = self.0.clone();
        let permit = db
            .readers
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Fault::unavailable("database closed"))?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut conn = Connection::open_with_flags(
                &db.database,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            conn.pragma_update(None, "foreign_keys", true)?;
            conn.busy_timeout(Duration::from_secs(5))?;
            let txn = conn.transaction()?;
            f(&txn, &db.dir)
        })
        .await
        .map_err(|e| Fault::internal(e.to_string()))?
        .map_err(fault)
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        self.writer.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

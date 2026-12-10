//! Bind a private Unix socket and remove only the socket we created.
use anyhow::{Result, ensure};
use std::{
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::net::{UnixListener, UnixStream};

pub(super) struct SocketFile {
    path: PathBuf,
    device: u64,
    inode: u64,
}
impl Drop for SocketFile {
    fn drop(&mut self) {
        if let Ok(m) = fs::symlink_metadata(&self.path)
            && (m.dev(), m.ino()) == (self.device, self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
pub(super) struct OwnerSocket(UnixListener);
impl axum::serve::Listener for OwnerSocket {
    type Io = UnixStream;
    type Addr = tokio::net::unix::SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.0.accept().await {
                Ok((stream, addr)) if stream.peer_cred().is_ok_and(|c| c.uid() == user_id()) => {
                    return (stream, addr);
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(error=%e,"socket accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}
fn user_id() -> u32 {
    // POSIX geteuid takes no pointers and has no preconditions.
    unsafe { libc::geteuid() }
}
pub(super) async fn bind(path: &Path) -> Result<(OwnerSocket, SocketFile)> {
    if let Ok(m) = fs::symlink_metadata(path) {
        ensure!(
            m.file_type().is_socket() && m.uid() == user_id(),
            "socket path already occupied by another file"
        );
        match UnixStream::connect(path).await {
            Ok(_) => anyhow::bail!("daemon socket already in use"),
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                let current = fs::symlink_metadata(path)?;
                ensure!(
                    (m.dev(), m.ino()) == (current.dev(), current.ino()),
                    "socket path changed"
                );
                fs::remove_file(path)?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    let listener = UnixListener::bind(path)?;
    let m = fs::symlink_metadata(path)?;
    let guard = SocketFile {
        path: path.into(),
        device: m.dev(),
        inode: m.ino(),
    };
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok((OwnerSocket(listener), guard))
}

#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixListener;
#[cfg(unix)]
use tokio::sync::Semaphore;

/// Serialize ownership of this pathname, including stale-socket recovery and
/// cleanup. Keep the companion file: unlinking a lock file allows different
/// starters to lock different inodes. A crash releases the OS lock.
#[cfg(unix)]
fn claim_endpoint(path: &Path) -> anyhow::Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(name)?;
    let meta = lock.metadata()?;
    // A companion planted by another account in a sticky directory is not a
    // stable claim: that account could unlink it while we still hold it open.
    // SAFETY: geteuid takes no arguments and has no failure mode.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        meta.is_file() && meta.uid() == uid && meta.nlink() == 1 && meta.mode() & 0o022 == 0,
        "socket lock must be an owner-controlled regular file"
    );
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => {
            anyhow::bail!("another server owns '{}'", path.display())
        }
        Err(std::fs::TryLockError::Error(err)) => Err(err.into()),
    }
}

/// Binds a socket at `path` that only its owner can use. It is bound inside a
/// fresh directory only the owner can enter, made owner-only (0600), and then
/// linked into place without replacing an existing path. Changing the process's
/// umask instead would race with every thread that creates files.
#[cfg(unix)]
fn bind_owner_only(path: &Path) -> anyhow::Result<std::os::unix::net::UnixListener> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // Short, as socket paths are limited to about a hundred bytes.
    let staging = parent.join(format!(".s{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&staging)?;
    let staged = staging.join("s");
    let bound = (|| -> anyhow::Result<std::os::unix::net::UnixListener> {
        let listener = std::os::unix::net::UnixListener::bind(&staged)?;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600))?;
        std::fs::hard_link(&staged, path)?;
        Ok(listener)
    })();
    let _ = std::fs::remove_file(&staged);
    let _ = std::fs::remove_dir(&staging);
    let listener = bound?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Removes a socket left by a server that is gone. A socket that still takes
/// connections belongs to a running server, which is left alone.
#[cfg(unix)]
fn remove_stale_socket(path: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::FileTypeExt;

    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            match std::os::unix::net::UnixStream::connect(path) {
                Ok(_) => anyhow::bail!(
                    "another server is listening on '{}'",
                    path.to_string_lossy()
                ),
                Err(err) if err.kind() == std::io::ErrorKind::ConnectionRefused => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(err) => return Err(err.into()),
            }
            std::fs::remove_file(path)?;
            Ok(())
        }
        Ok(_) => anyhow::bail!(
            "refusing to remove non-socket path '{}'",
            path.to_string_lossy()
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

#[cfg(unix)]
fn validate_socket_parent(path: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let metadata = std::fs::symlink_metadata(parent)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        anyhow::bail!(
            "socket parent '{}' must be a real directory",
            parent.to_string_lossy()
        );
    }

    let mode = metadata.permissions().mode();
    let group_or_world_writable = mode & 0o022 != 0;
    let sticky = mode & 0o1000 != 0;
    if group_or_world_writable && !sticky {
        anyhow::bail!(
            "socket parent '{}' is group/world-writable without the sticky bit",
            parent.to_string_lossy()
        );
    }

    Ok(())
}

use crate::jsonrpc::{self, Incoming, Response, RpcError};
use crate::router::Router;

const MAX_RPC_LINE_BYTES: usize = 8 * 1024 * 1024;
#[cfg(unix)]
const MAX_SOCKET_CONNECTIONS: usize = 64;
/// A socket connection that sends nothing for this long is closed, so idle
/// clients can't hold every connection slot. Clients reconnect.
#[cfg(unix)]
const SOCKET_IDLE: std::time::Duration = std::time::Duration::from_secs(300);
/// The longest wait after failed accepts (such as running out of file
/// descriptors), doubled from 10 ms on each one in a row.
#[cfg(unix)]
const MAX_ACCEPT_BACKOFF: std::time::Duration = std::time::Duration::from_secs(1);

enum LimitedLine {
    Line(String),
    TooLarge,
}

/// Answer one line of JSON-RPC input: one request or a batch. Notifications
/// run but get no answer; a line of nothing but notifications gets none.
fn handle_line(router: &Router, line: &str) -> Option<String> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let (items, is_batch) = match jsonrpc::parse_line(line) {
        Ok(parsed) => parsed,
        Err(error) => {
            return serde_json::to_string(&Response::error(serde_json::Value::Null, error)).ok()
        }
    };

    let mut responses = Vec::new();
    for item in items {
        let req = match item {
            Incoming::Request(req) => req,
            Incoming::Invalid { id, error } => {
                responses.push(Response::error(id, error));
                continue;
            }
        };
        // A panic in a method answers this request only.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            router.dispatch(&req.method, req.params)
        }))
        .unwrap_or_else(|_| Err(RpcError::internal_error("method panicked")));
        if let Some(id) = req.id {
            responses.push(match result {
                Ok(value) => Response::success(id, value),
                Err(error) => Response::error(id, error),
            });
        }
    }

    if responses.is_empty() {
        None
    } else if is_batch {
        serde_json::to_string(&responses).ok()
    } else {
        serde_json::to_string(&responses[0]).ok()
    }
}

async fn read_limited_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<LimitedLine>> {
    let mut line = Vec::new();

    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Ok(Some(LimitedLine::Line(
                String::from_utf8_lossy(&line).to_string(),
            )));
        }

        let take = available
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|pos| pos + 1)
            .unwrap_or(available.len());

        if line.len().saturating_add(take) > MAX_RPC_LINE_BYTES {
            reader.consume(take);
            return Ok(Some(LimitedLine::TooLarge));
        }

        line.extend_from_slice(&available[..take]);
        reader.consume(take);

        if line.ends_with(b"\n") {
            return Ok(Some(LimitedLine::Line(
                String::from_utf8_lossy(&line).to_string(),
            )));
        }
    }
}

async fn write_response<W: AsyncWrite + Unpin>(writer: &mut W, response: &str) -> bool {
    writer.write_all(response.as_bytes()).await.is_ok()
        && writer.write_all(b"\n").await.is_ok()
        && writer.flush().await.is_ok()
}

async fn write_error<W: AsyncWrite + Unpin>(writer: &mut W, error: RpcError) -> bool {
    let response =
        serde_json::to_string(&Response::error(serde_json::Value::Null, error)).unwrap_or_default();
    write_response(writer, &response).await
}

/// Answers each line in turn. Lines on one connection are handled in order,
/// so a client sees its own writes; the work runs on the blocking pool, so
/// slow calls (reindexing, extraction, the meaning model, hooks) don't hold
/// up the threads that accept and read other connections. `idle` closes a
/// connection that sends nothing for that long.
async fn serve_lines<R, W>(
    router: Arc<Router>,
    reader: R,
    mut writer: W,
    idle: Option<std::time::Duration>,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut reader = BufReader::new(reader);

    loop {
        let next = match idle {
            Some(limit) => {
                match tokio::time::timeout(limit, read_limited_line(&mut reader)).await {
                    Ok(next) => next,
                    Err(_) => break,
                }
            }
            None => read_limited_line(&mut reader).await,
        };
        match next {
            Ok(Some(LimitedLine::Line(line))) => {
                let router = Arc::clone(&router);
                let answer = tokio::task::spawn_blocking(move || handle_line(&router, &line)).await;
                let response = match answer {
                    Ok(response) => response,
                    // handle_line catches panics in methods; this is anything else.
                    Err(_) => Some(
                        serde_json::to_string(&Response::error(
                            serde_json::Value::Null,
                            RpcError::internal_error("request failed"),
                        ))
                        .unwrap_or_default(),
                    ),
                };
                if let Some(response) = response {
                    if !write_response(&mut writer, &response).await {
                        break;
                    }
                }
            }
            Ok(Some(LimitedLine::TooLarge)) => {
                let _ = write_error(
                    &mut writer,
                    RpcError::invalid_request_because(&format!(
                        "request line exceeds {} bytes",
                        MAX_RPC_LINE_BYTES
                    )),
                )
                .await;
                break;
            }
            Ok(None) | Err(_) => break,
        }
    }
}

/// Resolves when the server is told to stop: SIGINT (Ctrl-C) or SIGTERM.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Run the server on stdio (newline-delimited JSON over stdin/stdout), until
/// stdin ends or the server is told to stop.
pub async fn run_stdio(router: Arc<Router>) -> anyhow::Result<()> {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    tokio::select! {
        _ = serve_lines(router, stdin, stdout, None) => {}
        _ = shutdown_signal() => {}
    }
    Ok(())
}

/// The socket file this server bound, removed when the server stops, unless
/// something else has taken its place by then.
#[cfg(unix)]
struct SocketFile {
    path: PathBuf,
    id: (u64, u64),
}

#[cfg(unix)]
impl SocketFile {
    fn new(path: &Path) -> anyhow::Result<SocketFile> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path)?;
        Ok(SocketFile {
            path: path.to_path_buf(),
            id: (meta.dev(), meta.ino()),
        })
    }
}

#[cfg(unix)]
impl Drop for SocketFile {
    fn drop(&mut self) {
        use std::os::unix::fs::MetadataExt;
        if std::fs::symlink_metadata(&self.path).is_ok_and(|m| (m.dev(), m.ino()) == self.id) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Run the server on a Unix domain socket.
#[cfg(unix)]
pub async fn run_socket(router: Arc<Router>, socket_path: PathBuf) -> anyhow::Result<()> {
    validate_socket_parent(&socket_path)?;
    // Declared before SocketFile, so cleanup runs while ownership is still held.
    let _ownership = claim_endpoint(&socket_path)?;
    remove_stale_socket(&socket_path)?;

    let listener = UnixListener::from_std(bind_owner_only(&socket_path)?)?;
    let _socket_file = SocketFile::new(&socket_path)?;
    eprintln!(
        "parc-server listening on {} (mode 0600)",
        socket_path.to_string_lossy()
    );

    tokio::select! {
        _ = accept_loop(router, listener) => {}
        _ = shutdown_signal() => {}
    }
    eprintln!("parc-server: stopping");
    Ok(())
}

#[cfg(unix)]
async fn accept_loop(router: Arc<Router>, listener: UnixListener) {
    let connection_limit = Arc::new(Semaphore::new(MAX_SOCKET_CONNECTIONS));
    let mut backoff = std::time::Duration::ZERO;

    loop {
        match listener.accept().await {
            Ok((mut stream, _addr)) => {
                backoff = std::time::Duration::ZERO;
                let Ok(permit) = Arc::clone(&connection_limit).try_acquire_owned() else {
                    // Told off its own task, so a client that doesn't read
                    // can't stall the accept loop.
                    tokio::spawn(async move {
                        let refusal = write_error(
                            &mut stream,
                            RpcError::internal_error("too many concurrent socket connections"),
                        );
                        let _ =
                            tokio::time::timeout(std::time::Duration::from_secs(1), refusal).await;
                    });
                    continue;
                };
                let router = Arc::clone(&router);
                tokio::spawn(async move {
                    let _permit = permit;
                    let (reader, mut writer) = stream.into_split();
                    serve_lines(router, reader, &mut writer, Some(SOCKET_IDLE)).await;
                });
            }
            Err(e) => {
                eprintln!("parc-server: connection error: {}", e);
                backoff =
                    (backoff * 2).clamp(std::time::Duration::from_millis(10), MAX_ACCEPT_BACKOFF);
                tokio::time::sleep(backoff).await;
            }
        }
    }
}

/// Unix domain sockets are not available on Windows.
#[cfg(not(unix))]
pub async fn run_socket(_router: Arc<Router>, _socket_path: PathBuf) -> anyhow::Result<()> {
    anyhow::bail!("socket transport is only supported on Unix platforms")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn endpoint_is_exclusive_even_before_publication() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.sock");
        let first = claim_endpoint(&path).unwrap();
        assert!(!path.exists());
        // Another starter in the former check-to-publish window.
        assert!(claim_endpoint(&path).is_err());
        drop(first);
        // The persistent companion is reusable; it isn't a stale sentinel.
        let _successor = claim_endpoint(&path).unwrap();
    }

    #[tokio::test]
    async fn limited_line_rejects_oversized_input() {
        let input = vec![b'a'; MAX_RPC_LINE_BYTES + 1];
        let mut reader = BufReader::new(input.as_slice());

        let result = read_limited_line(&mut reader).await.unwrap();

        assert!(matches!(result, Some(LimitedLine::TooLarge)));
    }

    #[tokio::test]
    async fn limited_line_accepts_normal_input() {
        let input = br#"{"jsonrpc":"2.0","id":1,"method":"vault.info","params":{}}
"#;
        let mut reader = BufReader::new(input.as_slice());

        let result = read_limited_line(&mut reader).await.unwrap();

        match result {
            Some(LimitedLine::Line(line)) => assert!(line.contains("vault.info")),
            _ => panic!("expected a line"),
        }
    }
}

use crate::message::{ProtocolRequest, ProtocolResponse};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(unix)]
use std::path::Path;

/// Maximum byte length of a single NDJSON line accepted by [`read_ndjson`].
pub const MAX_NDJSON_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Writes one JSON-line message and flushes the stream.
///
/// # Errors
///
/// Returns an error if serialization or writing to `writer` fails.
pub fn write_ndjson<W: Write, T: Serialize>(writer: &mut W, msg: &T) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, msg)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Reads one JSON-line message from `reader`. Returns `Ok(None)` at EOF.
///
/// # Errors
///
/// Returns an error if reading fails, the line exceeds [`MAX_NDJSON_LINE_BYTES`], or the line is
/// invalid JSON.
pub fn read_ndjson<R: BufRead, T: for<'de> Deserialize<'de>>(
    reader: &mut R,
) -> io::Result<Option<T>> {
    read_ndjson_with_limit(reader, MAX_NDJSON_LINE_BYTES)
}

fn read_ndjson_with_limit<R: BufRead, T: for<'de> Deserialize<'de>>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Option<T>> {
    let mut line = String::new();
    let limit = u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    let n = reader.by_ref().take(limit).read_line(&mut line)?;
    if n == 0 {
        return Ok(None);
    }
    if line.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("NDJSON message exceeds {max_bytes} bytes"),
        ));
    }
    let parsed = serde_json::from_str(line.trim_end())
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(Some(parsed))
}

/// Synchronous NDJSON client over a Unix domain socket.
#[cfg(unix)]
pub struct UnixProtocolClient {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

#[cfg(unix)]
impl UnixProtocolClient {
    /// Connects to a middleware socket listening at `path`.
    ///
    /// # Errors
    ///
    /// Returns an error if connecting or cloning the socket handle fails.
    pub fn connect(path: &Path) -> io::Result<Self> {
        let stream = UnixStream::connect(path)?;
        let reader = BufReader::new(stream.try_clone()?);
        Ok(Self {
            writer: stream,
            reader,
        })
    }

    /// Sends one [`ProtocolRequest`] and waits for the matching [`ProtocolResponse`].
    ///
    /// # Errors
    ///
    /// Returns an error on I/O failure, unexpected EOF, or malformed JSON.
    pub fn call(&mut self, request: &ProtocolRequest) -> io::Result<ProtocolResponse> {
        write_ndjson(&mut self.writer, request)?;
        read_ndjson(&mut self.reader)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "socket closed"))
    }
}

#[cfg(unix)]
fn remove_stale_socket(socket_path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(socket_path) {
        Ok(meta) => {
            if !meta.file_type().is_socket() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "refusing to overwrite non-socket path",
                ));
            }
            if UnixStream::connect(socket_path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "socket is already in use",
                ));
            }
            std::fs::remove_file(socket_path)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Accepts one client connection on `socket_path` and dispatches requests to `handler`.
///
/// # Errors
///
/// Returns an error if binding or handling the stream fails.
#[cfg(unix)]
pub fn serve_once_unix<F>(socket_path: &Path, mut handler: F) -> io::Result<()>
where
    F: FnMut(ProtocolRequest) -> ProtocolResponse,
{
    remove_stale_socket(socket_path)?;
    let listener = UnixListener::bind(socket_path)?;
    std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600))?;
    let (stream, _) = listener.accept()?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    while let Some(req) = read_ndjson::<_, ProtocolRequest>(&mut reader)? {
        let resp = handler(req);
        write_ndjson(&mut writer, &resp)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_ndjson_rejects_oversized_line() {
        let payload = format!("\"{}\"\n", "a".repeat(128));
        let mut cursor = io::Cursor::new(payload.as_bytes());
        let err = read_ndjson_with_limit::<_, String>(&mut cursor, 64).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds 64 bytes"));
    }

    #[cfg(unix)]
    #[test]
    fn serve_once_unix_refuses_to_overwrite_regular_file() {
        let dir = std::env::temp_dir().join(format!(
            "rupicola-transport-file-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("not-a-socket");
        std::fs::write(&file, b"keep").unwrap();

        let err = serve_once_unix(&file, |_| unreachable!("handler should not run")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn serve_once_unix_restricts_permissions_and_replaces_stale_socket() {
        let dir = std::env::temp_dir().join(format!(
            "rupicola-transport-sock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("proto.sock");

        // Create a stale socket by binding and dropping a listener.
        drop(UnixListener::bind(&sock).unwrap());
        assert!(sock.exists());

        let sock_clone = sock.clone();
        let server = std::thread::spawn(move || {
            serve_once_unix(&sock_clone, |req| match req {
                ProtocolRequest::Ping => ProtocolResponse::Pong,
                other => ProtocolResponse::Error {
                    code: "unexpected".into(),
                    message: format!("unexpected: {other:?}"),
                },
            })
        });

        // Wait briefly for the server to bind and set permissions.
        let mut client = None;
        for _ in 0..50 {
            if let Ok(c) = UnixProtocolClient::connect(&sock) {
                client = Some(c);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut client = client.expect("client should connect");
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let resp = client.call(&ProtocolRequest::Ping).unwrap();
        assert!(matches!(resp, ProtocolResponse::Pong));
        drop(client);

        server.join().unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

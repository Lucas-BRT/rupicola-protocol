//! Minimal RFC 6455 `WebSocket` client over loopback TCP for the Chromium `DevTools` Protocol
//! on platforms without `--remote-debugging-pipe`.

/// File Chromium writes in its profile with the port and path of its `DevTools` endpoint.
#[cfg_attr(not(test), allow(dead_code))]
const DEVTOOLS_ACTIVE_PORT: &str = "DevToolsActivePort";
/// Milliseconds between two looks for that file.
#[cfg_attr(not(test), allow(dead_code))]
const ACTIVE_PORT_POLL_MS: u64 = 50;

const WS_SCHEME: &str = "ws://";
const WS_DEFAULT_PORT: u16 = 80;
const HANDSHAKE_KEY: &str = "cnVwaWNvbGEtY2RwLXdzMQ==";
const HEADER_END: &[u8] = b"\r\n\r\n";
const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;
const READ_CHUNK_BYTES: usize = 8192;

const FIN_BIT: u8 = 0x80;
const OPCODE_MASK: u8 = 0x0F;
const MASK_BIT: u8 = 0x80;
const LEN_MASK: u8 = 0x7F;
const LEN_16: u8 = 126;
const LEN_64: u8 = 127;
const EXTENDED_LEN_16_MAX: usize = 65_535;

const OP_CONTINUATION: u8 = 0x0;
const OP_TEXT: u8 = 0x1;
const OP_BINARY: u8 = 0x2;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

/// Builds a `ws://127.0.0.1:<port><path>` URL from the contents of `DevToolsActivePort`.
#[cfg_attr(not(test), allow(dead_code))]
#[must_use]
pub(crate) fn parse_devtools_active_port(contents: &str) -> Option<String> {
    let mut lines = contents.lines().map(str::trim).filter(|l| !l.is_empty());
    let port: u16 = lines.next()?.parse().ok()?;
    let path = lines.next()?;
    if !path.starts_with('/') {
        return None;
    }
    Some(format!("ws://127.0.0.1:{port}{path}"))
}

/// Parses `ws://host[:port][/path]` into `(host, port, path)`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn parse_ws_url(url: &str) -> std::io::Result<(&str, u16, &str)> {
    let rest = url.strip_prefix(WS_SCHEME).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unsupported WebSocket URL: {url}"),
        )
    })?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "missing WebSocket host",
        ));
    }
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let end = bracketed.find(']').ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "unclosed IPv6 host")
        })?;
        let host = &bracketed[..end];
        let after = &bracketed[end + 1..];
        let port = if after.is_empty() {
            WS_DEFAULT_PORT
        } else if let Some(port_str) = after.strip_prefix(':') {
            port_str.parse::<u16>().map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid WebSocket port")
            })?
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid WebSocket authority",
            ));
        };
        (host, port)
    } else if let Some((host, port_str)) = authority.rsplit_once(':') {
        let port = port_str.parse::<u16>().map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid WebSocket port")
        })?;
        (host, port)
    } else {
        (authority, WS_DEFAULT_PORT)
    };
    if host.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty WebSocket host",
        ));
    }
    Ok((host, port, path))
}

/// Encodes a masked client-to-server `WebSocket` frame.
#[cfg_attr(not(test), allow(dead_code))]
fn encode_client_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let len = payload.len();
    let header_extra = if len > EXTENDED_LEN_16_MAX {
        8
    } else if len >= usize::from(LEN_16) {
        2
    } else {
        0
    };
    let mut frame = Vec::with_capacity(2 + header_extra + 4 + len);
    frame.push(FIN_BIT | (opcode & OPCODE_MASK));
    if len > EXTENDED_LEN_16_MAX {
        frame.push(MASK_BIT | LEN_64);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    } else if len >= usize::from(LEN_16) {
        frame.push(MASK_BIT | LEN_16);
        let len16 = u16::try_from(len).unwrap_or(u16::MAX);
        frame.extend_from_slice(&len16.to_be_bytes());
    } else {
        let len7 = u8::try_from(len).unwrap_or(0);
        frame.push(MASK_BIT | len7);
    }
    frame.extend_from_slice(&mask);
    for (i, byte) in payload.iter().enumerate() {
        frame.push(byte ^ mask[i % 4]);
    }
    frame
}

/// Generates a 4-byte masking key for outbound client frames.
#[cfg_attr(not(test), allow(dead_code))]
fn next_mask(counter: &mut u32) -> [u8; 4] {
    *counter = counter.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    counter.to_be_bytes()
}

#[maybe_async_cfg::maybe(
    idents(
        flavour(sync = "sync", async = "asynchronous"),
        rt(sync = "rt_sync", async = "rt_async")
    ),
    sync(feature = "sync"),
    async(feature = "async")
)]
pub(crate) mod flavour {
    use super::{
        ACTIVE_PORT_POLL_MS, DEVTOOLS_ACTIVE_PORT, FIN_BIT, HANDSHAKE_KEY, HEADER_END, LEN_16,
        LEN_64, LEN_MASK, MASK_BIT, MAX_HANDSHAKE_BYTES, OP_BINARY, OP_CLOSE, OP_CONTINUATION,
        OP_PING, OP_PONG, OP_TEXT, OPCODE_MASK, READ_CHUNK_BYTES, encode_client_frame, next_mask,
        parse_devtools_active_port, parse_ws_url,
    };
    use crate::common::rt::{Child, ReadMessage, Runtime, TcpConnection};
    use crate::session::CaptureError;
    use std::io;
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// Waits for the browser to write its `DevTools` endpoint into `profile` and returns the
    /// `ws://` URL. Chromium writes the file once it listens, so this needs neither its stderr
    /// nor its stdout.
    ///
    /// # Errors
    ///
    /// An environment error when the browser exits first or `timeout_ms` passes without it
    /// reporting a port.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn wait_for_devtools_url(
        child: &mut Child,
        profile: &Path,
        timeout_ms: u64,
    ) -> Result<String, CaptureError> {
        let file = profile.join(DEVTOOLS_ACTIVE_PORT);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            if let Ok(contents) = Runtime::read_to_string(&file).await
                && let Some(url) = parse_devtools_active_port(&contents)
            {
                return Ok(url);
            }
            if child.has_exited() {
                return Err(CaptureError::environment(
                    "the browser exited before it reported a DevTools port",
                ));
            }
            if Instant::now() >= deadline {
                return Err(CaptureError::environment(format!(
                    "the browser did not report a DevTools port within {timeout_ms} ms"
                )));
            }
            Runtime::sleep(ACTIVE_PORT_POLL_MS).await;
        }
    }

    /// One `WebSocket` connection to a Chromium `DevTools` endpoint.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) struct WsClient {
        conn: TcpConnection,
        buf: Vec<u8>,
        mask_state: u32,
    }

    #[cfg_attr(not(test), allow(dead_code))]
    impl WsClient {
        /// Connects to `ws://host:port/path` and completes the HTTP/1.1 `WebSocket` upgrade.
        pub(crate) async fn connect(url: &str) -> io::Result<Self> {
            let (host, port, path) = parse_ws_url(url)?;
            let mut conn = TcpConnection::connect(host, port).await?;
            let request = format!(
                "GET {path} HTTP/1.1\r\n\
                 Host: {host}:{port}\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Key: {HANDSHAKE_KEY}\r\n\
                 Sec-WebSocket-Version: 13\r\n\
                 \r\n"
            );
            conn.write_all(request.as_bytes()).await?;

            let mut buf = Vec::new();
            let mut tmp = [0u8; READ_CHUNK_BYTES];
            let header_end = loop {
                if let Some(pos) = buf
                    .windows(HEADER_END.len())
                    .position(|window| window == HEADER_END)
                {
                    break pos + HEADER_END.len();
                }
                if buf.len() >= MAX_HANDSHAKE_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "WebSocket handshake response too large",
                    ));
                }
                let n = conn.read(&mut tmp).await?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "WebSocket closed during handshake",
                    ));
                }
                buf.extend_from_slice(&tmp[..n]);
            };

            let header = String::from_utf8_lossy(&buf[..header_end]);
            let status_line = header.lines().next().unwrap_or_default();
            if !status_line.contains(" 101 ") {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    format!("WebSocket upgrade failed: {status_line}"),
                ));
            }
            buf.drain(..header_end);

            Ok(Self {
                conn,
                buf,
                mask_state: 0x5A17_C0DE,
            })
        }

        /// Sends `payload` as a masked `WebSocket` text frame.
        pub(crate) async fn send_text(&mut self, payload: &[u8]) -> io::Result<()> {
            let mask = next_mask(&mut self.mask_state);
            let frame = encode_client_frame(OP_TEXT, payload, mask);
            self.conn.write_all(&frame).await
        }

        /// Reads the next complete `WebSocket` text or binary message; `None` on close/EOF.
        pub(crate) async fn read_message(&mut self) -> io::Result<Option<Vec<u8>>> {
            let mut assembled: Option<Vec<u8>> = None;
            loop {
                let frame = self.read_frame().await?;
                let Some((fin, opcode, payload)) = frame else {
                    return Ok(None);
                };
                match opcode {
                    OP_CLOSE => return Ok(None),
                    OP_PING => {
                        let mask = next_mask(&mut self.mask_state);
                        let pong = encode_client_frame(OP_PONG, &payload, mask);
                        self.conn.write_all(&pong).await?;
                    }
                    OP_PONG => {}
                    OP_TEXT | OP_BINARY => {
                        if fin {
                            return Ok(Some(payload));
                        }
                        assembled = Some(payload);
                    }
                    OP_CONTINUATION => {
                        let buf = assembled.as_mut().ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                "unexpected WebSocket continuation frame",
                            )
                        })?;
                        buf.extend_from_slice(&payload);
                        if fin {
                            return Ok(assembled.take());
                        }
                    }
                    other => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("unsupported WebSocket opcode {other}"),
                        ));
                    }
                }
            }
        }

        /// Reads the next `WebSocket` message, returning [`ReadMessage::Timeout`] if no frame
        /// begins within `timeout`.
        #[cfg_attr(unix, allow(dead_code))]
        pub(crate) async fn read_message_timeout(
            &mut self,
            timeout: Duration,
        ) -> io::Result<ReadMessage> {
            if self.buf.is_empty() {
                let mut tmp = [0u8; READ_CHUNK_BYTES];
                match self.conn.read_timeout(&mut tmp, timeout).await? {
                    None => return Ok(ReadMessage::Timeout),
                    Some(0) => return Ok(ReadMessage::Eof),
                    Some(n) => self.buf.extend_from_slice(&tmp[..n]),
                }
            }
            match self.read_message().await? {
                Some(msg) => Ok(ReadMessage::Message(msg)),
                None => Ok(ReadMessage::Eof),
            }
        }

        async fn read_frame(&mut self) -> io::Result<Option<(bool, u8, Vec<u8>)>> {
            if self.buf.is_empty() {
                let mut tmp = [0u8; READ_CHUNK_BYTES];
                let n = self.conn.read(&mut tmp).await?;
                if n == 0 {
                    return Ok(None);
                }
                self.buf.extend_from_slice(&tmp[..n]);
            }
            let head = self.read_exact_bytes(2).await?;
            let fin = (head[0] & FIN_BIT) != 0;
            let opcode = head[0] & OPCODE_MASK;
            let masked = (head[1] & MASK_BIT) != 0;
            let len7 = head[1] & LEN_MASK;

            let payload_len = if len7 == LEN_16 {
                let ext = self.read_exact_bytes(2).await?;
                usize::from(u16::from_be_bytes([ext[0], ext[1]]))
            } else if len7 == LEN_64 {
                let ext = self.read_exact_bytes(8).await?;
                let len64 = u64::from_be_bytes([
                    ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
                ]);
                usize::try_from(len64).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "WebSocket frame too large")
                })?
            } else {
                usize::from(len7)
            };

            let mask = if masked {
                let m = self.read_exact_bytes(4).await?;
                Some([m[0], m[1], m[2], m[3]])
            } else {
                None
            };

            let mut payload = self.read_exact_bytes(payload_len).await?;
            if let Some(m) = mask {
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte ^= m[i % 4];
                }
            }
            Ok(Some((fin, opcode, payload)))
        }

        async fn read_exact_bytes(&mut self, n: usize) -> io::Result<Vec<u8>> {
            let mut tmp = [0u8; READ_CHUNK_BYTES];
            while self.buf.len() < n {
                let read = self.conn.read(&mut tmp).await?;
                if read == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "WebSocket stream ended mid-frame",
                    ));
                }
                self.buf.extend_from_slice(&tmp[..read]);
            }
            Ok(self.buf.drain(..n).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn parses_devtools_active_port_file() {
        let contents = "45678\n/devtools/browser/abc-123\n";
        assert_eq!(
            parse_devtools_active_port(contents).as_deref(),
            Some("ws://127.0.0.1:45678/devtools/browser/abc-123")
        );
        assert_eq!(parse_devtools_active_port("not-a-port\n/path\n"), None);
    }

    #[test]
    fn parses_ws_urls() {
        assert_eq!(
            parse_ws_url("ws://127.0.0.1:9222/devtools/browser/id").unwrap(),
            ("127.0.0.1", 9222, "/devtools/browser/id")
        );
        assert_eq!(
            parse_ws_url("ws://[::1]:9222/devtools/browser/id").unwrap(),
            ("::1", 9222, "/devtools/browser/id")
        );
        assert!(parse_ws_url("wss://127.0.0.1:9222/x").is_err());
    }

    fn read_client_frame(stream: &mut std::net::TcpStream) -> (u8, Vec<u8>) {
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).unwrap();
        let opcode = head[0] & OPCODE_MASK;
        let masked = (head[1] & MASK_BIT) != 0;
        let len7 = head[1] & LEN_MASK;
        let len = if len7 == LEN_16 {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).unwrap();
            usize::from(u16::from_be_bytes(ext))
        } else {
            usize::from(len7)
        };
        let mask = if masked {
            let mut m = [0u8; 4];
            stream.read_exact(&mut m).unwrap();
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).unwrap();
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        (opcode, payload)
    }

    fn write_server_frame(stream: &mut std::net::TcpStream, fin: bool, opcode: u8, payload: &[u8]) {
        let b0 = if fin { FIN_BIT } else { 0 } | (opcode & OPCODE_MASK);
        stream.write_all(&[b0]).unwrap();
        let len = payload.len();
        if len >= usize::from(LEN_16) {
            stream.write_all(&[LEN_16]).unwrap();
            stream
                .write_all(&u16::try_from(len).unwrap().to_be_bytes())
                .unwrap();
        } else {
            stream.write_all(&[u8::try_from(len).unwrap()]).unwrap();
        }
        stream.write_all(payload).unwrap();
        stream.flush().unwrap();
    }

    fn spawn_mock_ws_server() -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut byte = [0u8; 1];
            while !req.ends_with(HEADER_END) {
                stream.read_exact(&mut byte).unwrap();
                req.push(byte[0]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
                )
                .unwrap();
            stream.flush().unwrap();

            let (opcode, payload) = read_client_frame(&mut stream);
            assert_eq!(opcode, OP_TEXT);
            assert_eq!(payload, br#"{"id":1,"method":"Browser.getVersion"}"#);

            // Send a Ping, then a fragmented Text response, then Close.
            write_server_frame(&mut stream, true, OP_PING, b"hi");
            let (pong_op, pong_payload) = read_client_frame(&mut stream);
            assert_eq!(pong_op, OP_PONG);
            assert_eq!(pong_payload, b"hi");

            write_server_frame(&mut stream, false, OP_TEXT, br#"{"id":1,"#);
            write_server_frame(&mut stream, true, OP_CONTINUATION, br#""result":{}}"#);
            write_server_frame(&mut stream, true, OP_CLOSE, &[]);
        });
        (
            format!("ws://127.0.0.1:{port}/devtools/browser/test"),
            handle,
        )
    }

    #[cfg(feature = "sync")]
    #[test]
    fn sync_ws_client_roundtrips_frames_and_pings() {
        let (url, server) = spawn_mock_ws_server();
        let mut client = super::sync::WsClient::connect(&url).unwrap();
        client
            .send_text(br#"{"id":1,"method":"Browser.getVersion"}"#)
            .unwrap();
        let reply = client.read_message().unwrap().unwrap();
        assert_eq!(reply, br#"{"id":1,"result":{}}"#);
        assert_eq!(client.read_message().unwrap(), None);
        server.join().unwrap();
    }

    #[cfg(feature = "sync")]
    #[test]
    fn sync_ws_client_times_out_when_idle() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut byte = [0u8; 1];
            while !req.ends_with(HEADER_END) {
                stream.read_exact(&mut byte).unwrap();
                req.push(byte[0]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
                )
                .unwrap();
            stream.flush().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(80));
        });
        let url = format!("ws://127.0.0.1:{port}/devtools/browser/idle");
        let mut client = super::sync::WsClient::connect(&url).unwrap();
        assert!(matches!(
            client
                .read_message_timeout(std::time::Duration::from_millis(10))
                .unwrap(),
            crate::common::rt_sync::ReadMessage::Timeout
        ));
        server.join().unwrap();
    }

    #[cfg(unix)]
    const WRITES_PORT: &str =
        r#"sleep 0.2; printf '9222\n/devtools/browser/abc\n' > "$0/DevToolsActivePort"; sleep 30"#;
    #[cfg(unix)]
    const REPORTED_URL: &str = "ws://127.0.0.1:9222/devtools/browser/abc";
    #[cfg(unix)]
    const GIVE_UP_MS: u64 = 300;

    /// A shell standing in for the browser, with a fresh profile directory as `$0`.
    #[cfg(unix)]
    fn fake_browser(name: &str, script: &str) -> (std::process::Command, std::path::PathBuf) {
        use std::process::{Command, Stdio};
        let profile = std::env::temp_dir().join(format!(
            "rupicola-ws-discovery-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).unwrap();
        let mut command = Command::new("sh");
        command
            .args(["-c", script])
            .arg(&profile)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        (command, profile)
    }

    #[cfg(all(feature = "sync", unix))]
    #[test]
    fn sync_discovery_reads_the_port_the_browser_writes() {
        use crate::common::rt_sync::Runtime;
        let wait = super::sync::wait_for_devtools_url;

        let (command, profile) = fake_browser("sync-ok", WRITES_PORT);
        let mut child = Runtime::spawn(command).unwrap();
        assert_eq!(wait(&mut child, &profile, 10_000).unwrap(), REPORTED_URL);

        let (command, profile) = fake_browser("sync-exit", "exit 0");
        let mut child = Runtime::spawn(command).unwrap();
        let error = wait(&mut child, &profile, 10_000).unwrap_err();
        assert!(error.message.contains("exited"), "{error}");

        let (command, profile) = fake_browser("sync-silent", "sleep 30");
        let mut child = Runtime::spawn(command).unwrap();
        let error = wait(&mut child, &profile, GIVE_UP_MS).unwrap_err();
        assert!(error.message.contains("did not report"), "{error}");
    }

    #[cfg(all(feature = "async", unix))]
    #[tokio::test]
    async fn async_discovery_reads_the_port_the_browser_writes() {
        use crate::common::rt_async::Runtime;
        let wait = super::asynchronous::wait_for_devtools_url;

        let (command, profile) = fake_browser("async-ok", WRITES_PORT);
        let mut child = Runtime::spawn(command).unwrap();
        assert_eq!(
            wait(&mut child, &profile, 10_000).await.unwrap(),
            REPORTED_URL
        );

        let (command, profile) = fake_browser("async-exit", "exit 0");
        let mut child = Runtime::spawn(command).unwrap();
        let error = wait(&mut child, &profile, 10_000).await.unwrap_err();
        assert!(error.message.contains("exited"), "{error}");

        let (command, profile) = fake_browser("async-silent", "sleep 30");
        let mut child = Runtime::spawn(command).unwrap();
        let error = wait(&mut child, &profile, GIVE_UP_MS).await.unwrap_err();
        assert!(error.message.contains("did not report"), "{error}");
    }

    #[cfg(feature = "async")]
    #[tokio::test]
    async fn async_ws_client_roundtrips_frames_and_pings() {
        let (url, server) = spawn_mock_ws_server();
        let mut client = super::asynchronous::WsClient::connect(&url).await.unwrap();
        client
            .send_text(br#"{"id":1,"method":"Browser.getVersion"}"#)
            .await
            .unwrap();
        let reply = client.read_message().await.unwrap().unwrap();
        assert_eq!(reply, br#"{"id":1,"result":{}}"#);
        assert_eq!(client.read_message().await.unwrap(), None);
        server.join().unwrap();
    }
}

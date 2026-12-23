//! The way out for the browser of a session whose [`NetworkPolicy`] is `PublicOnly`.
//!
//! The browser is told to send everything through this proxy on the machine itself, so whatever
//! opens a connection goes through it: pages, frames, popups, workers, `WebSocket`s. The gate
//! resolves each name once, checks the addresses and connects to one it checked, so a name whose
//! answers change cannot lead anywhere else.
//!
//! [`NetworkPolicy`]: crate::session::NetworkPolicy

use crate::common::network::public_addresses;
use crate::session::{CaptureError, NetworkPolicy};
use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

/// How long a server may take to accept a connection.
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
/// Pause after a connection could not be taken.
const ACCEPT_RETRY: Duration = Duration::from_millis(10);
/// The longest request line and headers the gate reads.
const MAX_HEAD: usize = 256 * 1024;
const CHUNK: usize = 16 * 1024;
const HEAD_END: &[u8] = b"\r\n\r\n";
const TUNNEL_OPEN: &[u8] = b"HTTP/1.1 200 Connection established\r\n\r\n";
const TUNNEL_REFUSED: &[u8] =
    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
/// Headers between the browser and the gate only. The gate asks for one answer per connection.
const HOP_HEADERS: [&str; 4] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
];

/// Finds the addresses a URL may be reached at, or says why it may not.
type Resolve = Box<dyn Fn(&str) -> Result<Vec<SocketAddr>, CaptureError> + Send + Sync>;

struct Rules {
    resolve: Resolve,
    closed: AtomicBool,
    /// Why the last connection was refused.
    refused: Mutex<Option<String>>,
}

/// A running gate. Dropping it stops new connections; the open ones end with the browser.
pub(crate) struct Gate {
    address: SocketAddr,
    rules: Arc<Rules>,
}

impl Gate {
    /// The gate `policy` needs, if it needs one.
    pub(crate) fn of(policy: NetworkPolicy) -> Result<Option<Self>, CaptureError> {
        match policy {
            NetworkPolicy::Unrestricted => Ok(None),
            NetworkPolicy::PublicOnly => Self::open(Box::new(public_addresses)).map(Some),
        }
    }

    fn open(resolve: Resolve) -> Result<Self, CaptureError> {
        let failed =
            |e: io::Error| CaptureError::environment(format!("open the network gate: {e}"));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let address = listener.local_addr().map_err(failed)?;
        let rules = Arc::new(Rules {
            resolve,
            closed: AtomicBool::new(false),
            refused: Mutex::new(None),
        });
        let shared = Arc::clone(&rules);
        thread::spawn(move || {
            for client in listener.incoming() {
                if shared.closed.load(Ordering::Acquire) {
                    break;
                }
                let Ok(client) = client else {
                    // Out of files, most likely: some connection has to end first.
                    thread::sleep(ACCEPT_RETRY);
                    continue;
                };
                let rules = Arc::clone(&shared);
                // A connection that fails is closed, and the browser reports it to the page.
                thread::spawn(move || rules.serve(client));
            }
        });
        Ok(Self { address, rules })
    }

    /// Where the browser finds the gate.
    pub(crate) const fn address(&self) -> SocketAddr {
        self.address
    }
}

/// Adds to `error`, which a page that did not load gave, what `gate` refused, if anything: a
/// browser only knows that the connection failed.
pub(crate) fn explain(gate: Option<&Gate>, error: CaptureError) -> CaptureError {
    match gate.and_then(|gate| gate.rules.refused().take()) {
        Some(why) => CaptureError {
            message: format!("{} ({why})", error.message),
            ..error
        },
        None => error,
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.rules.closed.store(true, Ordering::Release);
        // Wakes the thread that waits for connections, so it sees that the gate is closed.
        let _ = TcpStream::connect_timeout(&self.address, CONNECT_LIMIT);
    }
}

impl Rules {
    fn refused(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Connects to `url` at an address that was checked.
    fn connect(&self, url: &str) -> io::Result<TcpStream> {
        let addresses = (self.resolve)(url).map_err(|error| {
            let refusal = io::Error::new(io::ErrorKind::PermissionDenied, error.message.clone());
            *self.refused() = Some(error.message);
            refusal
        })?;
        let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
        for address in addresses {
            match TcpStream::connect_timeout(&address, CONNECT_LIMIT) {
                Ok(server) => {
                    let _ = server.set_nodelay(true);
                    return Ok(server);
                }
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    /// Serves one connection of the browser: a tunnel, or a single plain request.
    fn serve(&self, mut client: TcpStream) -> io::Result<()> {
        let _ = client.set_nodelay(true);
        let Some(Request { head, early }) = Request::read(&mut client)? else {
            return Ok(());
        };
        if head.method == "CONNECT" {
            let mut server = match self.connect(&format!("https://{}/", head.target)) {
                Ok(server) => server,
                Err(error) => {
                    let _ = client.write_all(TUNNEL_REFUSED);
                    return Err(error);
                }
            };
            client.write_all(TUNNEL_OPEN)?;
            server.write_all(&early)?;
            return relay(client, server, None);
        }
        let request = head.for_server()?;
        let early_length = u64::try_from(early.len()).unwrap_or(u64::MAX);
        let rest = head
            .body_length()?
            .checked_sub(early_length)
            .ok_or_else(|| malformed("more than one request at once"))?;
        let mut server = self.connect(&head.target)?;
        server.write_all(request.as_bytes())?;
        server.write_all(&early)?;
        relay(client, server, Some(rest))
    }
}

/// The first line and the headers of a request.
struct Head {
    method: String,
    /// The whole URL, or the host and port of a tunnel.
    target: String,
    headers: Vec<(String, String)>,
}

struct Request {
    head: Head,
    /// What arrived after the head.
    early: Vec<u8>,
}

impl Request {
    /// Reads the head of a request, or nothing when the browser closes an unused connection.
    fn read(client: &mut TcpStream) -> io::Result<Option<Self>> {
        let mut bytes = Vec::new();
        let mut chunk = [0; CHUNK];
        loop {
            let read = client.read(&mut chunk)?;
            if read == 0 {
                return Ok(None);
            }
            // The end may have started in the bytes that were there.
            let from = bytes.len().saturating_sub(HEAD_END.len() - 1);
            bytes.extend_from_slice(&chunk[..read]);
            let end = bytes[from..]
                .windows(HEAD_END.len())
                .position(|window| window == HEAD_END);
            if let Some(end) = end {
                let early = bytes.split_off(from + end + HEAD_END.len());
                bytes.truncate(from + end);
                let head = Head::parse(&bytes)?;
                return Ok(Some(Self { head, early }));
            }
            if bytes.len() > MAX_HEAD {
                return Err(malformed("the headers are too long"));
            }
        }
    }
}

impl Head {
    fn parse(bytes: &[u8]) -> io::Result<Self> {
        let text = std::str::from_utf8(bytes).map_err(|_| malformed("headers are not text"))?;
        let mut lines = text.split("\r\n");
        let mut first = lines.next().unwrap_or_default().split(' ');
        let (Some(method), Some(target), Some(_version), None) =
            (first.next(), first.next(), first.next(), first.next())
        else {
            return Err(malformed("the request line is invalid"));
        };
        let headers = lines
            .map(|line| {
                let (name, value) = line
                    .split_once(':')
                    .ok_or_else(|| malformed("a header is invalid"))?;
                Ok((name.to_owned(), value.trim().to_owned()))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            method: method.to_owned(),
            target: target.to_owned(),
            headers,
        })
    }

    fn header<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers
            .iter()
            .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// How many bytes follow the head. Browsers always say, so anything else is refused.
    fn body_length(&self) -> io::Result<u64> {
        if self.header("transfer-encoding").next().is_some() {
            return Err(malformed("the request has no length"));
        }
        let mut lengths = self.header("content-length");
        match (lengths.next(), lengths.next()) {
            (None, _) => Ok(0),
            (Some(length), None) => length.parse().map_err(|_| malformed("invalid length")),
            _ => Err(malformed("two lengths")),
        }
    }

    /// The head as the server gets it, which is asked to close the connection after its answer.
    fn for_server(&self) -> io::Result<String> {
        let rest = self
            .target
            .strip_prefix("http://")
            .ok_or_else(|| malformed("not a proxy request"))?;
        let at = rest.find(['/', '?']).unwrap_or(rest.len());
        let slash = if rest[at..].starts_with('/') { "" } else { "/" };
        let mut head = format!("{} {slash}{} HTTP/1.1\r\n", self.method, &rest[at..]);
        for (name, value) in &self.headers {
            if !HOP_HEADERS.iter().any(|hop| name.eq_ignore_ascii_case(hop)) {
                head.extend([name.as_str(), ": ", value, "\r\n"]);
            }
        }
        head.push_str("Connection: close\r\n\r\n");
        Ok(head)
    }
}

fn malformed(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// Passes bytes both ways until a side ends. With a `limit`, the client may send only that many
/// more: another request on the same connection could be for another server, so it ends the
/// connection, and the browser asks again on a new one.
fn relay(client: TcpStream, server: TcpStream, limit: Option<u64>) -> io::Result<()> {
    let mut from_client = client.try_clone()?;
    let mut to_server = server.try_clone()?;
    thread::spawn(move || {
        let _ = match limit {
            Some(limit) => io::copy(&mut (&mut from_client).take(limit), &mut to_server)
                .and_then(|_| from_client.read(&mut [0]).map(|_| 0)),
            None => io::copy(&mut from_client, &mut to_server),
        };
        // The browser is done with the connection, whatever the server still has to say.
        let _ = to_server.shutdown(Shutdown::Both);
        let _ = from_client.shutdown(Shutdown::Both);
    });
    let (mut from_server, mut to_client) = (server, client);
    let received = io::copy(&mut from_server, &mut to_client).map(|_| ());
    // Lets the browser read what is still on its way.
    let _ = to_client.shutdown(Shutdown::Write);
    received
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{CdpBackend, FirefoxBackend};
    use crate::common::traits::CaptureSession;
    use crate::session::{Environment, WaitCondition};
    use jacana_protocol::UiAction;
    use std::collections::BTreeSet;
    use std::net::UdpSocket;
    use std::path::Path;

    /// The one address the gates of these tests let through, on top of the public ones. Pages of
    /// a `.localhost` name may use service workers and `WebTransport` without HTTPS.
    const PUBLIC: &str = "http://public.localhost/";
    const PAGE: &str = include_str!("../../tests/fixtures/escapes.html");
    const WORKER: &str = include_str!("../../tests/fixtures/escapes_worker.js");
    /// Longer than any request of these tests takes.
    const PATIENCE: Duration = Duration::from_secs(5);
    /// What `escapes.html` needs after its button opened a window.
    const POPUP_MS: u64 = 1_500;

    const DATAGRAM: &str = "a datagram";
    const REDIRECT: &str = "HTTP/1.1 302 Found\r\nLocation: http://PRIVATE/redirected\r\n\
                            Content-Length: 0\r\nConnection: close\r\n\r\n";

    /// Answers every request with what `answer` makes of its head.
    fn serve(answer: impl Fn(&str) -> String + Send + Sync + 'static) -> SocketAddr {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let answer = Arc::new(answer);
        thread::spawn(move || {
            for mut client in listener.incoming().flatten() {
                let answer = Arc::clone(&answer);
                thread::spawn(move || {
                    let mut head = [0; CHUNK];
                    let _ = client.set_read_timeout(Some(PATIENCE));
                    let read = client.read(&mut head).unwrap_or_default();
                    if read > 0 {
                        let head = String::from_utf8_lossy(&head[..read]);
                        let _ = client.write_all(answer(&head).as_bytes());
                    }
                });
            }
        });
        address
    }

    fn ok(kind: &str, body: &str) -> String {
        let length = body.len();
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\
             Connection: close\r\n\r\n{body}"
        )
    }

    fn path(head: &str) -> &str {
        head.split(' ').nth(1).unwrap_or_default()
    }

    /// Finds the address in `url` without judging it.
    fn anywhere(url: &str) -> Result<Vec<SocketAddr>, CaptureError> {
        let host = url.split('/').nth(2).unwrap_or_default();
        let address = host.parse();
        address
            .map(|address| vec![address])
            .map_err(|_| CaptureError::target(format!("no name but {PUBLIC} in these tests")))
    }

    /// A gate that finds [`PUBLIC`] at `site`, and other addresses with `resolve`.
    fn gate_to(
        site: SocketAddr,
        resolve: impl Fn(&str) -> Result<Vec<SocketAddr>, CaptureError> + Send + Sync + 'static,
    ) -> Gate {
        Gate::open(Box::new(move |url| {
            if url.starts_with(PUBLIC) {
                return Ok(vec![site]);
            }
            resolve(url)
        }))
        .unwrap()
    }

    /// What reaches the machine's own network from a page that tries everything, through a gate
    /// that uses `resolve`.
    fn reached(
        name: &str,
        resolve: fn(&str) -> Result<Vec<SocketAddr>, CaptureError>,
        open: impl Fn(&Environment, &Path, Gate) -> Result<Box<dyn CaptureSession>, CaptureError>,
    ) -> BTreeSet<String> {
        let reached = Arc::new(Mutex::new(BTreeSet::new()));
        let datagrams = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let datagram = datagrams.local_addr().unwrap().to_string();
        let seen = Arc::clone(&reached);
        thread::spawn(move || {
            while datagrams.recv_from(&mut [0; CHUNK]).is_ok() {
                seen.lock().unwrap().insert(DATAGRAM.to_owned());
            }
        });
        let seen = Arc::clone(&reached);
        let private = serve(move |head| {
            seen.lock().unwrap().insert(path(head).to_owned());
            ok("text/plain", "private")
        })
        .to_string();
        let fill = move |text: &str| {
            text.replace("PRIVATE", &private)
                .replace("DATAGRAM", &datagram)
        };
        let site = serve(move |head| match path(head).split('?').next() {
            Some("/worker.js") => ok("text/javascript", &fill(WORKER)),
            Some("/redirect") => fill(REDIRECT),
            _ => ok("text/html", &fill(PAGE)),
        });

        let out = std::env::temp_dir().join(format!("jacana-gate-{name}"));
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let mut environment = Environment::new([800, 600]);
        environment.warmup_ms = 0;
        let mut session = open(&environment, &out, gate_to(site, resolve)).unwrap();
        let tried = WaitCondition::Text {
            text: "tried".to_owned(),
        };
        session.wait_for(&tried).unwrap();
        let popup = UiAction::Click {
            target_id: "css=#popup".to_owned(),
        };
        session.perform(&popup).unwrap();
        session
            .wait_for(&WaitCondition::Delay { ms: POPUP_MS })
            .unwrap();
        session.finish().unwrap();
        let _ = std::fs::remove_dir_all(&out);
        let reached = reached.lock().unwrap();
        reached.clone()
    }

    /// Whether the tests of `backend` run: without the program they are skipped, unless
    /// `JACANA_REQUIRE_BACKENDS` lists it.
    fn found<B>(backend: &str, discovered: Option<B>) -> Option<B> {
        let required = std::env::var("JACANA_REQUIRE_BACKENDS").unwrap_or_default();
        let missing = discovered.is_none() && required.split(',').any(|name| name == backend);
        assert!(!missing, "no program for {backend}");
        discovered
    }

    /// Every way out of `escapes.html` but the datagrams, which no gate carries.
    const WAYS: [&str; 14] = [
        "/beacon",
        "/events",
        "/fetch",
        "/frame",
        "/image",
        "/popup",
        "/redirected",
        "/service-fetch",
        "/service-socket",
        "/shared-fetch",
        "/shared-socket",
        "/socket",
        "/worker-fetch",
        "/worker-socket",
    ];

    fn assert_only_the_gate_decides(
        name: &str,
        open: impl Fn(&Environment, &Path, Gate) -> Result<Box<dyn CaptureSession>, CaptureError> + Sync,
    ) {
        let (open_gate, judged) = thread::scope(|scope| {
            let open_gate = scope.spawn(|| reached(&format!("{name}-open"), anywhere, &open));
            let judged = reached(&format!("{name}-public"), public_addresses, &open);
            (open_gate.join().unwrap(), judged)
        });
        // The page does try each way, so what stops them below is the gate.
        let missing: Vec<_> = WAYS
            .iter()
            .filter(|way| !open_gate.contains(**way))
            .collect();
        assert!(missing.is_empty(), "not tried: {missing:?}");
        assert!(!open_gate.contains(DATAGRAM), "went around the gate");

        assert!(judged.is_empty(), "got out: {judged:?}");
    }

    #[test]
    fn nothing_in_a_chromium_page_goes_around_the_gate() {
        if let Some(backend) = found("cdp", CdpBackend::discover()) {
            assert_only_the_gate_decides("chromium", |environment, out, gate| {
                backend.open(PUBLIC, environment, out, Some(gate))
            });
        }
    }

    #[test]
    fn nothing_in_a_firefox_page_goes_around_the_gate() {
        if let Some(backend) = found("firefox", FirefoxBackend::discover()) {
            assert_only_the_gate_decides("firefox", |environment, out, gate| {
                backend.open(PUBLIC, environment, out, Some(gate))
            });
        }
    }

    /// Sends `request` to `gate` and returns all it answers until it closes the connection.
    fn ask(gate: &Gate, request: &str) -> String {
        let mut client = TcpStream::connect(gate.address()).unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        client.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn a_plain_request_reaches_the_server_as_if_there_were_no_proxy() {
        let site = serve(|head| ok("text/plain", head));
        let gate = gate_to(site, public_addresses);
        let answer = ask(
            &gate,
            "POST http://public.localhost/a?b HTTP/1.1\r\nHost: public.localhost\r\n\
             Proxy-Connection: keep-alive\r\nContent-Length: 4\r\n\r\nbody",
        );
        let (_, seen) = answer.split_once("\r\n\r\n").unwrap();
        assert!(
            seen.starts_with(
                "POST /a?b HTTP/1.1\r\nHost: public.localhost\r\nContent-Length: 4\r\n\
                 Connection: close\r\n\r\n"
            ),
            "{seen}"
        );
    }

    #[test]
    fn a_name_is_resolved_once_and_that_address_is_used() {
        let site = serve(|_| ok("text/plain", "the site"));
        let private = serve(|_| ok("text/plain", "private"));
        let asked = AtomicBool::new(false);
        // A name that changes its answer after the first question.
        let gate = Gate::open(Box::new(move |_| {
            let again = asked.swap(true, Ordering::Relaxed);
            Ok(vec![if again { private } else { site }])
        }))
        .unwrap();
        let request = "GET http://rebinding.example/ HTTP/1.1\r\nHost: rebinding.example\r\n\r\n";
        assert!(ask(&gate, request).ends_with("the site"));
    }

    #[test]
    fn the_policy_gets_a_gate_that_refuses_private_addresses_and_says_so() {
        assert!(Gate::of(NetworkPolicy::Unrestricted).unwrap().is_none());
        let gate = Gate::of(NetworkPolicy::PublicOnly).unwrap().unwrap();
        let private = serve(|_| ok("text/plain", "private"));
        let tunnel = ask(&gate, &format!("CONNECT {private} HTTP/1.1\r\n\r\n"));
        assert!(tunnel.starts_with("HTTP/1.1 403"), "{tunnel}");
        let plain = ask(&gate, &format!("GET http://{private}/ HTTP/1.1\r\n\r\n"));
        assert_eq!(plain, "");
        let error = explain(Some(&gate), CaptureError::target("did not load"));
        assert!(error.message.contains("`127.0.0.1`"), "{}", error.message);
    }

    #[test]
    fn requests_that_hide_another_one_are_refused() {
        let site = serve(|_| ok("text/plain", "the site"));
        let gate = gate_to(site, public_addresses);
        for headers in [
            "Transfer-Encoding: chunked",
            "Content-Length: 4\r\nContent-Length: 0",
            "Content-Length: -1",
        ] {
            let request = format!("POST {PUBLIC} HTTP/1.1\r\n{headers}\r\n\r\n");
            assert_eq!(ask(&gate, &request), "", "{headers}");
        }
        let two = format!("GET {PUBLIC} HTTP/1.1\r\n\r\n").repeat(2);
        assert_eq!(ask(&gate, &two), "");
    }
}

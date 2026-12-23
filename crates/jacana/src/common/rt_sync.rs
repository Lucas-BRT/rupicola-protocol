//! What the shared code needs from the runtime, blocking flavour. `rt_async` has the same
//! names; the shared code is written once, async-first, and this is where it blocks.

use crate::backend::tool::Tool;
use crate::session::CaptureError;
use std::io::{self, BufRead, BufReader, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

/// What a reader thread hands over: a message, the end of the stream, or a read error.
type Delivery = io::Result<Option<Vec<u8>>>;

/// Result of reading a delimited message from a child process with a timeout.
pub(crate) enum ReadMessage {
    Message(Vec<u8>),
    Timeout,
    Eof,
}

/// Reads up to the next `delimiter`, without it; `None` at the end of the stream.
fn read_delimited(stdout: &mut impl BufRead, delimiter: u8) -> Delivery {
    let mut message = Vec::new();
    if stdout.read_until(delimiter, &mut message)? == 0 {
        return Ok(None);
    }
    if message.last() == Some(&delimiter) {
        message.pop();
    }
    Ok(Some(message))
}

/// A process started for a session, with the pipes its command asked for. It is killed
/// when dropped.
pub(crate) struct Child {
    inner: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: Option<BufReader<std::process::ChildStdout>>,
    /// Messages from a thread that owns `stdout`, once a timed read has asked for one.
    pump: Option<Receiver<Delivery>>,
}

impl Child {
    /// Stops the process; there is nothing to do when it already ended.
    pub(crate) fn kill(&mut self) {
        let _ = self.inner.kill();
        let _ = self.inner.wait();
    }

    pub(crate) fn wait(&mut self) -> io::Result<ExitStatus> {
        self.inner.wait()
    }

    /// The process's id; `None` once it was seen to end.
    #[cfg(unix)]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the tokio child has no id once it ended"
    )]
    pub(crate) fn id(&self) -> Option<u32> {
        Some(self.inner.id())
    }

    /// Whether the process has already ended.
    pub(crate) fn has_exited(&mut self) -> bool {
        matches!(self.inner.try_wait(), Ok(Some(_)))
    }

    /// Whether both stdin and stdout are piped.
    pub(crate) const fn has_pipes(&self) -> bool {
        self.stdin.is_some() && self.stdout.is_some()
    }

    /// Writes `data` to the process's stdin and flushes it.
    pub(crate) fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        stdin.write_all(data)?;
        stdin.flush()
    }

    /// Closes the process's stdin.
    pub(crate) fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// Reads what the process wrote up to the next `delimiter`, without it; `None` at the end
    /// of the stream.
    #[allow(dead_code)]
    pub(crate) fn read_message(&mut self, delimiter: u8) -> io::Result<Option<Vec<u8>>> {
        if let Some(pump) = &self.pump {
            return pump.recv().unwrap_or(Ok(None));
        }
        let stdout = self
            .stdout
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        read_delimited(stdout, delimiter)
    }

    /// Reads one `delimiter`-terminated message, returning [`ReadMessage::Timeout`] if `timeout`
    /// elapses first.
    ///
    /// A blocking pipe cannot be read with a deadline, so the first call hands `stdout` to a
    /// thread that reads messages for the rest of the child's life; it ends when the child does.
    /// Use the same `delimiter` on every call.
    pub(crate) fn read_message_timeout(
        &mut self,
        delimiter: u8,
        timeout: Duration,
    ) -> io::Result<ReadMessage> {
        if self.pump.is_none() {
            let mut stdout = self
                .stdout
                .take()
                .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
            let (deliver, pump) = mpsc::channel();
            thread::spawn(move || {
                loop {
                    let delivery = read_delimited(&mut stdout, delimiter);
                    let last = !matches!(delivery, Ok(Some(_)));
                    if deliver.send(delivery).is_err() || last {
                        break;
                    }
                }
            });
            self.pump = Some(pump);
        }
        let Some(pump) = &self.pump else {
            return Ok(ReadMessage::Eof);
        };
        match pump.recv_timeout(timeout) {
            Ok(Ok(Some(message))) => Ok(ReadMessage::Message(message)),
            Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => Ok(ReadMessage::Eof),
            Ok(Err(error)) => Err(error),
            Err(RecvTimeoutError::Timeout) => Ok(ReadMessage::Timeout),
        }
    }

    /// Reads one line from the process's stdout; `None` at the end of the stream.
    pub(crate) fn read_line(&mut self) -> io::Result<Option<String>> {
        let stdout = self
            .stdout
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        let mut line = String::new();
        Ok((stdout.read_line(&mut line)? > 0).then_some(line))
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Runs, waits and touches files the blocking way.
pub(crate) struct Runtime;

impl Runtime {
    pub(crate) fn spawn(mut command: Command) -> io::Result<Child> {
        let mut inner = command.spawn()?;
        Ok(Child {
            stdin: inner.stdin.take(),
            stdout: inner.stdout.take().map(BufReader::new),
            pump: None,
            inner,
        })
    }

    pub(crate) fn status(mut command: Command) -> io::Result<ExitStatus> {
        command.status()
    }

    pub(crate) fn output(mut command: Command) -> io::Result<Output> {
        command.output()
    }

    pub(crate) fn sleep(ms: u64) {
        thread::sleep(Duration::from_millis(ms));
    }

    /// Whether `tool` is on `PATH`.
    pub(crate) fn is_available(tool: Tool<'_>) -> bool {
        tool.probe().status().is_ok_and(|status| status.success())
    }

    /// Resolves `tool` on `PATH` when available.
    pub(crate) fn resolve_tool(tool: Tool<'_>) -> Option<std::path::PathBuf> {
        let output = tool.locate().output().ok()?;
        if !output.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!path.is_empty()).then(|| std::path::PathBuf::from(path))
    }

    /// # Errors
    ///
    /// An environment error naming the program when it is not on `PATH`.
    pub(crate) fn require(tool: Tool<'_>) -> Result<(), CaptureError> {
        if Self::is_available(tool) {
            Ok(())
        } else {
            Err(tool.missing())
        }
    }

    /// Whether something accepts connections at `address`, trying for `timeout_ms`.
    pub(crate) fn connects(address: SocketAddr, timeout_ms: u64) -> bool {
        TcpStream::connect_timeout(&address, Duration::from_millis(timeout_ms)).is_ok()
    }

    /// Resolves `host:port` to its IP addresses.
    pub(crate) fn lookup_ips(host: &str, port: u16) -> Result<Vec<std::net::IpAddr>, CaptureError> {
        use std::net::ToSocketAddrs as _;
        let addrs = (host, port).to_socket_addrs().map_err(|err| {
            CaptureError::target(format!("failed to resolve host `{host}`: {err}"))
        })?;
        Ok(addrs.map(|addr| addr.ip()).collect())
    }

    pub(crate) fn create_dir_all(path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    pub(crate) fn remove_dir_all(path: &Path) -> io::Result<()> {
        std::fs::remove_dir_all(path)
    }

    #[cfg(unix)]
    pub(crate) fn remove_file(path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    pub(crate) fn rename(from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    pub(crate) fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
        std::fs::write(path, contents)
    }

    pub(crate) fn exists(path: &Path) -> bool {
        path.exists()
    }

    pub(crate) fn is_file(path: &Path) -> bool {
        path.is_file()
    }

    /// Whether `path` is a file with something in it.
    #[cfg(unix)]
    pub(crate) fn has_content(path: &Path) -> bool {
        path.metadata().is_ok_and(|metadata| metadata.len() > 0)
    }

    /// The names of the entries of `dir`; empty when it cannot be read.
    pub(crate) fn file_names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()
    }

    /// Restricts `path` to its owner (mode 0700 on Unix).
    pub(crate) fn set_private(path: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Ok(())
        }
    }

    /// A new file at `path`, as the stdout or stderr of a process.
    pub(crate) fn log_file(path: &Path) -> io::Result<Stdio> {
        std::fs::File::create(path).map(Stdio::from)
    }

    #[allow(dead_code)]
    pub(crate) fn read_to_string(path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }
}

/// Blocking TCP connection used by the `WebSocket` CDP transport.
pub(crate) struct TcpConnection {
    stream: TcpStream,
}

impl TcpConnection {
    pub(crate) fn connect(host: &str, port: u16) -> io::Result<Self> {
        let stream = TcpStream::connect((host, port))?;
        let _ = stream.set_nodelay(true);
        Ok(Self { stream })
    }

    pub(crate) fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.stream.write_all(data)?;
        self.stream.flush()
    }

    pub(crate) fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use std::io::Read as _;
        self.stream.set_read_timeout(None)?;
        self.stream.read(buf)
    }

    #[cfg_attr(unix, allow(dead_code))]
    pub(crate) fn read_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> io::Result<Option<usize>> {
        use std::io::Read as _;
        self.stream.set_read_timeout(Some(timeout))?;
        let res = self.stream.read(buf);
        let _ = self.stream.set_read_timeout(None);
        match res {
            Ok(n) => Ok(Some(n)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A shell that writes `a`, `b`, a pause, then `c`, each ended by a NUL byte.
    fn slow_writer() -> Command {
        let mut command = Command::new("sh");
        command
            .args(["-c", r"printf 'a\0b\0'; sleep 0.4; printf 'c\0'"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        command
    }

    fn message(read: ReadMessage) -> Option<Vec<u8>> {
        match read {
            ReadMessage::Message(bytes) => Some(bytes),
            ReadMessage::Timeout | ReadMessage::Eof => None,
        }
    }

    #[test]
    fn timed_reads_return_messages_then_time_out_then_end() {
        let mut child = Runtime::spawn(slow_writer()).unwrap();
        let wait = Duration::from_secs(5);
        assert_eq!(
            message(child.read_message_timeout(0, wait).unwrap()),
            Some(b"a".to_vec())
        );
        assert_eq!(
            message(child.read_message_timeout(0, wait).unwrap()),
            Some(b"b".to_vec())
        );
        // `c` is 400 ms away, so a short wait must give up without losing it.
        assert!(matches!(
            child
                .read_message_timeout(0, Duration::from_millis(50))
                .unwrap(),
            ReadMessage::Timeout
        ));
        assert_eq!(
            message(child.read_message_timeout(0, wait).unwrap()),
            Some(b"c".to_vec())
        );
        assert!(matches!(
            child.read_message_timeout(0, wait).unwrap(),
            ReadMessage::Eof
        ));
        assert_eq!(child.read_message(0).unwrap(), None);
    }
}

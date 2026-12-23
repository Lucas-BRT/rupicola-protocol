//! Processes, pipes, files and sockets, as the sessions use them.

use crate::session::CaptureError;
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, Read, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Longest a tool that answers a question or does one small thing may run.
pub(crate) const TOOL_LIMIT: Duration = Duration::from_mins(1);
/// Longest a program that works through a whole clip, or runs a model, may run.
pub(crate) const WORK_LIMIT: Duration = Duration::from_mins(15);
/// Longest pause between two looks at a process that has to end.
const EXIT_POLL_MAX: Duration = Duration::from_millis(10);
/// Longest wait for the rest of the output of a process that ended. Something it started may
/// hold the pipe open for good.
const DRAIN_GRACE: Duration = Duration::from_secs(2);
/// Names tried for a private directory before giving up.
const PRIVATE_DIR_TRIES: u32 = 16;

/// Waits for `child` to end, and kills it when `limit` passes first.
///
/// # Errors
///
/// [`io::ErrorKind::TimedOut`] when it had to be killed.
fn wait_within(child: &mut std::process::Child, limit: Duration) -> io::Result<ExitStatus> {
    let deadline = Instant::now() + limit;
    let mut pause = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("stopped because it did not end within {limit:?}"),
            ));
        }
        thread::sleep(pause);
        pause = (pause * 2).min(EXIT_POLL_MAX);
    }
}

/// Collects what a process writes to a pipe, on a thread of its own.
pub(crate) struct Drain {
    data: Arc<Mutex<Vec<u8>>>,
    ended: Receiver<()>,
}

impl Drain {
    fn start(pipe: Option<impl Read + Send + 'static>) -> Self {
        let data = Arc::new(Mutex::new(Vec::new()));
        let (end, ended) = mpsc::channel::<()>();
        if let Some(mut pipe) = pipe {
            let data = Arc::clone(&data);
            thread::spawn(move || {
                // Dropped when the pipe ends, which is what tells the other side.
                let _end = end;
                let mut chunk = [0; 16 * 1024];
                while let Ok(read @ 1..) = pipe.read(&mut chunk) {
                    data.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .extend_from_slice(&chunk[..read]);
                }
            });
        }
        Self { data, ended }
    }

    /// What arrived since the last time, once the pipe ended or `deadline` passed.
    pub(crate) fn wait(&self, deadline: Instant) -> Vec<u8> {
        let _ = self
            .ended
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        std::mem::take(&mut *self.data.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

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

    /// Waits for the process to end, and kills it when `limit` passes first.
    pub(crate) fn wait_within(&mut self, limit: Duration) -> io::Result<ExitStatus> {
        wait_within(&mut self.inner, limit)
    }

    /// The process's id.
    #[cfg(unix)]
    pub(crate) fn id(&self) -> u32 {
        self.inner.id()
    }

    /// The process's handle, which is valid for as long as this is alive.
    #[cfg(windows)]
    pub(crate) fn handle(&self) -> std::os::windows::io::RawHandle {
        std::os::windows::io::AsRawHandle::as_raw_handle(&self.inner)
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

    /// The process's stdout, to read it some other way than [`Self::read_message_timeout`].
    pub(crate) fn take_stdout(&mut self) -> Option<BufReader<std::process::ChildStdout>> {
        self.stdout.take()
    }

    /// Collects the process's stderr from now on.
    pub(crate) fn drain_stderr(&mut self) -> Drain {
        Drain::start(self.inner.stderr.take())
    }

    /// Closes the process's stdin.
    pub(crate) fn close_stdin(&mut self) {
        self.stdin = None;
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

    /// Runs `command`, for as long as [`TOOL_LIMIT`]; returns how it ended.
    pub(crate) fn status(command: Command) -> io::Result<ExitStatus> {
        Self::status_within(command, TOOL_LIMIT)
    }

    pub(crate) fn status_within(mut command: Command, limit: Duration) -> io::Result<ExitStatus> {
        // The program must not take what is meant for the one that runs the capture.
        let mut child = command.stdin(Stdio::null()).spawn()?;
        wait_within(&mut child, limit)
    }

    /// Runs `command`, for as long as [`TOOL_LIMIT`]; returns what it wrote.
    pub(crate) fn output(command: Command) -> io::Result<Output> {
        Self::output_within(command, TOOL_LIMIT)
    }

    pub(crate) fn output_within(mut command: Command, limit: Duration) -> io::Result<Output> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = Drain::start(child.stdout.take());
        let stderr = Drain::start(child.stderr.take());
        let status = wait_within(&mut child, limit)?;
        let deadline = Instant::now() + DRAIN_GRACE;
        Ok(Output {
            status,
            stdout: stdout.wait(deadline),
            stderr: stderr.wait(deadline),
        })
    }

    pub(crate) fn sleep(ms: u64) {
        thread::sleep(Duration::from_millis(ms));
    }

    /// The program called `name`: the first one on `PATH`, or `name` itself when it is a path.
    pub(crate) fn find_program(name: impl AsRef<OsStr>) -> Option<PathBuf> {
        Self::find_program_in(name.as_ref(), &std::env::var_os("PATH")?)
    }

    fn find_program_in(name: &OsStr, folders: &OsStr) -> Option<PathBuf> {
        let mut file = name.to_owned();
        // As `Command` does on Windows, where programs are called without their extension.
        if Path::new(name).extension().is_none() {
            file.push(std::env::consts::EXE_SUFFIX);
        }
        if Path::new(name).components().count() > 1 {
            return Self::is_program(Path::new(&file)).then(|| file.into());
        }
        std::env::split_paths(folders)
            .map(|folder| folder.join(&file))
            .find(|path| Self::is_program(path))
    }

    /// Whether `path` is a file this system would run.
    fn is_program(path: &Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            path.metadata()
                .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        path.is_file()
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

    /// A new directory for temporary files that only its owner can open.
    ///
    /// Everyone can write where it goes, so a directory that is already there may be someone
    /// else's and is never used. On Windows the temporary directory is the user's own.
    pub(crate) fn private_dir() -> io::Result<PathBuf> {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::SystemTime;
        static COUNT: AtomicU32 = AtomicU32::new(0);
        for _ in 0..PRIVATE_DIR_TRIES {
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.subsec_nanos());
            let dir = std::env::temp_dir().join(format!(
                "jacana-{}-{}-{nanos:x}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::Relaxed)
            ));
            let builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                let mut builder = builder;
                std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
                builder
            };
            match builder.create(&dir) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
                Ok(()) => return Ok(dir),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// Restricts `path` to its owner (mode 0700).
    #[cfg(unix)]
    pub(crate) fn set_private(path: &Path) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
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

    pub(crate) fn read_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> io::Result<Option<usize>> {
        use std::io::Read as _;
        self.stream.set_read_timeout(Some(timeout))?;
        let res = self.stream.read(buf);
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
    }

    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    const SHORT: Duration = Duration::from_millis(200);
    /// Far less than the scripts below would take.
    const PROMPT: Duration = Duration::from_secs(10);

    #[test]
    fn a_program_that_hangs_is_stopped_at_its_limit() {
        for run in [
            |command| Runtime::output_within(command, SHORT).map(|_| ()),
            |command| Runtime::status_within(command, SHORT).map(|_| ()),
        ] {
            let started = Instant::now();
            let error = run(shell("exec sleep 60")).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            assert!(started.elapsed() < PROMPT);
        }
    }

    #[test]
    fn a_program_is_found_by_its_name_or_its_path() {
        let folders = OsStr::new("/nowhere:/etc:/usr/bin:/bin");
        let find = |name: &str| Runtime::find_program_in(OsStr::new(name), folders);
        let shell = find("sh").unwrap();
        assert!(shell.is_absolute() && shell.ends_with("sh"));
        assert_eq!(find(shell.to_str().unwrap()), Some(shell));
        // In `/etc`, but not a program.
        assert_eq!(find("passwd").filter(|path| path.starts_with("/etc")), None);
        assert_eq!(find("/etc/passwd"), None);
        assert_eq!(find("no-such-program"), None);
    }

    #[test]
    fn output_larger_than_a_pipe_arrives_whole() {
        let output = Runtime::output(shell("head -c 3000000 /dev/zero; echo no >&2")).unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout.len(), 3_000_000);
        assert_eq!(output.stderr, b"no\n");
    }

    #[test]
    fn a_process_left_behind_does_not_hold_the_output_back() {
        let started = Instant::now();
        let output = Runtime::output(shell("echo done; sleep 60 & echo $! >&2")).unwrap();
        assert_eq!(output.stdout, b"done\n");
        assert!(started.elapsed() < PROMPT);
        let left = String::from_utf8(output.stderr).unwrap();
        let _ = Command::new("kill").arg(left.trim()).status();
    }

    #[test]
    fn private_directories_are_new_and_closed_to_others() {
        use std::os::unix::fs::PermissionsExt as _;
        let [one, two] = [0; 2].map(|_| Runtime::private_dir().unwrap());
        assert_ne!(one, two);
        for dir in [one, two] {
            let mode = dir.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            std::fs::remove_dir(dir).unwrap();
        }
    }
}

//! The side of [`crate::RemoteBackend`] that captures.

use crate::common::remote::{AGENT_VERSION, Greeting, Reply, Request};
use crate::common::runtime::Runtime;
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::session::CaptureError;
use jacana_protocol::{read_ndjson, write_ndjson};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::hash::{BuildHasher as _, Hasher as _};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// The file that tells [`join`] where [`listen`] is.
const RENDEZVOUS_FILE: &str = "jacana-agent.json";
/// Folders only the user can open, by the environment variable that names them.
const PRIVATE_DIRS: [&str; 2] = if cfg!(windows) {
    ["LOCALAPPDATA", "USERPROFILE"]
} else {
    ["XDG_RUNTIME_DIR", "HOME"]
};
/// Longest a program that connects gets to show the token.
const TOKEN_LIMIT: Duration = Duration::from_secs(5);
/// Longest line read before a client has shown it.
const MAX_TOKEN_BYTES: u64 = 256;

/// A session that is being served, and the folder its files pass through.
struct Served {
    session: Box<dyn CaptureSession>,
    dir: Scratch,
}

/// A folder only this user can open, removed with everything in it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = Runtime::remove_dir_all(&self.0);
    }
}

/// Captures with `backend` for a [`crate::RemoteBackend`] whose requests come from `input`,
/// until it hangs up. Nothing else may be written to `output`.
///
/// Whoever writes to `input` can start programs as the user that runs this.
///
/// # Errors
///
/// Fails when `input` or `output` does, or a request is malformed. What goes wrong with a
/// capture is reported to the client instead.
pub fn serve(
    backend: &dyn CaptureBackend,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let greeting = Greeting {
        jacana_agent: AGENT_VERSION,
        backend: backend.id().to_owned(),
        capabilities: backend.capabilities(),
    };
    write_ndjson(&mut output, &greeting)?;
    let mut served = None;
    while let Some(request) = read_ndjson(&mut input)? {
        let (mut reply, file) = answer(backend, &mut served, request).unwrap_or_else(|error| {
            let failed = Reply {
                error: Some(error),
                ..Reply::default()
            };
            (failed, None)
        });
        let Some(path) = file else {
            write_ndjson(&mut output, &reply)?;
            continue;
        };
        let file = File::open(&path)?;
        let length = file.metadata()?.len();
        reply.bytes = Some(length);
        write_ndjson(&mut output, &reply)?;
        if io::copy(&mut file.take(length), &mut output)? < length {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        output.flush()?;
        let _ = Runtime::remove_file(&path);
    }
    Ok(())
}

/// Does what `request` asks. Returns the reply, and the file that goes with it.
fn answer(
    backend: &dyn CaptureBackend,
    served: &mut Option<Served>,
    request: Request,
) -> Result<(Reply, Option<PathBuf>), CaptureError> {
    if let Request::Start {
        target,
        environment,
    } = request
    {
        if served.is_some() {
            return Err(CaptureError::environment("a session is already running"));
        }
        let dir = Runtime::private_dir()
            .map(Scratch)
            .map_err(|e| CaptureError::environment(format!("create a private folder: {e}")))?;
        let session = backend.start(&target, &environment, &dir.0)?;
        let reply = Reply {
            effective_environment: session.effective_environment(),
            ..Reply::default()
        };
        *served = Some(Served { session, dir });
        return Ok((reply, None));
    }
    if matches!(request, Request::Finish) {
        if let Some(Served { session, dir }) = served.take() {
            session.finish()?;
            drop(dir);
        }
        return Ok((Reply::default(), None));
    }
    let session = served
        .as_mut()
        .map(|served| served.session.as_mut())
        .ok_or_else(|| CaptureError::environment("no session is running"))?;
    let mut reply = Reply::default();
    let mut file = None;
    match request {
        Request::Start { .. } | Request::Finish => {}
        Request::Perform { action } => session.perform(&action)?,
        Request::WaitFor { condition } => session.wait_for(&condition)?,
        Request::Observe => reply.snapshot = Some(session.observe()?),
        Request::Screenshot { id, full_page } => {
            let checkpoint = if full_page {
                session.screenshot_full_page(&id)?
            } else {
                session.screenshot(&id)?
            };
            reply.snapshot = checkpoint.snapshot;
            reply.timing = checkpoint.timing;
            reply.effective_environment = session.effective_environment();
            file = Some(checkpoint.png);
        }
        Request::StartRecording => session.start_recording()?,
        Request::StopRecording { id } => {
            let clip = session.stop_recording(&id)?;
            reply.telemetry = clip.telemetry;
            file = Some(clip.mp4);
        }
    }
    Ok((reply, file))
}

/// Where [`listen`] listens, and what it wants to hear first.
#[derive(Deserialize, Serialize)]
struct Rendezvous {
    port: u16,
    token: String,
}

impl Rendezvous {
    fn path() -> io::Result<PathBuf> {
        PRIVATE_DIRS
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .find(|dir| dir.is_absolute())
            .map(|dir| dir.join(RENDEZVOUS_FILE))
            .ok_or_else(|| {
                let wanted = PRIVATE_DIRS.join(" nor ");
                io::Error::new(io::ErrorKind::NotFound, format!("neither {wanted} is set"))
            })
    }

    /// Writes the file anew, so that it never has the permissions of an older one.
    fn publish(&self, path: &Path) -> io::Result<()> {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        write_ndjson(&mut options.open(path)?, self)
    }
}

/// 128 bits nobody can guess: the standard library seeds its hash maps from the system's random
/// numbers.
fn token() -> String {
    let word = || std::hash::RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", word(), word())
}

/// Serves `backend` to the programs of this user that [`join`], one thread for each, for as long
/// as this one runs.
///
/// This is for a session that `ssh` does not reach: on Windows and macOS a remote shell cannot
/// see the desktop. Run this one from the desktop, and [`join`] through `ssh`.
///
/// # Errors
///
/// Fails when it cannot listen or write down where.
pub fn listen(backend: &dyn CaptureBackend) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let rendezvous = Rendezvous {
        port: listener.local_addr()?.port(),
        token: token(),
    };
    rendezvous.publish(&Rendezvous::path()?)?;
    let token = rendezvous.token.as_str();
    thread::scope(|scope| {
        for stream in listener.incoming() {
            let stream = stream?;
            scope.spawn(move || {
                // Someone who hangs up, or does not know the token, is no concern of the others.
                let _ = welcome(backend, stream, token);
            });
        }
        Ok(())
    })
}

/// Serves whoever is on `stream`, once it shows the token.
fn welcome(backend: &dyn CaptureBackend, stream: TcpStream, token: &str) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(TOKEN_LIMIT))?;
    let mut input = BufReader::new(stream.try_clone()?);
    let mut shown = String::new();
    input.by_ref().take(MAX_TOKEN_BYTES).read_line(&mut shown)?;
    if shown.trim_end() != token {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    stream.set_read_timeout(None)?;
    serve(backend, input, stream)
}

/// Connects this program's stdin and stdout to the agent of the same user that is
/// [`listen`]ing on this machine, until either side ends.
///
/// # Errors
///
/// Fails when there is no such agent or the connection breaks.
pub fn join() -> io::Result<()> {
    let path = Rendezvous::path()?;
    let file = File::open(&path).map_err(|error| {
        let path = path.display();
        io::Error::new(
            error.kind(),
            format!("{path}: {error}; is `jacana-agent listen` running?"),
        )
    })?;
    let rendezvous: Rendezvous = read_ndjson(&mut BufReader::new(file))?
        .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, rendezvous.port))?;
    stream.set_nodelay(true)?;
    writeln!(stream, "{}", rendezvous.token)?;
    let mut requests = stream.try_clone()?;
    // This thread may never end, because stdin may not; the program ends without it.
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin(), &mut requests);
        let _ = requests.shutdown(Shutdown::Write);
    });
    let mut output = io::stdout();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        output.write_all(&chunk[..read])?;
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_long_and_never_the_same() {
        let [one, two] = [0; 2].map(|_| token());
        assert_eq!(one.len(), 32);
        assert_ne!(one, two);
        assert_ne!(one[..16], one[16..]);
    }
}

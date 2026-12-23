//! A backend of another machine, or of another session of this one, through its `jacana-agent`.
//!
//! The client runs a command, usually `ssh`, whose stdin and stdout lead to the agent. The agent
//! greets first. Then each request is one line of JSON and gets one line of JSON back; a reply
//! that names a number of `bytes` is followed by them, a screenshot or a clip.

use crate::backend::artifacts::Artifacts;
use crate::common::runtime::{Child, Drain, Runtime, TOOL_LIMIT, WORK_LIMIT};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::session::{
    Capabilities, CaptureError, CaptureTiming, Checkpoint, Clip, ClipTelemetry,
    EffectiveEnvironment, Environment, Target, WaitCondition,
};
use jacana_protocol::{UiAction, UiSnapshot, read_ndjson, write_ndjson};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

/// Version of what the two sides say to each other. They must be equal.
pub(crate) const AGENT_VERSION: u32 = 1;
/// Lines a login shell may print before the agent greets.
const LINES_BEFORE_GREETING: usize = 200;
/// The longest line looked at for the greeting.
const MAX_GREETING_BYTES: u64 = 64 * 1024;
/// The largest file an agent may send.
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Longest the agent gets to clean up once it is hung up on.
const GOODBYE_LIMIT: Duration = Duration::from_secs(10);
/// How long to wait for the reason of a command that ended.
const REASON_GRACE: Duration = Duration::from_millis(500);
/// The most of what the command said that an error repeats.
const MAX_REASON_BYTES: usize = 512;

/// The first line of an agent.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) struct Greeting {
    pub(crate) jacana_agent: u32,
    pub(crate) backend: String,
    pub(crate) capabilities: Capabilities,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub(crate) enum Request {
    Start {
        target: Target,
        environment: Environment,
    },
    Perform {
        action: UiAction,
    },
    WaitFor {
        condition: WaitCondition,
    },
    Observe,
    Screenshot {
        id: String,
        full_page: bool,
    },
    StartRecording,
    StopRecording {
        id: String,
    },
    Finish,
}

/// What became of a request; only what it asked for is set.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Reply {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<CaptureError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) snapshot: Option<UiSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) timing: Option<CaptureTiming>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) telemetry: Option<ClipTelemetry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) effective_environment: Option<EffectiveEnvironment>,
    /// Length of the file that follows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bytes: Option<u64>,
}

/// A backend that runs somewhere else: on a virtual machine, on a computer with another
/// operating system, or in the desktop session of a server.
///
/// ```no_run
/// # fn main() -> Result<(), jacana::session::CaptureError> {
/// let backend = jacana::RemoteBackend::connect("ssh", &["my-vm", "jacana-agent", "web-firefox"])?;
/// # Ok(())
/// # }
/// ```
///
/// Targets are opened there: a program is one of that machine, and `localhost` is that machine.
/// Screenshots and clips come back to this one.
#[derive(Clone, Debug)]
pub struct RemoteBackend {
    command: String,
    args: Vec<String>,
    agent: String,
    capabilities: Capabilities,
}

impl RemoteBackend {
    /// Runs `command`, which has to end up in a `jacana-agent`, and asks what it can do. Each
    /// session runs it again.
    ///
    /// # Errors
    ///
    /// An environment error when the command does not lead to an agent of this version.
    pub fn connect(command: impl Into<String>, args: &[&str]) -> Result<Self, CaptureError> {
        let command = command.into();
        let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let (_, greeting) = Link::open(&command, &args)?;
        Ok(Self {
            command,
            args,
            agent: greeting.backend,
            capabilities: greeting.capabilities,
        })
    }

    /// The id of the backend the agent captures with.
    #[must_use]
    pub fn agent_backend(&self) -> &str {
        &self.agent
    }
}

impl CaptureBackend for RemoteBackend {
    fn id(&self) -> &'static str {
        "remote"
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        Runtime::create_dir_all(out)
            .map_err(|e| CaptureError::environment(format!("create {}: {e}", out.display())))?;
        let (link, _) = Link::open(&self.command, &self.args)?;
        let mut session = RemoteSession {
            link,
            artifacts: Artifacts::new(out),
            effective_environment: None,
        };
        session.ask(&Request::Start {
            target: target.clone(),
            environment: environment.clone(),
        })?;
        Ok(Box::new(session))
    }
}

/// What the agent sent: its reply and the file after it.
type Delivery = io::Result<(Reply, Vec<u8>)>;

/// The command that leads to an agent.
struct Link {
    child: Child,
    said: Drain,
    replies: Receiver<Delivery>,
}

impl Link {
    fn open(command: &str, args: &[String]) -> Result<(Self, Greeting), CaptureError> {
        let mut start = Command::new(command);
        start
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Runtime::spawn(start)
            .map_err(|e| CaptureError::environment(format!("run {command}: {e}")))?;
        let said = child.drain_stderr();
        let mut stdout = child
            .take_stdout()
            .ok_or_else(|| CaptureError::environment("the command has no stdout"))?;
        let (greet, greeted) = mpsc::channel();
        let (deliver, replies) = mpsc::channel();
        // A pipe cannot be read with a deadline, so a thread reads it; it ends with the command.
        thread::spawn(move || {
            let greeting = read_greeting(&mut stdout);
            let mut goes_on = greeting.is_ok();
            let _ = greet.send(greeting);
            while goes_on {
                let delivery = read_reply(&mut stdout);
                goes_on = delivery.is_ok();
                goes_on &= deliver.send(delivery).is_ok();
            }
        });
        let greeting = greeted.recv_timeout(TOOL_LIMIT);
        let link = Self {
            child,
            said,
            replies,
        };
        let greeting = match greeting {
            Ok(Ok(greeting)) => greeting,
            Ok(Err(error)) => return Err(link.broken(&format!("no jacana-agent: {error}"))),
            Err(_) => return Err(link.broken("no jacana-agent answered in time")),
        };
        if greeting.jacana_agent == AGENT_VERSION {
            Ok((link, greeting))
        } else {
            Err(CaptureError::environment(format!(
                "the agent speaks version {} and this jacana speaks {AGENT_VERSION}: install the same version on both",
                greeting.jacana_agent
            )))
        }
    }

    /// The error of a command that stopped answering, with what it said about it.
    fn broken(&self, what: &str) -> CaptureError {
        let said = self.said.wait(Instant::now() + REASON_GRACE);
        let said = String::from_utf8_lossy(&said);
        let said = said.trim();
        let mut from = said.len().saturating_sub(MAX_REASON_BYTES);
        while !said.is_char_boundary(from) {
            from += 1;
        }
        CaptureError::environment(if said.is_empty() {
            what.to_owned()
        } else {
            format!("{what}; the command said: {}", &said[from..])
        })
    }

    fn ask(&mut self, request: &Request) -> Result<(Reply, Vec<u8>), CaptureError> {
        let mut line = Vec::new();
        write_ndjson(&mut line, request)
            .map_err(|e| CaptureError::environment(format!("write to the agent: {e}")))?;
        if let Err(error) = self.child.write(&line) {
            return Err(self.broken(&format!("write to the agent: {error}")));
        }
        let limit = match request {
            Request::Perform {
                action: UiAction::WaitMs { ms },
            }
            | Request::WaitFor {
                condition: WaitCondition::Delay { ms },
            } => WORK_LIMIT.saturating_add(Duration::from_millis(*ms)),
            _ => WORK_LIMIT,
        };
        let (reply, file) = match self.replies.recv_timeout(limit) {
            Ok(Ok(delivery)) => delivery,
            Ok(Err(error)) => return Err(self.broken(&format!("read from the agent: {error}"))),
            Err(_) => return Err(self.broken("the agent stopped answering")),
        };
        reply.error.map_or(Ok(()), Err)?;
        Ok((
            Reply {
                error: None,
                ..reply
            },
            file,
        ))
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // The agent closes its application when its input ends, so give it the time to.
        self.child.close_stdin();
        let _ = self.child.wait_within(GOODBYE_LIMIT);
    }
}

/// Reads up to the agent's greeting, past what a login shell prints.
fn read_greeting(stdout: &mut impl BufRead) -> io::Result<Greeting> {
    for _ in 0..LINES_BEFORE_GREETING {
        let mut line = Vec::new();
        let mut start = stdout.by_ref().take(MAX_GREETING_BYTES);
        if start.read_until(b'\n', &mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if let Ok(greeting) = serde_json::from_slice(&line) {
            return Ok(greeting);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "the command prints something else",
    ))
}

fn read_reply(stdout: &mut impl BufRead) -> Delivery {
    let reply: Reply =
        read_ndjson(stdout)?.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
    let length = reply.bytes.unwrap_or(0);
    if length > MAX_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a file of {length} bytes is too large"),
        ));
    }
    let mut file = Vec::new();
    if u64::try_from(stdout.by_ref().take(length).read_to_end(&mut file)?).unwrap_or(0) < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok((reply, file))
}

struct RemoteSession {
    link: Link,
    artifacts: Artifacts,
    effective_environment: Option<EffectiveEnvironment>,
}

impl RemoteSession {
    fn ask(&mut self, request: &Request) -> Result<(Reply, Vec<u8>), CaptureError> {
        let (reply, file) = self.link.ask(request)?;
        if reply.effective_environment.is_some() {
            self.effective_environment
                .clone_from(&reply.effective_environment);
        }
        Ok((reply, file))
    }

    /// Asks for something that comes with a file, and keeps the file at `path`.
    fn fetch(&mut self, request: &Request, path: &Path) -> Result<Reply, CaptureError> {
        let (reply, file) = self.ask(request)?;
        if file.is_empty() {
            return Err(CaptureError::environment("the agent sent no file"));
        }
        Runtime::write(path, &file)
            .map_err(|e| CaptureError::environment(format!("write {}: {e}", path.display())))?;
        Ok(reply)
    }

    fn shoot(&mut self, id: &str, full_page: bool) -> Result<Checkpoint, CaptureError> {
        let png = self.artifacts.png(id)?;
        let request = Request::Screenshot {
            id: id.to_owned(),
            full_page,
        };
        let reply = self.fetch(&request, &png)?;
        Ok(Checkpoint {
            id: id.to_owned(),
            png,
            snapshot: reply.snapshot,
            som_png: None,
            som_marks: None,
            timing: reply.timing,
        })
    }
}

impl CaptureSession for RemoteSession {
    fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
        let action = action.clone();
        self.ask(&Request::Perform { action }).map(|_| ())
    }

    fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
        let condition = condition.clone();
        self.ask(&Request::WaitFor { condition }).map(|_| ())
    }

    fn observe(&mut self) -> Result<UiSnapshot, CaptureError> {
        self.ask(&Request::Observe)?
            .0
            .snapshot
            .ok_or_else(|| CaptureError::environment("the agent sent no tree"))
    }

    fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        self.shoot(id, false)
    }

    fn screenshot_full_page(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        self.shoot(id, true)
    }

    fn start_recording(&mut self) -> Result<(), CaptureError> {
        self.ask(&Request::StartRecording).map(|_| ())
    }

    fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
        let mp4 = self.artifacts.mp4(id)?;
        let reply = self.fetch(&Request::StopRecording { id: id.to_owned() }, &mp4)?;
        Ok(Clip {
            id: id.to_owned(),
            mp4,
            telemetry: reply.telemetry,
        })
    }

    fn effective_environment(&self) -> Option<EffectiveEnvironment> {
        self.effective_environment.clone()
    }

    fn finish(mut self: Box<Self>) -> Result<(), CaptureError> {
        self.ask(&Request::Finish).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_greeting_is_found_after_what_a_shell_prints() {
        let greeting = Greeting {
            jacana_agent: AGENT_VERSION,
            backend: "web-firefox".to_owned(),
            capabilities: Capabilities::default(),
        };
        let mut said = b"Welcome!\n{\"last-login\": 1}\n\n".to_vec();
        write_ndjson(&mut said, &greeting).unwrap();
        said.extend_from_slice(b"rest");
        let mut said = said.as_slice();
        assert_eq!(read_greeting(&mut said).unwrap().backend, "web-firefox");
        assert_eq!(said, b"rest");
        assert!(read_greeting(&mut b"Permission denied\n".as_slice()).is_err());
        assert!(read_greeting(&mut "hi\n".repeat(1000).as_bytes()).is_err());
    }

    #[test]
    fn a_reply_comes_with_its_whole_file_or_not_at_all() {
        let mut said = b"{\"bytes\":3}\n\x00\n\xffnext".as_slice();
        let (reply, file) = read_reply(&mut said).unwrap();
        assert_eq!(
            (reply.bytes, file.as_slice()),
            (Some(3), &b"\x00\n\xff"[..])
        );
        assert_eq!(said, b"next");
        assert!(read_reply(&mut b"{\"bytes\":9}\nshort".as_slice()).is_err());
        let huge = format!("{{\"bytes\":{}}}\n", u64::MAX);
        assert!(read_reply(&mut huge.as_bytes()).is_err());
    }
}

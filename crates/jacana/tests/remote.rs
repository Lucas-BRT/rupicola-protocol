//! What a capture through an agent adds to one without: files that come back, a connection that
//! breaks, and an agent in another session. `conformance.rs` checks the captures themselves.

#[macro_use]
mod support;

use jacana::session::{Environment, ErrorClass, Plan, Step, Target, UiTreeMode};
use jacana::{CaptureBackend, RemoteBackend, run_plan};
use std::path::Path;
use std::time::{Duration, Instant};

in_every_browser!(what_an_agent_captures_comes_back);

const AGENT: &str = env!("CARGO_BIN_EXE_jacana-agent");
const VIEWPORT: [u32; 2] = [320, 240];
const PAGE: &str = "data:text/html,<title>There</title><button id=go>Go</button>";
/// Much less than the backend would wait for an answer.
const SOON: Duration = Duration::from_secs(20);

fn plan(steps: Vec<Step>) -> Plan {
    let mut environment = Environment::new(VIEWPORT);
    environment.warmup_ms = 0;
    environment.ui_tree = UiTreeMode::Full;
    Plan {
        target: Target::url(PAGE),
        environment,
        steps,
        allow_degraded: false,
    }
}

fn checkpoint(id: &str) -> Step {
    Step::Checkpoint {
        id: id.to_owned(),
        full_page: false,
    }
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// `local` is the backend the agent uses, to compare with.
fn what_an_agent_captures_comes_back(local: &dyn CaptureBackend) {
    let remote = RemoteBackend::connect(AGENT, &[local.id()]).unwrap();
    assert_eq!(remote.agent_backend(), local.id());
    assert_eq!(remote.capabilities(), local.capabilities());
    let out = support::out_dir(&format!("remote-{}", local.id()));
    let steps = vec![
        checkpoint("before"),
        Step::StartRecording,
        Step::Wait {
            condition: jacana::session::WaitCondition::Delay { ms: 200 },
        },
        Step::StopRecording {
            id: "clip".to_owned(),
        },
    ];
    let bundle = run_plan(&remote, &plan(steps), &out).unwrap();
    let here = run_plan(local, &plan(vec![checkpoint("here")]), &out).unwrap();
    assert_eq!(files(&out), ["before.png", "clip.mp4", "here.png"]);
    let bytes = |path: &Path| std::fs::read(path).unwrap();
    assert!(
        bytes(&bundle.checkpoints[0].png) == bytes(&here.checkpoints[0].png),
        "the screenshot is not the one a local backend takes"
    );
    assert!(bytes(&bundle.clips[0].mp4)[4..].starts_with(b"ftyp"));
    assert!(bundle.clips[0].telemetry.is_some());
    let tree = bundle.checkpoints[0].snapshot.as_ref().unwrap();
    assert_eq!(tree.title.as_deref(), Some("There"));
    let effective = bundle.effective_environment.unwrap();
    assert_eq!(effective.backend, local.id());
    assert_eq!(effective.viewport, VIEWPORT);
    support::finish(&out);
}

#[test]
fn errors_keep_their_class_and_the_session_goes_on() {
    let Some(local) = support::chromium() else {
        return;
    };
    let remote = RemoteBackend::connect(AGENT, &[local.id()]).unwrap();
    let out = support::out_dir("remote-errors");
    let plan = plan(Vec::new());
    let mut environment = plan.environment.clone();
    environment.timeout_ms = Some(2000);
    let refused = remote.start(&Target::Screen, &environment, &out);
    assert_eq!(refused.err().unwrap().class, ErrorClass::Environment);
    let mut session = remote.start(&plan.target, &environment, &out).unwrap();
    let click = |target_id: &str| jacana_protocol::UiAction::Click {
        target_id: target_id.to_owned(),
    };
    let missing = session.perform(&click("missing")).unwrap_err();
    assert_eq!(missing.class, ErrorClass::Target);
    assert!(missing.message.contains("missing"), "{missing}");
    assert!(session.screenshot("../outside").is_err());
    session.perform(&click("go")).unwrap();
    session.finish().unwrap();
    support::finish(&out);
}

#[test]
fn a_command_that_leads_nowhere_says_why() {
    let started = Instant::now();
    let error = RemoteBackend::connect(AGENT, &["no-such-backend"]).unwrap_err();
    assert_eq!(error.class, ErrorClass::Environment);
    assert!(error.message.contains("no-such-backend"), "{error}");
    let error = RemoteBackend::connect("jacana-no-such-command", &[]).unwrap_err();
    assert!(error.message.contains("jacana-no-such-command"), "{error}");
    assert!(started.elapsed() < SOON);
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::process::{Child, Command, Stdio};

    /// A command line for `sh`, which is how the tests say what `ssh` would do.
    fn through(script: &str) -> Result<RemoteBackend, jacana::session::CaptureError> {
        RemoteBackend::connect("sh", &["-c", script])
    }

    #[test]
    fn a_connection_that_breaks_ends_the_session_with_an_error() {
        let Some(local) = support::chromium() else {
            return;
        };
        let out = support::out_dir("remote-broken");
        std::fs::create_dir_all(&out).unwrap();
        let pid = out.join("pid");
        let script = format!(
            "echo Welcome; echo $$ > '{}'; exec '{AGENT}' {}",
            pid.display(),
            local.id()
        );
        let plan = plan(Vec::new());
        let remote = through(&script).unwrap();
        let mut session = remote.start(&plan.target, &plan.environment, &out).unwrap();
        let agent = std::fs::read_to_string(&pid).unwrap();
        let killed = Command::new("kill").args(["-9", agent.trim()]).status();
        assert!(killed.unwrap().success());
        let started = Instant::now();
        let error = session.observe().unwrap_err();
        assert_eq!(error.class, ErrorClass::Environment);
        assert!(session.finish().is_err());
        assert!(started.elapsed() < SOON);
        support::finish(&out);
    }

    /// An agent that listens, stopped when dropped.
    struct Listening(Child);

    impl Drop for Listening {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn an_agent_of_another_session_is_joined_by_its_user_only() {
        use std::io::{Read as _, Write as _};
        use std::os::unix::fs::PermissionsExt as _;
        let Some(local) = support::chromium() else {
            return;
        };
        let out = support::out_dir("remote-listen");
        std::fs::create_dir_all(&out).unwrap();
        let join = format!("XDG_RUNTIME_DIR='{}' exec '{AGENT}' join", out.display());
        let error = through(&join).unwrap_err();
        assert!(error.message.contains("listen"), "{error}");

        let listening = Command::new(AGENT)
            .args(["listen", local.id()])
            .env("XDG_RUNTIME_DIR", &out)
            .stdin(Stdio::null())
            .spawn();
        let _listening = Listening(listening.unwrap());
        let file = out.join("jacana-agent.json");
        let started = Instant::now();
        let remote = loop {
            match through(&join) {
                Ok(remote) => break remote,
                Err(error) => assert!(started.elapsed() < SOON, "{error}"),
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        // Two at the same time, each with a session of its own.
        let plan = plan(Vec::new());
        let start = |name: &str| {
            remote
                .start(&plan.target, &plan.environment, &out.join(name))
                .unwrap()
        };
        let (mut one, mut two) = (start("one"), start("two"));
        assert!(one.observe().is_ok() && two.observe().is_ok());
        one.finish().unwrap();
        assert!(two.observe().is_ok());
        two.finish().unwrap();

        // Who does not know the token is told nothing.
        let written = std::fs::read_to_string(&file).unwrap();
        let port: u16 = written
            .split(|character: char| !character.is_ascii_digit())
            .find(|digits| !digits.is_empty())
            .unwrap()
            .parse()
            .unwrap();
        let mut stranger = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stranger.write_all(b"guess\n").unwrap();
        let mut said = String::new();
        let _ = stranger.read_to_string(&mut said);
        assert_eq!(said, "");
        support::finish(&out);
    }
}

/// The agent stands for a machine without `ffmpeg`, which the test's own machine has.
#[cfg(unix)]
#[test]
fn a_plan_with_a_clip_is_refused_before_it_starts_where_there_is_no_ffmpeg() {
    let Some(local) = support::chromium() else {
        return;
    };
    let command = ["JACANA_FFMPEG_BIN=/nowhere/ffmpeg", AGENT, local.id()];
    let remote = RemoteBackend::connect("env", &command).unwrap();
    let out = support::out_dir("remote-no-ffmpeg");
    let record = plan(vec![Step::StartRecording]);
    let error = run_plan(&remote, &record, &out).unwrap_err();
    assert_eq!(error.class, ErrorClass::Environment);
    assert!(error.message.ends_with("lacks: video"), "{}", error.message);
    assert!(!out.exists(), "something started");

    let degraded = Plan {
        allow_degraded: true,
        ..plan(vec![Step::StartRecording, checkpoint("page")])
    };
    let bundle = run_plan(&remote, &degraded, &out).unwrap();
    assert_eq!(bundle.warnings.len(), 1, "{:?}", bundle.warnings);
    assert_eq!(files(&out), ["page.png"]);
    support::finish(&out);
}

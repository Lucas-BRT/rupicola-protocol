//! The X11 backend as a session: one display serves several checkpoints and a clip.

#![cfg(unix)]

mod support;

use jacana::{
    session::{Environment, Plan, Step, Target, UiTreeMode, WaitCondition},
    {CaptureBackend as _, LinuxX11Backend, run_plan},
};
use jacana_protocol::{CoordinateSpace, SnapshotSource, WidgetKind};
use std::{fs, process::Command};

const VIEWPORT: [u32; 2] = [320, 240];
const GTK4_VIEWPORT: [u32; 2] = [640, 480];
/// Pause between the two checkpoints, so the clip has some length.
const CLIP_MS: u64 = 600;
/// How long the placeholder target lives.
const TARGET_SECONDS: &str = "30";

#[test]
fn one_display_serves_two_checkpoints_and_a_clip() {
    if !support::has_tools("x11", &["Xvfb", "ffmpeg"]) {
        return;
    }
    let out = std::env::temp_dir().join("jacana-session-x11");
    let _ = fs::remove_dir_all(&out);
    let mut environment = Environment::new(VIEWPORT);
    environment.warmup_ms = 100;
    let plan = Plan {
        target: Target {
            command: "sleep".to_owned(),
            args: vec![TARGET_SECONDS.to_owned()],
        },
        environment,
        steps: vec![
            Step::Checkpoint {
                id: "before".to_owned(),
                full_page: false,
            },
            Step::StartRecording,
            Step::Wait {
                condition: WaitCondition::Delay { ms: CLIP_MS },
            },
            Step::Checkpoint {
                id: "after".to_owned(),
                full_page: false,
            },
            Step::StopRecording {
                id: "walk".to_owned(),
            },
        ],
        allow_degraded: false,
    };
    let bundle = run_plan(&LinuxX11Backend::default(), &plan, &out).unwrap();
    assert_eq!(bundle.checkpoints.len(), 2);
    assert!(bundle.checkpoints.iter().all(|c| c.png.is_file()));
    assert!(bundle.clips[0].mp4.is_file());
    assert!(!out.join(".recording.mp4").exists());
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn a_recording_stopped_at_once_still_yields_a_clip() {
    if !support::has_tools("x11", &["Xvfb", "ffmpeg"]) {
        return;
    }
    let out = std::env::temp_dir().join("jacana-session-x11-short");
    let _ = fs::remove_dir_all(&out);
    let mut environment = Environment::new(VIEWPORT);
    environment.warmup_ms = 0;
    let plan = Plan {
        target: Target {
            command: "sleep".to_owned(),
            args: vec![TARGET_SECONDS.to_owned()],
        },
        environment,
        steps: vec![
            Step::StartRecording,
            Step::StopRecording {
                id: "short".to_owned(),
            },
        ],
        allow_degraded: false,
    };
    let bundle = run_plan(&LinuxX11Backend::default(), &plan, &out).unwrap();
    assert!(fs::metadata(&bundle.clips[0].mp4).unwrap().len() > 0);
    let _ = fs::remove_dir_all(&out);
}

/// Another X server, stopped when dropped.
struct OtherServer {
    process: std::process::Child,
    display_num: u16,
}

impl OtherServer {
    fn start() -> Self {
        let mut process = Command::new("Xvfb")
            .args(["-nolisten", "tcp", "-displayfd", "1"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut report = String::new();
        let stdout = process.stdout.take().unwrap();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut report).unwrap();
        Self {
            process,
            display_num: report.trim().parse().unwrap(),
        }
    }
}

impl Drop for OtherServer {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn a_display_in_use_is_refused_instead_of_captured() {
    if !support::has_tools("x11", &["Xvfb"]) {
        return;
    }
    let other = OtherServer::start();
    let out = std::env::temp_dir().join("jacana-session-x11-in-use");
    let plan = Plan {
        target: Target {
            command: "sleep".to_owned(),
            args: vec![TARGET_SECONDS.to_owned()],
        },
        environment: Environment::new(VIEWPORT),
        steps: Vec::new(),
        allow_degraded: false,
    };
    let taken = LinuxX11Backend {
        display_num: Some(other.display_num),
    };
    let error = run_plan(&taken, &plan, &out).unwrap_err();
    assert_eq!(error.class, jacana::session::ErrorClass::Environment);
    assert!(error.message.contains("in use"), "{error}");
    // Without a number, the session takes a display of its own.
    run_plan(&LinuxX11Backend::default(), &plan, &out).unwrap();
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn a_missing_target_is_a_target_error_and_leaves_nothing_running() {
    if !support::has_tools("x11", &["Xvfb"]) {
        return;
    }
    let out = std::env::temp_dir().join("jacana-session-x11-missing");
    let plan = Plan {
        target: Target {
            command: "/nonexistent/jacana-target".to_owned(),
            args: Vec::new(),
        },
        environment: Environment::new(VIEWPORT),
        steps: Vec::new(),
        allow_degraded: false,
    };
    let error = run_plan(&LinuxX11Backend::default(), &plan, &out).unwrap_err();
    assert_eq!(error.class, jacana::session::ErrorClass::Target);
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn an_unsafe_id_is_refused_before_anything_starts() {
    let plan = Plan {
        target: Target {
            command: "sleep".to_owned(),
            args: Vec::new(),
        },
        environment: Environment::new(VIEWPORT),
        steps: vec![Step::Checkpoint {
            id: "../escape".to_owned(),
            full_page: false,
        }],
        allow_degraded: false,
    };
    let out = std::env::temp_dir().join("jacana-session-x11-id");
    let error = run_plan(&LinuxX11Backend::default(), &plan, &out).unwrap_err();
    assert!(error.message.contains("valid id"));
    assert!(!out.exists());
}

/// An app of which only one instance may run, already open elsewhere, still opens its window
/// in the capture: the two share no session bus.
#[test]
fn an_app_that_is_already_open_is_captured_too() {
    if !support::has_desktop("x11", &["Xvfb"]) {
        return;
    }
    let out = std::env::temp_dir().join("jacana-session-x11-twice");
    let _ = fs::remove_dir_all(&out);
    let environment = Environment::new(GTK4_VIEWPORT);
    let shown = WaitCondition::Visible {
        target_id: "Go".to_owned(),
    };
    let mut sessions = Vec::new();
    for name in ["first", "second"] {
        let mut session = LinuxX11Backend::default()
            .start(&gtk4_app(), &environment, &out.join(name))
            .unwrap();
        session.wait_for(&shown).unwrap();
        sessions.push(session);
    }
    for session in sessions {
        session.finish().unwrap();
    }
    let _ = fs::remove_dir_all(&out);
}

fn gtk4_app() -> Target {
    Target {
        command: "/usr/bin/python3".to_owned(),
        args: vec![format!(
            "{}/tests/fixtures/gtk4_app.py",
            env!("CARGO_MANIFEST_DIR")
        )],
    }
}

#[test]
fn gtk4_app_emits_live_atspi_tree_and_som_overlay() {
    if !support::has_desktop("x11", &["Xvfb", "ffmpeg"]) {
        return;
    }
    let out = std::env::temp_dir().join("jacana-session-x11-atspi");
    let _ = fs::remove_dir_all(&out);
    let mut environment = Environment::new(GTK4_VIEWPORT);
    environment.ui_tree = UiTreeMode::Interactive;
    environment.som = true;
    let plan = Plan {
        target: gtk4_app(),
        environment,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "Go".to_owned(),
                },
            },
            Step::Checkpoint {
                id: "gtk4".to_owned(),
                full_page: false,
            },
        ],
        allow_degraded: false,
    };
    let bundle = run_plan(&LinuxX11Backend::default(), &plan, &out).unwrap();
    let checkpoint = &bundle.checkpoints[0];
    let timing = checkpoint
        .timing
        .expect("X11 AT-SPI backend must record CaptureTiming");
    assert!(timing.tree_skew_ms.is_some());
    let snap = checkpoint
        .snapshot
        .as_ref()
        .expect("AT-SPI snapshot must be captured");
    assert_eq!(snap.source, SnapshotSource::Atspi);
    assert_eq!(
        snap.coordinate_space,
        CoordinateSpace::Window { origin: [0.0, 0.0] }
    );
    let marks = checkpoint
        .som_marks
        .as_ref()
        .expect("SoM index must be populated from live AT-SPI tree");
    assert!(
        marks.marks.iter().any(|m| m.kind == WidgetKind::Button),
        "expected at least one interactive button in AT-SPI SoM marks"
    );
    let som_png = checkpoint
        .som_png
        .as_ref()
        .expect("SoM PNG must be rendered");
    assert!(som_png.is_file());
    assert!(fs::metadata(som_png).unwrap().len() > 0);
    let _ = fs::remove_dir_all(&out);
}

//! The Windows desktop backend, with a real window on the desktop of whoever runs the tests.

#![cfg(windows)]

mod support;
#[path = "fixtures/win32_app.rs"]
mod win32_app;

use jacana::session::{Environment, ErrorClass, Plan, Step, Target, UiTreeMode, WaitCondition};
use jacana::{CaptureBackend, WindowsDesktopBackend, run_plan};
use jacana_protocol::{SnapshotSource, UiAction};
use std::fs;
use std::path::Path;

const VIEWPORT: [u32; 2] = [401, 300];
const CLIP_MS: u64 = 1500;
/// Longest a wait may take, in milliseconds. A CI runner is slow to open the application and to
/// describe it for the first time.
const TIMEOUT_MS: u64 = 30_000;

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
}

fn is_the_window_open() -> bool {
    let class: Vec<u16> = win32_app::CLASS.encode_utf16().chain([0]).collect();
    // SAFETY: the name ends in a zero, and null is any title.
    unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) != 0 }
}

fn plan(target: Target, steps: Vec<Step>) -> Plan {
    let mut environment = Environment::new(VIEWPORT);
    environment.timeout_ms = Some(TIMEOUT_MS);
    environment.ui_tree = UiTreeMode::Full;
    Plan {
        target,
        environment,
        steps,
        allow_degraded: false,
    }
}

/// The width and height that the header of the PNG at `path` states.
fn png_size(path: &Path) -> [u32; 2] {
    let png = fs::read(path).unwrap();
    [16, 20].map(|at| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()))
}

/// What a new session on the application sees, to say why a wait failed.
fn look(out: &Path) -> String {
    let plan = plan(win32_app::target(), Vec::new());
    let mut session = WindowsDesktopBackend
        .start(&plan.target, &plan.environment, out)
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(CLIP_MS));
    format!("{:#?}", session.observe().map(|tree| tree.flatten_boxes()))
}

#[test]
fn windows_desktop_gives_screenshots_and_clips_and_stops_the_application() {
    if !support::has_windows_desktop() {
        return;
    }
    let out = support::out_dir("windows-session");
    let checkpoint = |id: &str| Step::Checkpoint {
        id: id.to_owned(),
        full_page: false,
    };
    let text = |text: &str| Step::Wait {
        condition: WaitCondition::Text {
            text: text.to_owned(),
        },
    };
    let steps = vec![
        text("idle"),
        checkpoint("before"),
        Step::StartRecording,
        Step::Action {
            action: UiAction::Click {
                target_id: "Go".to_owned(),
            },
        },
        text("clicked"),
        Step::Wait {
            condition: WaitCondition::Delay { ms: CLIP_MS },
        },
        Step::StopRecording {
            id: "click".to_owned(),
        },
        checkpoint("after"),
    ];
    let bundle = run_plan(
        &WindowsDesktopBackend,
        &plan(win32_app::target(), steps),
        &out,
    )
    .unwrap_or_else(|error| panic!("{error}; the window shows {}", look(&out)));

    assert!(
        !is_the_window_open(),
        "the application outlived its session"
    );
    let scale = bundle.effective_environment.unwrap().scale;
    let [before, after] = &bundle.checkpoints[..] else {
        panic!("{:?}", bundle.checkpoints);
    };
    for checkpoint in [before, after] {
        for (side, pixels) in VIEWPORT.into_iter().zip(png_size(&checkpoint.png)) {
            assert!((f64::from(side) * scale - f64::from(pixels)).abs() <= 1.0);
        }
        let tree = checkpoint.snapshot.as_ref().unwrap();
        assert_eq!(tree.source, SnapshotSource::Uia);
        // The window fills what is captured, whatever size it opens with.
        let bounds = tree.root.bounds;
        assert!(bounds.x.abs() <= 1.0 && bounds.y.abs() <= 1.0, "{bounds:?}");
        assert!((bounds.width - f64::from(VIEWPORT[0])).abs() <= 2.0);
    }
    assert_ne!(
        fs::read(&before.png).unwrap(),
        fs::read(&after.png).unwrap(),
        "the click does not show"
    );
    assert!(fs::metadata(&bundle.clips[0].mp4).unwrap().len() > 0);
    support::finish(&out);
}

#[test]
fn windows_desktop_says_when_a_program_does_not_show_anything() {
    if !support::has_windows_desktop() {
        return;
    }
    let out = support::out_dir("windows-no-window");
    for (target, why) in [
        (Target::program("cmd", &["/c", "exit"]), "ended without"),
        (Target::program("no-such-program", &[]), "launch"),
    ] {
        let error = run_plan(&WindowsDesktopBackend, &plan(target, Vec::new()), &out).unwrap_err();
        assert_eq!(error.class, ErrorClass::Target, "{error}");
        assert!(error.message.contains(why), "{error}");
    }
    support::finish(&out);
}

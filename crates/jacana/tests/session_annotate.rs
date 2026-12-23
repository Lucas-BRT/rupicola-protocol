//! Annotating a session's screenshot and clip, and the Android session, which needs no
//! device to report that it has none.

use jacana::session::{Environment, ErrorClass, Plan, Step, Target, WaitCondition};
use jacana::{
    AndroidAdbBackend, CaptureBackend, annotate_png, annotate_som_png, annotate_video, run_plan,
};
use jacana_protocol::{
    AnnotationBox, AnnotationShape, AnnotationStyle, CoordinateSpace, PROTOCOL_VERSION, Rect,
    SnapshotSource, ToolkitKind, UiSnapshot, WidgetKind, WidgetNode, WidgetState,
};
use std::fs;

const VIEWPORT: [u32; 2] = [320, 240];
const WARMUP_MS: u64 = 100;
/// Display number of the annotation test; distinct from every other test.
#[cfg(unix)]
/// Pause that gives the clip some length.
#[cfg(unix)]
const CLIP_MS: u64 = 600;
/// How long the placeholder target lives.
#[cfg(unix)]
const TARGET_SECONDS: &str = "30";

#[cfg(unix)]
#[test]
#[allow(clippy::too_many_lines)]
fn annotates_a_session_screenshot_and_clip() {
    use jacana::LinuxX11Backend;
    let available = |tool: &str| {
        std::process::Command::new("which")
            .arg(tool)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !available("Xvfb") || !available("ffmpeg") {
        return;
    }
    let out_dir = std::env::temp_dir().join("jacana-annotate-session");
    let _ = fs::remove_dir_all(&out_dir);
    let mut environment = Environment::new(VIEWPORT);
    environment.warmup_ms = WARMUP_MS;
    let plan = Plan {
        target: Target {
            command: "sleep".to_owned(),
            args: vec![TARGET_SECONDS.to_owned()],
        },
        environment,
        steps: vec![
            Step::StartRecording,
            Step::Wait {
                condition: WaitCondition::Delay { ms: CLIP_MS },
            },
            Step::Checkpoint {
                id: "shot".to_owned(),
                full_page: false,
            },
            Step::StopRecording {
                id: "clip".to_owned(),
            },
        ],
        allow_degraded: false,
    };
    let bundle = run_plan(&LinuxX11Backend::default(), &plan, &out_dir).unwrap();
    let effective = bundle
        .effective_environment
        .as_ref()
        .expect("X11 backend must report EffectiveEnvironment");
    assert_eq!(effective.backend, "linux-x11-xvfb");
    assert_eq!(effective.renderer.as_deref(), Some("xvfb"));
    assert_eq!(effective.viewport, VIEWPORT);
    assert!((effective.scale - 1.0).abs() < f64::EPSILON);
    let boxes = [AnnotationBox {
        bounds: Rect {
            x: 24.0,
            y: 66.0,
            width: 100.0,
            height: 38.0,
        },
        label: "note-entry".into(),
        shape: AnnotationShape::Rect,
        style: AnnotationStyle::default(),
        time_range: None,
        keyframes: vec![],
    }];

    let annotated_png = out_dir.join("shot-annotated.png");
    annotate_png(&bundle.checkpoints[0].png, &annotated_png, &boxes, 1.0).unwrap();
    let annotated_mp4 = out_dir.join("clip-annotated.mp4");
    annotate_video(&bundle.clips[0].mp4, &annotated_mp4, &boxes, 1.0).unwrap();

    let visible = WidgetState {
        visible: true,
        enabled: true,
        ..WidgetState::default()
    };
    let som_snapshot = UiSnapshot {
        protocol_version: PROTOCOL_VERSION,
        app_id: "annotate-som".to_owned(),
        toolkit: ToolkitKind::Gtk4,
        title: None,
        viewport: VIEWPORT,
        scale_factor: 1.0,
        effective_scale_factor: Some(1.0),
        coordinate_space: CoordinateSpace::Viewport,
        timestamp_ms: 0,
        source: SnapshotSource::Adapter,
        root: WidgetNode {
            id: "root".to_owned(),
            role: "window".to_owned(),
            kind: WidgetKind::Window,
            label: None,
            value: None,
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: f64::from(VIEWPORT[0]),
                height: f64::from(VIEWPORT[1]),
            },
            state: visible,
            style_hint: None,
            style: None,
            confidence: None,
            interactable: None,
            children: vec![
                WidgetNode {
                    id: "note-entry".to_owned(),
                    role: "textbox".to_owned(),
                    kind: WidgetKind::TextBox,
                    label: Some("Write a quick note...".to_owned()),
                    value: None,
                    bounds: boxes[0].bounds,
                    state: visible,
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![],
                },
                WidgetNode {
                    id: "add-note".to_owned(),
                    role: "button".to_owned(),
                    kind: WidgetKind::Button,
                    label: Some("Add note".to_owned()),
                    value: None,
                    bounds: Rect {
                        x: 136.0,
                        y: 66.0,
                        width: 80.0,
                        height: 38.0,
                    },
                    state: visible,
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![],
                },
            ],
        },
    };
    let som_png = out_dir.join("shot.som.png");
    let som_index = annotate_som_png(&bundle.checkpoints[0].png, &som_png, &som_snapshot).unwrap();
    assert_eq!(som_index.len(), 2);
    assert_eq!(som_index.node_id(1), Some("note-entry"));
    assert_eq!(som_index.node_id(2), Some("add-note"));
    assert!(som_png.is_file());
    assert!(fs::metadata(&som_png).unwrap().len() > 0);

    assert!(annotated_png.is_file());
    assert!(annotated_mp4.is_file());
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn android_session_reports_a_missing_adb_or_device_as_an_environment_error() {
    let backend = AndroidAdbBackend::default();
    assert_eq!(CaptureBackend::id(&backend), "mobile-android-adb");
    let target = Target {
        command: String::new(),
        args: vec![],
    };
    let out = std::env::temp_dir().join("jacana-android-out");
    match CaptureBackend::start(&backend, &target, &Environment::new(VIEWPORT), &out) {
        // A device is attached: the session must be usable and end cleanly.
        Ok(session) => session.finish().unwrap(),
        Err(error) => assert_eq!(error.class, ErrorClass::Environment),
    }
    let _ = fs::remove_dir_all(&out);
}

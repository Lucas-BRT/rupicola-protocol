//! The Android backend as a session, on a real device when one is attached.
//!
//! The checks are about structure and never about what the screen says. The screenshot goes to
//! a temporary directory that is removed, unless `JACANA_KEEP_CAPTURES` names a directory to
//! keep it in, to be looked at.

mod support;

use jacana::{
    session::{Environment, Plan, Step, Target, UiTreeMode},
    {AndroidAdbBackend, run_plan},
};
use jacana_protocol::{CoordinateSpace, SnapshotSource, ToolkitKind, UiSnapshot, WidgetNode};
use std::{
    fs,
    process::Command,
    sync::{Mutex, PoisonError},
};

/// One device serves one capture at a time: UI Automator takes a single connection, and
/// tests run at once.
static DEVICE: Mutex<()> = Mutex::new(());

const VIEWPORT: [u32; 2] = [0, 0];
/// The screenshot and the tree are taken moments apart; a pixel of rounding is allowed.
const ROUNDING_PX: f64 = 1.5;

/// Whether a device is attached; without one the tests have nothing to run on.
fn device_attached() -> bool {
    Command::new("adb")
        .arg("get-state")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn plan(mode: UiTreeMode) -> Plan {
    let mut environment = Environment::new(VIEWPORT);
    environment.ui_tree = mode;
    Plan {
        target: Target {
            command: String::new(),
            args: Vec::new(),
        },
        environment,
        steps: vec![Step::Checkpoint {
            id: "screen".to_owned(),
            full_page: false,
        }],
        allow_degraded: false,
    }
}

/// The tree and the size of the screenshot taken with it.
fn capture(mode: UiTreeMode) -> (Option<UiSnapshot>, [u32; 2]) {
    let out = crate::support::out_dir(&format!("android-{mode:?}").to_lowercase());
    let backend = AndroidAdbBackend::default();
    let mut bundle = run_plan(&backend, &plan(mode), &out).unwrap();
    let checkpoint = bundle.checkpoints.remove(0);
    let header = fs::read(&checkpoint.png).unwrap();
    let size = [
        u32::from_be_bytes(header[16..20].try_into().unwrap()),
        u32::from_be_bytes(header[20..24].try_into().unwrap()),
    ];
    crate::support::keep_json(&out, "tree.json", &checkpoint.snapshot);
    crate::support::finish(&out);
    (checkpoint.snapshot, size)
}

fn every_node(node: &WidgetNode, visit: &mut dyn FnMut(&WidgetNode)) {
    visit(node);
    for child in &node.children {
        every_node(child, visit);
    }
}

#[test]
fn the_screen_comes_with_a_tree_that_lines_up_with_its_screenshot() {
    if !device_attached() {
        support::skip("android", "no device attached");
        return;
    }
    let _device = DEVICE.lock().unwrap_or_else(PoisonError::into_inner);
    let (tree, size) = capture(UiTreeMode::Structure);
    let tree = tree.expect("a view hierarchy");
    assert_eq!(tree.toolkit, ToolkitKind::Android);
    assert_eq!(tree.source, SnapshotSource::Uiautomator);
    assert!(tree.scale_factor > 0.0);
    for (logical, pixels) in tree.viewport.iter().zip(size) {
        let back = f64::from(*logical) * tree.scale_factor;
        assert!(
            (back - f64::from(pixels)).abs() <= ROUNDING_PX,
            "viewport {:?} at {} does not match a {size:?} screenshot",
            tree.viewport,
            tree.scale_factor
        );
    }
    let mut nodes = 0;
    let mut text_left = false;
    let mut outside = false;
    every_node(&tree.root, &mut |node| {
        nodes += 1;
        text_left |= node.label.is_some() || node.value.is_some();
        let [x, y, width, height] = node.bounds.to_pixel_box(tree.scale_factor);
        outside |= x + width > size[0] + 2 || y + height > size[1] + 2;
    });
    assert!(nodes >= 1);
    assert!(!text_left, "the structure mode kept some text");
    assert!(!outside, "a node lies outside the screenshot");
    assert_eq!(tree.title, None);
}

#[test]
fn the_plan_decides_whether_the_device_is_asked_at_all() {
    if !device_attached() {
        support::skip("android", "no device attached");
        return;
    }
    let _device = DEVICE.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(capture(UiTreeMode::Off).0, None);
    let (full, _) = capture(UiTreeMode::Full);
    assert!(full.is_some());
}

#[test]
fn android_reports_effective_env_screen_space_and_som_overlay() {
    if !device_attached() {
        support::skip("android", "no device attached");
        return;
    }
    let _device = DEVICE.lock().unwrap_or_else(PoisonError::into_inner);
    let out = crate::support::out_dir("android-som");
    let mut p = plan(UiTreeMode::Structure);
    p.environment.som = true;
    let backend = AndroidAdbBackend::default();
    let bundle = run_plan(&backend, &p, &out).unwrap();

    let effective = bundle
        .effective_environment
        .as_ref()
        .expect("Android backend must report EffectiveEnvironment");
    assert_eq!(effective.backend, "mobile-android-adb");
    assert_eq!(effective.platform, "android");
    assert_eq!(effective.renderer.as_deref(), Some("uiautomator"));
    assert!(effective.scale > 0.0);

    let checkpoint = &bundle.checkpoints[0];
    let timing = checkpoint
        .timing
        .expect("Android backend must record CaptureTiming");
    assert!(timing.tree_skew_ms.is_some());
    let snap = checkpoint.snapshot.as_ref().expect("a view hierarchy");
    assert_eq!(snap.coordinate_space, CoordinateSpace::Screen);
    assert_eq!(snap.effective_scale_factor, Some(snap.scale_factor));
    assert_eq!(effective.viewport, snap.viewport);
    if let Some(ref marks) = checkpoint.som_marks {
        assert!(
            marks.marks.iter().all(|m| m.label.is_none()),
            "Structure mode must not leak labels into SomIndex"
        );
        let som_png = checkpoint
            .som_png
            .as_ref()
            .expect("non-empty SomIndex must render a .som.png");
        assert!(som_png.is_file());
        assert!(fs::metadata(som_png).unwrap().len() > 0);
    }
    crate::support::finish(&out);
}

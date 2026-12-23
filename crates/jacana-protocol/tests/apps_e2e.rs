//! Runs the desktop app of `examples/apps/` headless, without modifying its source code. The web
//! ones are tested in `crates/jacana/tests/session_web.rs`.

#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;

#[test]
fn real_gtk4_desktop_app_runs_in_background_and_renders_frame() {
    let has_xvfb = Command::new("which")
        .arg("Xvfb")
        .output()
        .is_ok_and(|o| o.status.success());
    let has_ffmpeg = Command::new("which")
        .arg("ffmpeg")
        .output()
        .is_ok_and(|o| o.status.success());
    let has_gtk4 = Command::new("pkg-config")
        .args(["--exists", "gtk4"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_xvfb || !has_ffmpeg || !has_gtk4 {
        eprintln!("skipping GTK4 desktop e2e test: Xvfb, ffmpeg, or gtk4 unavailable");
        return;
    }

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let app_manifest = manifest_dir.join("examples/apps/medium/notes/gtk4/Cargo.toml");
    let target_dir = std::env::temp_dir().join("jacana-gtk4-target");
    let build = Command::new("cargo")
        .args(["build", "--offline", "--quiet", "--manifest-path"])
        .arg(&app_manifest)
        .arg("--target-dir")
        .arg(&target_dir)
        .status()
        .expect("build gtk4-notes binary");
    assert!(build.success(), "gtk4-notes failed to compile");

    let app_bin = target_dir.join("debug/gtk4-notes");
    let out_png = std::env::temp_dir().join("jacana-gtk4-e2e.png");
    let _ = fs::remove_file(&out_png);

    let mut xvfb = Command::new("Xvfb")
        .args([":96", "-screen", "0", "640x480x24"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Xvfb");
    thread::sleep(std::time::Duration::from_millis(500));

    let mut app = Command::new(&app_bin)
        .env("GDK_BACKEND", "x11")
        .env("GSK_RENDERER", "cairo")
        .env("DISPLAY", ":96")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn GTK4 Notes app");
    thread::sleep(std::time::Duration::from_millis(1200));

    let grab = Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "x11grab",
            "-video_size",
            "640x480",
            "-i",
            ":96",
            "-frames:v",
            "1",
        ])
        .arg(&out_png)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run ffmpeg x11grab");

    let _ = app.kill();
    let _ = app.wait();
    let _ = xvfb.kill();
    let _ = xvfb.wait();

    assert!(grab.success(), "ffmpeg x11grab failed");
    let bytes = fs::read(&out_png).expect("read captured GTK4 PNG");
    let _ = fs::remove_file(&out_png);
    assert!(
        bytes.len() > 5_000,
        "expected rendered GTK4 window PNG, got {} bytes",
        bytes.len()
    );
}

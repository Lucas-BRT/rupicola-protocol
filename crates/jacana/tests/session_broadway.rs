//! The GTK4 Broadway backend as a session: a real GTK4 app served over HTTP.

#![cfg(unix)]

mod support;

use jacana::{
    session::{Environment, Plan, Step, Target},
    {GtkBroadwayBackend, WebBackend, run_plan},
};
use std::fs;

/// Broadway display, so the HTTP port is `8080 + 17`.
const DISPLAY: u16 = 17;
const VIEWPORT: [u32; 2] = [640, 480];
const WARMUP_MS: u64 = 1000;
const BROWSER_ENGINE: &str = "chromium";

#[test]
fn a_gtk4_app_is_captured_without_x11() {
    let found = WebBackend::discover(BROWSER_ENGINE);
    let Some(web) = found else {
        support::skip("broadway", "no Node.js or Playwright");
        return;
    };
    if !support::has_desktop("broadway", &["gtk4-broadwayd"]) {
        return;
    }
    let out = std::env::temp_dir().join("jacana-broadway-out");
    let _ = fs::remove_dir_all(&out);
    let mut environment = Environment::new(VIEWPORT);
    environment.warmup_ms = WARMUP_MS;
    let plan = Plan {
        target: Target {
            command: "/usr/bin/python3".to_owned(),
            args: vec![format!(
                "{}/tests/fixtures/gtk4_app.py",
                env!("CARGO_MANIFEST_DIR")
            )],
        },
        environment,
        steps: vec![Step::Checkpoint {
            id: "notes".to_owned(),
            full_page: false,
        }],
        allow_degraded: false,
    };

    let bundle = run_plan(&GtkBroadwayBackend::new(DISPLAY, web), &plan, &out).unwrap();

    assert!(bundle.checkpoints[0].png.is_file());
    let _ = fs::remove_dir_all(&out);
}

//! A browser that never answers must not hang a CDP capture.
//!
//! The "browser" here is a shell script that sleeps, so these tests need no Chromium and
//! never skip.

#![cfg(unix)]

use rupicola_capture::session::{CaptureError, Environment, ErrorClass, Plan, Target};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const STEP_TIMEOUT_MS: u64 = 300;
/// Far above the two timeouts a failed start and its cleanup may take.
const HANG_LIMIT: Duration = Duration::from_secs(20);
const SILENT_BROWSER: &str = "#!/bin/sh\nexec sleep 60\n";

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rupicola-cdp-timeout-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn browser(&self) -> PathBuf {
        let bin = self.0.join("browser");
        std::fs::write(&bin, SILENT_BROWSER).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    fn out(&self) -> &Path {
        &self.0
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn plan() -> Plan {
    let mut environment = Environment::new([800, 600]);
    environment.timeout_ms = Some(STEP_TIMEOUT_MS);
    Plan {
        target: Target {
            command: "about:blank".to_owned(),
            args: Vec::new(),
        },
        environment,
        steps: Vec::new(),
        allow_degraded: false,
    }
}

fn assert_timed_out(error: &CaptureError, elapsed: Duration) {
    assert_eq!(error.class, ErrorClass::Target, "{error}");
    assert!(error.message.contains("timed out"), "{error}");
    assert!(
        elapsed < HANG_LIMIT,
        "timing out took {elapsed:?}, expected about {STEP_TIMEOUT_MS} ms per command"
    );
}

#[tokio::test]
async fn a_browser_that_never_answers_times_out_asynchronously() {
    use rupicola_capture::asynchronous::{CdpBackend, run_plan};

    let workspace = Workspace::new("async");
    let backend = CdpBackend::new(workspace.browser());
    let started = Instant::now();
    let result = tokio::time::timeout(HANG_LIMIT, run_plan(&backend, &plan(), workspace.out()))
        .await
        .expect("the capture hung on a browser that never answers");
    let Err(error) = result else {
        panic!("a browser that never answers should fail the capture");
    };
    assert_timed_out(&error, started.elapsed());
}

#[test]
fn a_browser_that_never_answers_times_out_synchronously() {
    use rupicola_capture::sync::{CdpBackend, run_plan};

    let workspace = Workspace::new("sync");
    let backend = CdpBackend::new(workspace.browser());
    let (done, finished) = std::sync::mpsc::channel();
    let started = Instant::now();
    let out = workspace.out().to_path_buf();
    // Run on a thread so a hang fails this test instead of blocking it forever.
    std::thread::spawn(move || {
        let _ = done.send(run_plan(&backend, &plan(), &out).err());
    });
    let result = finished
        .recv_timeout(HANG_LIMIT)
        .expect("the capture hung on a browser that never answers");
    let Some(error) = result else {
        panic!("a browser that never answers should fail the capture");
    };
    assert_timed_out(&error, started.elapsed());
}

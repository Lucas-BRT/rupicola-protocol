//! The nested-Wayland backend as a desktop.

use crate::backend::LinuxWaylandBackend;
use crate::backend::artifacts::Artifacts;
use crate::backend::linux_wayland::{COMPOSITOR_LOG, SCRATCH_DIRS, SOCKET_POLL_MS, SOCKET_POLLS};
use crate::common::desktop::{AT_THE_ORIGIN, DesktopSession, PLACED_BY_OTHERS};
use crate::common::runtime::{Child, Runtime};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::xvfb::Xvfb;
use crate::session::{Capabilities, CaptureError, DEFAULT_SCALE, Environment, Target};
use std::path::Path;

impl LinuxWaylandBackend {
    /// Waits for the compositor to create its Wayland socket; returns its name.
    fn wait_for_socket(runtime: &Path, out: &Path) -> Result<String, CaptureError> {
        for _ in 0..SOCKET_POLLS {
            let names = Runtime::file_names(runtime);
            if let Some(socket) = Self::socket_among(names.into_iter()) {
                return Ok(socket);
            }
            Runtime::sleep(SOCKET_POLL_MS);
        }
        Err(CaptureError::environment(Self::no_socket(out)))
    }

    fn spawn_compositor(
        &self,
        desktop: &Xvfb,
        viewport: [u32; 2],
        scratch: &Path,
        artifacts: &Artifacts,
    ) -> Result<Child, CaptureError> {
        let log = Runtime::log_file(&artifacts.file(COMPOSITOR_LOG))
            .map_err(|e| CaptureError::environment(format!("create the compositor log: {e}")))?;
        Runtime::spawn(self.compositor(desktop.display(), viewport, scratch, log)).map_err(|e| {
            CaptureError::environment(format!("start compositor '{}': {e}", self.compositor))
        })
    }
}

impl CaptureBackend for LinuxWaylandBackend {
    fn id(&self) -> &'static str {
        "linux-wayland-nested"
    }

    fn capabilities(&self) -> Capabilities {
        if self.is_kiosk() {
            AT_THE_ORIGIN
        } else {
            PLACED_BY_OTHERS
        }
    }

    /// Runs a nested compositor in its own window on a virtual X display, so the target
    /// is a real Wayland client and frames come from the display.
    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let program = target.as_program()?;
        let artifacts = Artifacts::create(out)?;
        let mut desktop = Xvfb::open(self.display_num, environment.viewport)?;
        let scratch = desktop.scratch()?;
        let runtime = desktop.runtime_dir()?;
        for dir in SCRATCH_DIRS {
            Runtime::create_dir_all(&scratch.join(dir))
                .map_err(|e| CaptureError::environment(format!("create {dir}: {e}")))?;
        }
        let compositor =
            self.spawn_compositor(&desktop, environment.viewport, &scratch, &artifacts)?;
        desktop.adopt(compositor);
        let socket = Self::wait_for_socket(&runtime, out)?;
        desktop.nest()?;
        let mut app_cmd = Self::app(program, &scratch, &socket);
        desktop.offer_tree(&mut app_cmd, environment)?;
        let app = Runtime::spawn(app_cmd)
            .map_err(|e| CaptureError::target(format!("launch '{}': {e}", program.0)))?;
        desktop.adopt(app);
        Runtime::sleep(environment.warmup_ms);
        Ok(Box::new(DesktopSession::new(
            self,
            &self.compositor,
            DEFAULT_SCALE,
            desktop,
            environment,
            artifacts,
        )))
    }
}

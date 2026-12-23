//! The nested-Wayland backend as a session.

use crate::backend::LinuxWaylandBackend;
use crate::backend::linux_wayland::{
    BUS_CONFIG, BUS_CONFIG_FILE, COMPOSITOR_LOG, SCRATCH_DIRS, SOCKET_POLL_MS, SOCKET_POLLS,
};
use crate::common::runtime::{Child, Runtime};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::xvfb::{self, XvfbSession};
use crate::session::{Capabilities, CaptureError, Environment, Target};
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

    /// An associated function rather than a method: the macro renames paths, not
    /// method calls.
    fn spawn_compositor(
        backend: &Self,
        session: &XvfbSession,
        scratch: &Path,
    ) -> Result<Child, CaptureError> {
        let log = Runtime::log_file(&session.out().join(COMPOSITOR_LOG))
            .map_err(|e| CaptureError::environment(format!("create the compositor log: {e}")))?;
        Runtime::spawn(backend.compositor(session.display(), scratch, log)).map_err(|e| {
            CaptureError::environment(format!("start compositor '{}': {e}", backend.compositor))
        })
    }
}

impl CaptureBackend for LinuxWaylandBackend {
    fn id(&self) -> &'static str {
        "linux-wayland-nested"
    }

    fn capabilities(&self) -> Capabilities {
        xvfb::COMPOSITED
    }

    /// Runs a nested compositor in its own window on a virtual X display, so the target
    /// is a real Wayland client and frames come from the display.
    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let mut session =
            XvfbSession::open(self, &self.compositor, self.display_num, environment, out)?;
        let scratch = session.scratch()?;
        let runtime = scratch.join(SCRATCH_DIRS[0]);
        for dir in SCRATCH_DIRS {
            Runtime::create_dir_all(&scratch.join(dir))
                .map_err(|e| CaptureError::environment(format!("create {dir}: {e}")))?;
        }
        let _ = Runtime::set_private(&runtime);
        // Apps tolerate a missing bus, so only a bus that is there gets adopted.
        let config = scratch.join(BUS_CONFIG_FILE);
        Runtime::write(&config, BUS_CONFIG.as_bytes())
            .map_err(|e| CaptureError::environment(format!("write {}: {e}", config.display())))?;
        if let Ok(bus) = Runtime::spawn(Self::bus(&config, &runtime)) {
            session.adopt(bus);
        }
        let compositor = Self::spawn_compositor(self, &session, &scratch)?;
        session.adopt(compositor);
        let socket = Self::wait_for_socket(&runtime, out)?;
        let mut app_cmd = Self::app(target, &scratch, &socket);
        session.offer_tree(&mut app_cmd)?;
        let app = Runtime::spawn(app_cmd)
            .map_err(|e| CaptureError::target(format!("launch '{}': {e}", target.command)))?;
        session.adopt(app);
        Runtime::sleep(environment.warmup_ms);
        Ok(Box::new(session))
    }
}

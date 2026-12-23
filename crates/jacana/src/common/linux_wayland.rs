//! The nested-Wayland backend as a session.

use crate::backend::LinuxWaylandBackend;
use crate::backend::linux_wayland::{COMPOSITOR_LOG, SCRATCH_DIRS, SOCKET_POLL_MS, SOCKET_POLLS};
use crate::common::runtime::{Child, Runtime};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::xvfb::XvfbSession;
use crate::session::{
    Capabilities, Capability, CaptureError, EffectiveEnvironment, Environment, Target, UiTreeMode,
};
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
        Capabilities::of(&[
            Capability::Video,
            Capability::Pointer,
            Capability::UiTree,
            Capability::Actions,
        ])
    }

    /// Runs a nested compositor in its own window on a virtual X display, so the target
    /// is a real Wayland client and frames come from the display.
    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let mut session = XvfbSession::open(self.display_num, environment.viewport, out)?;
        session.set_effective_environment(EffectiveEnvironment {
            backend: self.id().to_owned(),
            renderer: Some(self.compositor.clone()),
            renderer_version: None,
            platform: std::env::consts::OS.to_owned(),
            viewport: environment.viewport,
            scale: environment.scale,
        });
        let scratch = session.scratch()?;
        let runtime = scratch.join(SCRATCH_DIRS[0]);
        for dir in SCRATCH_DIRS {
            Runtime::create_dir_all(&scratch.join(dir))
                .map_err(|e| CaptureError::environment(format!("create {dir}: {e}")))?;
        }
        let _ = Runtime::set_private(&runtime);
        // Apps tolerate a missing bus, so only a bus that is there gets adopted.
        if let Ok(bus) = Runtime::spawn(Self::bus(&runtime)) {
            session.adopt(bus);
        }
        let compositor = Self::spawn_compositor(self, &session, &scratch)?;
        session.adopt(compositor);
        let socket = Self::wait_for_socket(&runtime, out)?;
        let mut app_cmd = Self::app(target, &scratch, &socket);
        if environment.ui_tree != UiTreeMode::Off || environment.som {
            let atspi_addr = session.start_atspi(environment.scale)?;
            app_cmd
                .env("AT_SPI_BUS_ADDRESS", &atspi_addr)
                .env("GTK_A11Y", "atspi");
        }
        let app = Runtime::spawn(app_cmd)
            .map_err(|e| CaptureError::target(format!("launch '{}': {e}", target.command)))?;
        session.adopt(app);
        Runtime::sleep(environment.warmup_ms);
        Ok(Box::new(session))
    }
}

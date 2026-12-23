//! The GTK4 Broadway backend as a session.

use crate::backend::GtkBroadwayBackend;
use crate::backend::gtk_broadway::{
    BROADWAY_DAEMON, CONNECT_TIMEOUT_MS, DAEMON_POLL_MS, DAEMON_READY_TIMEOUT_MS,
};
use crate::backend::tool::Tool;
use crate::common::runtime::{Child, Runtime};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::session::{
    Capabilities, Capability, CaptureError, Checkpoint, Clip, EffectiveEnvironment, Environment,
    Target, WaitCondition,
};
use jacana_protocol::UiAction;
use std::path::Path;
use std::time::{Duration, Instant};

impl GtkBroadwayBackend {
    /// Waits until the daemon accepts connections on its port. An associated function
    /// rather than a method: the macro renames paths, not method calls.
    fn wait_for_daemon(backend: &Self) -> Result<(), CaptureError> {
        let address = backend.address();
        let deadline = Instant::now() + Duration::from_millis(DAEMON_READY_TIMEOUT_MS);
        while !Runtime::connects(address, CONNECT_TIMEOUT_MS) {
            if Instant::now() >= deadline {
                return Err(CaptureError::environment(backend.not_listening()));
            }
            Runtime::sleep(DAEMON_POLL_MS);
        }
        Ok(())
    }
}

impl GtkBroadwayBackend {
    /// What a session can do.
    pub(crate) const CAPABILITIES: Capabilities =
        Capabilities::of(&[Capability::Pointer]).with_clips();
}

impl CaptureBackend for GtkBroadwayBackend {
    fn id(&self) -> &'static str {
        "linux-gtk4-broadway"
    }

    /// The page shows a canvas, so only what works on screen coordinates carries over
    /// from the web session.
    fn capabilities(&self) -> Capabilities {
        Self::CAPABILITIES
    }

    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        Runtime::require(Tool(BROADWAY_DAEMON))?;
        let daemon = Runtime::spawn(self.daemon())
            .map_err(|e| CaptureError::environment(format!("run {BROADWAY_DAEMON}: {e}")))?;
        // Dropped, and so stopped, on any early return.
        let mut processes = Processes(vec![daemon]);
        Self::wait_for_daemon(self)?;

        let app = Runtime::spawn(self.app(target))
            .map_err(|e| CaptureError::target(format!("launch '{}': {e}", target.command)))?;
        processes.0.push(app);
        Runtime::sleep(environment.warmup_ms);

        let page = Target {
            command: self.page_url(),
            args: Vec::new(),
        };
        let inner = CaptureBackend::start(&self.web, &page, environment, out)?;
        Ok(Box::new(BroadwaySession { inner, processes }))
    }
}

/// The daemon and the app, stopped together.
struct Processes(Vec<Child>);

impl Processes {
    /// The app first, then the daemon it talks to.
    fn stop(mut self) {
        while let Some(mut child) = self.0.pop() {
            child.kill();
        }
    }
}

impl Drop for Processes {
    fn drop(&mut self) {
        while let Some(child) = self.0.pop() {
            drop(child);
        }
    }
}

/// A web session on the Broadway page, owning the processes that serve it.
struct BroadwaySession {
    inner: Box<dyn CaptureSession>,
    processes: Processes,
}

impl CaptureSession for BroadwaySession {
    fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
        self.inner.perform(action)
    }

    fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
        self.inner.wait_for(condition)
    }

    fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        self.inner.screenshot(id)
    }

    fn start_recording(&mut self) -> Result<(), CaptureError> {
        self.inner.start_recording()
    }

    fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
        self.inner.stop_recording(id)
    }

    fn effective_environment(&self) -> Option<EffectiveEnvironment> {
        self.inner.effective_environment().map(|mut env| {
            "linux-gtk4-broadway".clone_into(&mut env.backend);
            env.renderer = Some("gtk4-broadway".to_owned());
            env
        })
    }

    fn finish(self: Box<Self>) -> Result<(), CaptureError> {
        let Self { inner, processes } = *self;
        let closed = inner.finish();
        processes.stop();
        closed
    }
}

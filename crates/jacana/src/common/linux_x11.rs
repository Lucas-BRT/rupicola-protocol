//! The X11 backend as a session.

use crate::backend::LinuxX11Backend;
use crate::backend::artifacts::Artifacts;
use crate::common::desktop::{AT_THE_ORIGIN, DesktopSession};
use crate::common::runtime::Runtime;
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::xvfb::Xvfb;
use crate::session::{Capabilities, CaptureError, DEFAULT_SCALE, Environment, Target};
use std::path::Path;

impl CaptureBackend for LinuxX11Backend {
    fn id(&self) -> &'static str {
        "linux-x11-xvfb"
    }

    fn capabilities(&self) -> Capabilities {
        AT_THE_ORIGIN
    }

    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let program = target.as_program()?;
        let artifacts = Artifacts::create(out)?;
        let mut desktop = Xvfb::open(self.display_num, environment.viewport)?;
        let runtime = desktop.runtime_dir()?;
        let mut app = Self::app(program, desktop.display(), &runtime);
        desktop.offer_tree(&mut app, environment)?;
        let app = Runtime::spawn(app)
            .map_err(|e| CaptureError::target(format!("launch '{}': {e}", program.0)))?;
        desktop.adopt(app);
        Runtime::sleep(environment.warmup_ms);
        Ok(Box::new(DesktopSession::new(
            self,
            "xvfb",
            DEFAULT_SCALE,
            desktop,
            environment,
            artifacts,
        )))
    }
}

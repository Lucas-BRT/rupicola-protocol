//! The X11 backend as a session.

use crate::backend::LinuxX11Backend;
use crate::common::runtime::Runtime;
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::xvfb::{self, XvfbSession};
use crate::session::{Capabilities, CaptureError, Environment, Target};
use std::path::Path;

impl CaptureBackend for LinuxX11Backend {
    fn id(&self) -> &'static str {
        "linux-x11-xvfb"
    }

    fn capabilities(&self) -> Capabilities {
        xvfb::DIRECT
    }

    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let program = target.as_program()?;
        let mut session = XvfbSession::open(self, "xvfb", self.display_num, environment, out)?;
        let runtime = session.runtime_dir()?;
        let mut app_cmd = Self::app(program, session.display(), &runtime);
        session.offer_tree(&mut app_cmd)?;
        let app = Runtime::spawn(app_cmd)
            .map_err(|e| CaptureError::target(format!("launch '{}': {e}", program.0)))?;
        session.adopt(app);
        Runtime::sleep(environment.warmup_ms);
        Ok(Box::new(session))
    }
}

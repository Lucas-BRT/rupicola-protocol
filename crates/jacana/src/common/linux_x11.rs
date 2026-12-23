//! The X11 backend as a session.

use crate::backend::LinuxX11Backend;
use crate::common::runtime::Runtime;
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::xvfb::XvfbSession;
use crate::session::{
    Capabilities, Capability, CaptureError, EffectiveEnvironment, Environment, Target, UiTreeMode,
};
use std::path::Path;

impl CaptureBackend for LinuxX11Backend {
    fn id(&self) -> &'static str {
        "linux-x11-xvfb"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::of(&[
            Capability::Video,
            Capability::Pointer,
            Capability::UiTree,
            Capability::Actions,
        ])
    }

    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let mut session = XvfbSession::open(self.display_num, environment.viewport, out)?;
        session.set_effective_environment(EffectiveEnvironment {
            backend: self.id().to_owned(),
            renderer: Some("xvfb".to_owned()),
            renderer_version: None,
            platform: std::env::consts::OS.to_owned(),
            viewport: environment.viewport,
            scale: environment.scale,
        });
        let mut app_cmd = Self::app(target, session.display());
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

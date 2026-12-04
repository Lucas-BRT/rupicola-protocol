//! The X11 backend as a session, written once and generated for each flavour.

#[maybe_async_cfg::maybe(
    idents(
        flavour(sync = "sync", async = "asynchronous"),
        rt(sync = "rt_sync", async = "rt_async")
    ),
    sync(feature = "sync"),
    async(feature = "async")
)]
pub(crate) mod flavour {
    use crate::backend::LinuxX11Backend;
    use crate::common::rt::Runtime;
    use crate::common::traits::flavour::{CaptureBackend, CaptureSession};
    use crate::common::xvfb::flavour::XvfbSession;
    use crate::session::{
        Capabilities, Capability, CaptureError, EffectiveEnvironment, Environment, Target,
        UiTreeMode,
    };
    use std::path::Path;

    #[cfg_attr(feature = "async", async_trait::async_trait)]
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

        async fn start(
            &self,
            target: &Target,
            environment: &Environment,
            out: &Path,
        ) -> Result<Box<dyn CaptureSession>, CaptureError> {
            let mut session =
                XvfbSession::open(self.display_num, environment.viewport, out).await?;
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
                let atspi_addr = session.start_atspi(environment.scale).await?;
                app_cmd
                    .env("AT_SPI_BUS_ADDRESS", &atspi_addr)
                    .env("GTK_A11Y", "atspi");
            }
            let app = Runtime::spawn(app_cmd)
                .map_err(|e| CaptureError::target(format!("launch '{}': {e}", target.command)))?;
            session.adopt(app);
            Runtime::sleep(environment.warmup_ms).await;
            Ok(Box::new(session))
        }
    }
}

//! `VisionDetector` implementation for [`CommandVisionDetector`], generated for both flavours.

#[maybe_async_cfg::maybe(
    idents(
        flavour(sync = "sync", async = "asynchronous"),
        rt(sync = "rt_sync", async = "rt_async")
    ),
    sync(feature = "sync"),
    async(feature = "async")
)]
pub(crate) mod flavour {
    use crate::backend::CommandVisionDetector;
    use crate::common::rt::Runtime;
    use crate::common::traits::flavour::VisionDetector;
    use crate::session::CaptureError;
    use rupicola_protocol::UiSnapshot;
    use std::path::Path;

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl VisionDetector for CommandVisionDetector {
        async fn detect(
            &self,
            png: &Path,
            viewport: [u32; 2],
            scale: f64,
        ) -> Result<UiSnapshot, CaptureError> {
            let output = Runtime::output(self.command(png, viewport, scale))
                .await
                .map_err(|e| {
                    CaptureError::environment(format!(
                        "run vision detector '{}': {e}",
                        self.program.display()
                    ))
                })?;
            if !output.status.success() {
                return Err(CaptureError::target(format!(
                    "vision detector '{}' exited with {}: {}",
                    self.program.display(),
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            Self::parse_stdout(&output.stdout, viewport, scale).map_err(CaptureError::target)
        }
    }
}

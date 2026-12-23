//! `VisionDetector` implementation for [`CommandVisionDetector`].

use crate::backend::CommandVisionDetector;
use crate::common::runtime::{Runtime, WORK_LIMIT};
use crate::common::traits::VisionDetector;
use crate::session::CaptureError;
use jacana_protocol::UiSnapshot;
use std::path::Path;

impl VisionDetector for CommandVisionDetector {
    fn detect(
        &self,
        png: &Path,
        viewport: [u32; 2],
        scale: f64,
    ) -> Result<UiSnapshot, CaptureError> {
        let output = Runtime::output_within(self.command(png, viewport, scale), WORK_LIMIT)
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

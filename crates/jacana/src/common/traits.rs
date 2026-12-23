//! The session contract.

use crate::session::{
    Capabilities, CaptureError, Checkpoint, Clip, EffectiveEnvironment, Environment, Target,
    WaitCondition,
};
use jacana_protocol::{UiAction, UiSnapshot};
use std::path::Path;

/// A running capture of one target.
pub trait CaptureSession: Send {
    /// # Errors
    ///
    /// Fails when the target does not accept the action.
    fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError>;

    /// # Errors
    ///
    /// Fails when the condition is not met in time.
    fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError>;

    /// The UI tree of what the target shows now, with all its text, whatever the environment's
    /// [`crate::session::UiTreeMode`] keeps in checkpoints. Only backends with
    /// [`crate::session::Capability::UiTree`] override it.
    ///
    /// # Errors
    ///
    /// Fails when the backend has no tree, or it cannot be read.
    fn observe(&mut self) -> Result<UiSnapshot, CaptureError> {
        Err(CaptureError::environment("this backend has no UI tree"))
    }

    /// # Errors
    ///
    /// Fails when the frame cannot be grabbed.
    fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError>;

    /// Like [`Self::screenshot`], of the whole scrollable page. Only backends with
    /// [`crate::session::Capability::FullPage`] override it.
    ///
    /// # Errors
    ///
    /// Fails when the backend cannot shoot more than what it shows, or the frame cannot be
    /// grabbed.
    fn screenshot_full_page(&mut self, _id: &str) -> Result<Checkpoint, CaptureError> {
        Err(CaptureError::environment(
            "this backend cannot take a full-page checkpoint",
        ))
    }

    /// # Errors
    ///
    /// Fails when recording cannot start.
    fn start_recording(&mut self) -> Result<(), CaptureError>;

    /// # Errors
    ///
    /// Fails when no recording is running or it cannot be finished.
    fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError>;

    /// Actual runtime environment observed by this session, when known.
    fn effective_environment(&self) -> Option<EffectiveEnvironment> {
        None
    }

    /// Stops the target and everything started for it. Called exactly once, even after
    /// a failed step.
    ///
    /// # Errors
    ///
    /// Fails when cleanup does not complete.
    fn finish(self: Box<Self>) -> Result<(), CaptureError>;
}

/// A way of capturing: knows what it can do and how to start a [`CaptureSession`].
pub trait CaptureBackend: Send + Sync {
    fn id(&self) -> &'static str;

    fn capabilities(&self) -> Capabilities;

    /// Launches `target` in `environment`; files go under `out`.
    ///
    /// # Errors
    ///
    /// [`crate::session::ErrorClass::Environment`] when tools are missing,
    /// [`crate::session::ErrorClass::Target`] when the target does not come up.
    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError>;
}

/// Pluggable vision/OCR detector that turns a captured PNG into a [`UiSnapshot`].
pub trait VisionDetector: Send + Sync {
    /// Detects UI elements on `png`, returning a [`UiSnapshot`] with
    /// [`jacana_protocol::SnapshotSource::Vision`].
    ///
    /// # Errors
    ///
    /// Fails when `png` cannot be read or the detector encounters an error.
    fn detect(
        &self,
        png: &Path,
        viewport: [u32; 2],
        scale: f64,
    ) -> Result<UiSnapshot, CaptureError>;
}

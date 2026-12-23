//! Error messages several backends report.

pub(crate) const RECORDING_RUNNING: &str = "a recording is already running";
pub(crate) const NO_RECORDING: &str = "no recording is running";
pub(crate) const NO_FFMPEG: &str =
    "jacana was built without ffmpeg: enable its `ffmpeg` or `ffmpeg-vendored` feature";
pub(crate) const NO_FRAMES: &str = "the recording has no frames";
pub(crate) const DRIVER_NO_PIPES: &str = "the driver has no pipes";
pub(crate) const DRIVER_EXITED: &str = "the driver exited unexpectedly";

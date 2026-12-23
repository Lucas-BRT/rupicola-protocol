//! Error messages several backends report.

pub(crate) const RECORDING_RUNNING: &str = "a recording is already running";
pub(crate) const NO_RECORDING: &str = "no recording is running";
pub(crate) const NO_FFMPEG: &str =
    "jacana was built without ffmpeg: enable its `ffmpeg` or `ffmpeg-vendored` feature";
pub(crate) const FFMPEG_NOT_FOUND: &str = "found no `ffmpeg` to run: install it, name one in \
     JACANA_FFMPEG_BIN, or build jacana with its `ffmpeg-vendored` feature";
pub(crate) const NO_FRAMES: &str = "the recording has no frames";

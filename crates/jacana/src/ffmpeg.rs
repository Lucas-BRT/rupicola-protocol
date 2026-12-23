//! Which `ffmpeg` records clips, takes Linux desktop screenshots and draws annotations.
//!
//! The `ffmpeg` feature runs the one installed on the machine. `ffmpeg-vendored` also brings
//! one: the build downloads a pinned static build, checks its SHA-256 and leaves it in Cargo's
//! target directory. That build includes x264, so it is under the GPL: a program that ships it
//! must follow that licence for it. A copy of the licence sits in the folder above the binary's.

use crate::backend::messages::NO_FFMPEG;
use crate::session::CaptureError;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

/// Names the program to run, whichever feature is on.
const FFMPEG_ENV_VAR: &str = "JACANA_FFMPEG_BIN";

/// The `ffmpeg` that runs: the one `JACANA_FFMPEG_BIN` names; with `ffmpeg-vendored`, the one
/// next to the running executable, then the one the build downloaded; otherwise `ffmpeg`, to be
/// found on `PATH`.
///
/// The downloaded one stays on the machine that built the program. To distribute the program,
/// copy this file next to its executable.
#[must_use]
pub fn path() -> PathBuf {
    chosen(std::env::var_os(FFMPEG_ENV_VAR))
}

fn chosen(named: Option<OsString>) -> PathBuf {
    named
        .filter(|name| !name.is_empty())
        .map_or_else(provided, PathBuf::from)
}

#[cfg(feature = "ffmpeg-vendored")]
fn provided() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX)))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(env!("JACANA_VENDORED_FFMPEG")))
}

#[cfg(not(feature = "ffmpeg-vendored"))]
fn provided() -> PathBuf {
    PathBuf::from("ffmpeg")
}

/// Lets a backend refuse to record frames this build does not encode.
///
/// # Errors
///
/// An environment error when the `ffmpeg` feature is off.
pub(crate) fn require() -> Result<(), CaptureError> {
    if cfg!(feature = "ffmpeg") {
        Ok(())
    } else {
        Err(CaptureError::environment(NO_FFMPEG))
    }
}

pub(crate) fn command() -> Command {
    Command::new(path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_ffmpeg_wins_and_an_empty_name_is_ignored() {
        assert_eq!(
            chosen(Some("/opt/ffmpeg".into())),
            PathBuf::from("/opt/ffmpeg")
        );
        assert_eq!(chosen(Some(OsString::new())), chosen(None));
    }

    #[cfg(feature = "ffmpeg-vendored")]
    #[test]
    fn the_vendored_ffmpeg_runs() {
        let output = Command::new(chosen(None)).arg("-version").output().unwrap();
        assert!(output.status.success());
    }
}

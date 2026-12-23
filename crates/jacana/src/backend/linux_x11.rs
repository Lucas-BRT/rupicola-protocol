use crate::session::Target;
use std::process::{Command, Stdio};

/// Headless Linux X11 backend using `Xvfb` + `ffmpeg -f x11grab`.
#[derive(Clone, Debug, Default)]
pub struct LinuxX11Backend {
    /// X display to start; the first free one when unset. A display already in use is an error.
    pub display_num: Option<u16>,
}

impl LinuxX11Backend {
    /// The command that starts the target on `display`.
    pub(crate) fn app(target: &Target, display: &str) -> Command {
        let mut command = Command::new(&target.command);
        command
            .args(&target.args)
            .env("GDK_BACKEND", "x11")
            .env("GSK_RENDERER", "cairo")
            .env("DISPLAY", display)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }
}

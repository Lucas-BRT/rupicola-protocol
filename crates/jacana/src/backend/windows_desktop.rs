use std::process::{Command, Stdio};

/// Windows desktop backend: runs an application on the desktop of the logged-in user, reads its
/// tree through UI Automation, and grabs the screen with `ffmpeg`.
///
/// Windows has one desktop, one mouse and one keyboard, and a session uses them: the target's
/// window goes to the top left corner of the primary screen, over every other, and nobody can
/// work on the machine meanwhile. Run it on a virtual machine, or on another one through
/// [`RemoteBackend`](crate::RemoteBackend).
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsDesktopBackend;

impl WindowsDesktopBackend {
    /// The command that starts the target.
    pub(crate) fn app((command, args): (&str, &[String])) -> Command {
        let mut command = Command::new(command);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }
}

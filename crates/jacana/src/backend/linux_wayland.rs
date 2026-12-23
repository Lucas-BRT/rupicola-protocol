use crate::backend::session_bus::{RUNTIME_DIR, SessionBus};
use crate::session::Target;
use std::path::Path;
use std::process::{Command, Stdio};

/// Milliseconds between looks for the compositor's socket, and how many looks.
pub(crate) const SOCKET_POLLS: u32 = 50;
pub(crate) const SOCKET_POLL_MS: u64 = 100;
/// Compositor log, written next to the capture files.
pub(crate) const COMPOSITOR_LOG: &str = "compositor.log";
/// Folders of the private scratch directory, next to the runtime directory.
pub(crate) const SCRATCH_DIRS: [&str; 4] = ["home", "config", "cache", "data"];

/// Headless Linux Wayland backend: a nested compositor (`cosmic-comp`, or another that can draw in
/// an X11 window) on a virtual X display, which `ffmpeg` grabs.
#[derive(Clone, Debug)]
pub struct LinuxWaylandBackend {
    pub compositor: String,
    /// X display to start for the nested compositor to draw on; the first free one when unset.
    /// A display already in use is an error.
    pub display_num: Option<u16>,
}

impl Default for LinuxWaylandBackend {
    fn default() -> Self {
        Self {
            compositor: "cosmic-comp".to_owned(),
            display_num: None,
        }
    }
}

impl LinuxWaylandBackend {
    /// The environment every process of the session shares: private runtime, home and
    /// bus, so nothing touches the user's own desktop session.
    fn private_env(command: &mut Command, scratch: &Path) {
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", scratch.join("home"))
            .env("XDG_CONFIG_HOME", scratch.join("config"))
            .env("XDG_CACHE_HOME", scratch.join("cache"))
            .env("XDG_DATA_HOME", scratch.join("data"))
            .env("LIBGL_ALWAYS_SOFTWARE", "1");
        SessionBus::offer(command, &scratch.join(RUNTIME_DIR));
    }

    /// The command that starts the nested compositor on `display`, logging to `log`.
    pub(crate) fn compositor(&self, display: &str, scratch: &Path, log: Stdio) -> Command {
        let mut command = Command::new(&self.compositor);
        Self::private_env(&mut command, scratch);
        command
            .env("DISPLAY", display)
            .env("COSMIC_BACKEND", "winit")
            .stdout(Stdio::null())
            .stderr(log);
        command
    }

    /// The command that starts the target as a client of the compositor's `socket`.
    pub(crate) fn app(target: &Target, scratch: &Path, socket: &str) -> Command {
        let mut command = Command::new(&target.command);
        Self::private_env(&mut command, scratch);
        command
            .args(&target.args)
            .env("WAYLAND_DISPLAY", socket)
            .env("GDK_BACKEND", "wayland")
            .env("QT_QPA_PLATFORM", "wayland")
            .env("WINIT_UNIX_BACKEND", "wayland")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Which of the runtime directory's entries is a Wayland socket.
    pub(crate) fn socket_among(names: impl Iterator<Item = String>) -> Option<String> {
        names
            .into_iter()
            .find(|name| name.starts_with("wayland-") && Path::new(name).extension().is_none())
    }

    /// The message for a compositor that never created its socket.
    pub(crate) fn no_socket(out: &Path) -> String {
        format!(
            "the nested compositor did not create a Wayland socket; see {}",
            out.join(COMPOSITOR_LOG).display()
        )
    }
}

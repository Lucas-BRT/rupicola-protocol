use crate::backend::session_bus::{RUNTIME_DIR, SessionBus};
use std::path::Path;
use std::process::{Command, Stdio};

/// Milliseconds between looks for the compositor's socket, and how many looks.
pub(crate) const SOCKET_POLLS: u32 = 50;
pub(crate) const SOCKET_POLL_MS: u64 = 100;
/// Compositor log, written next to the capture files.
pub(crate) const COMPOSITOR_LOG: &str = "compositor.log";
/// Folders of the private scratch directory, next to the runtime directory.
pub(crate) const SCRATCH_DIRS: [&str; 4] = ["home", "config", "cache", "data"];

/// The compositor used unless another is named.
const WESTON: &str = "weston";

/// Headless Linux Wayland backend: a nested compositor on a virtual X display, which `ffmpeg`
/// grabs.
///
/// `weston`, the default, shows the application alone and over the whole screen, so widgets can be
/// acted on by name. Another compositor that can draw in an X11 window, such as `cosmic-comp`,
/// puts the window where it likes, and only takes positions.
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
            compositor: WESTON.to_owned(),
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

    /// Whether the compositor gives the application the whole screen.
    pub(crate) fn is_kiosk(&self) -> bool {
        Path::new(&self.compositor)
            .file_name()
            .is_some_and(|name| name == WESTON)
    }

    /// The command that starts the nested compositor on `display`, logging to `log`.
    pub(crate) fn compositor(
        &self,
        display: &str,
        [width, height]: [u32; 2],
        scratch: &Path,
        log: Stdio,
    ) -> Command {
        let mut command = Command::new(&self.compositor);
        Self::private_env(&mut command, scratch);
        if self.is_kiosk() {
            // It would blank the screen after a while without input.
            command.args(["--backend=x11", "--shell=kiosk", "--idle-time=0"]);
            command.args([format!("--width={width}"), format!("--height={height}")]);
        }
        command
            .env("DISPLAY", display)
            .env("COSMIC_BACKEND", "winit")
            .stdout(Stdio::null())
            .stderr(log);
        command
    }

    /// The command that starts the target as a client of the compositor's `socket`.
    pub(crate) fn app((command, args): (&str, &[String]), scratch: &Path, socket: &str) -> Command {
        let mut command = Command::new(command);
        Self::private_env(&mut command, scratch);
        command
            .args(args)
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

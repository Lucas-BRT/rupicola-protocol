use crate::session::Target;
use std::path::Path;
use std::process::{Command, Stdio};

/// Milliseconds between looks for the compositor's socket, and how many looks.
pub(crate) const SOCKET_POLLS: u32 = 50;
pub(crate) const SOCKET_POLL_MS: u64 = 100;
/// Name of the D-Bus socket inside the private runtime directory.
const BUS_SOCKET: &str = "bus";
/// Configuration of the private bus, inside the scratch directory.
pub(crate) const BUS_CONFIG_FILE: &str = "bus.conf";
/// A session bus that starts no services. With the system's own configuration it would start
/// portals and the like, which cannot work in the session, and GTK waits for their answers
/// before it opens a window.
pub(crate) const BUS_CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;
/// Compositor log, written next to the capture files.
pub(crate) const COMPOSITOR_LOG: &str = "compositor.log";
/// Folders of the private scratch directory; the first is the runtime directory.
pub(crate) const SCRATCH_DIRS: [&str; 5] = ["runtime", "home", "config", "cache", "data"];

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
        let runtime = scratch.join("runtime");
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", scratch.join("home"))
            .env("XDG_CONFIG_HOME", scratch.join("config"))
            .env("XDG_CACHE_HOME", scratch.join("cache"))
            .env("XDG_DATA_HOME", scratch.join("data"))
            .env("XDG_RUNTIME_DIR", &runtime)
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", runtime.join(BUS_SOCKET).display()),
            )
            .env("LIBGL_ALWAYS_SOFTWARE", "1");
    }

    /// The command that starts the private D-Bus daemon.
    pub(crate) fn bus(config: &Path, runtime: &Path) -> Command {
        let mut command = Command::new("dbus-daemon");
        command
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .arg(format!(
                "--address=unix:path={}",
                runtime.join(BUS_SOCKET).display()
            ))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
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

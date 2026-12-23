use crate::backend::session_bus::SessionBus;
use crate::session::Target;
use std::path::Path;
use std::process::{Command, Stdio};

/// Headless Linux X11 backend using `Xvfb` + `ffmpeg -f x11grab`.
#[derive(Clone, Debug, Default)]
pub struct LinuxX11Backend {
    /// X display to start; the first free one when unset. A display already in use is an error.
    pub display_num: Option<u16>,
}

impl LinuxX11Backend {
    /// The command that starts the target on `display`, with `runtime` as its runtime directory.
    ///
    /// Toolkits prefer the user's own Wayland desktop to `display` when they can reach it.
    pub(crate) fn app(target: &Target, display: &str, runtime: &Path) -> Command {
        let mut command = Command::new(&target.command);
        command
            .args(&target.args)
            .env("GDK_BACKEND", "x11")
            .env("GSK_RENDERER", "cairo")
            .env("QT_QPA_PLATFORM", "xcb")
            .env("XDG_SESSION_TYPE", "x11")
            .env("DISPLAY", display)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        SessionBus::offer(&mut command, runtime);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn the_app_cannot_reach_the_desktop_of_the_user() {
        let target = Target {
            command: "app".to_owned(),
            args: Vec::new(),
        };
        let command = LinuxX11Backend::app(&target, ":99", Path::new("/scratch/runtime"));
        let value = |name: &str| {
            command
                .get_envs()
                .find_map(|(key, value)| (key == name).then_some(value))
                .unwrap_or_else(|| panic!("{name} is inherited"))
        };
        assert_eq!(value("DISPLAY"), Some(OsStr::new(":99")));
        assert_eq!(value("WAYLAND_DISPLAY"), None);
        assert_eq!(value("WAYLAND_SOCKET"), None);
        assert_eq!(
            value("XDG_RUNTIME_DIR"),
            Some(OsStr::new("/scratch/runtime"))
        );
        assert_eq!(
            value("DBUS_SESSION_BUS_ADDRESS"),
            Some(OsStr::new("unix:path=/scratch/runtime/bus"))
        );
    }
}

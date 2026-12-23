//! The session bus and runtime directory a captured desktop app gets instead of the user's.
//!
//! On the user's own bus, an app that is already open would answer for the captured one: the
//! new process only asks it to show itself and ends, so the user's window moves and the
//! capture stays empty.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The runtime directory, inside the session's scratch directory.
pub(crate) const RUNTIME_DIR: &str = "runtime";
/// Name of the bus's socket inside the runtime directory.
const BUS_SOCKET: &str = "bus";
/// Configuration of the bus, inside the scratch directory.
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

pub(crate) struct SessionBus;

impl SessionBus {
    /// The bus's socket in the runtime directory `runtime`.
    pub(crate) fn socket(runtime: &Path) -> PathBuf {
        runtime.join(BUS_SOCKET)
    }

    /// The command that starts the bus's daemon.
    pub(crate) fn daemon(config: &Path, runtime: &Path) -> Command {
        let mut command = Command::new("dbus-daemon");
        command
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .arg(format!(
                "--address=unix:path={}",
                Self::socket(runtime).display()
            ))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Aims `command` at `runtime` and the bus in it.
    pub(crate) fn offer(command: &mut Command, runtime: &Path) {
        command.env("XDG_RUNTIME_DIR", runtime).env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", Self::socket(runtime).display()),
        );
    }
}

//! Isolated Linux AT-SPI accessibility bus and snapshot collector.
//!
//! Spawns a private `dbus-daemon` + `at-spi2-registryd` inside the session's scratch
//! directory so captures never touch or read the user's host desktop accessibility bus.

use jacana_protocol::{CoordinateSpace, SnapshotSource, UiSnapshot, WidgetKind, WidgetNode};
use std::path::Path;
use std::process::{Command, Stdio};

/// Embedded Python script that walks an isolated AT-SPI bus via `gi.repository.Atspi`.
pub(crate) const ATSPI_SNAPSHOT_PY: &str = include_str!("../atspi_snapshot.py");
/// Socket filename created inside the session's private scratch directory.
pub(crate) const ATSPI_SOCKET_NAME: &str = "atspi.sock";
/// Milliseconds between looks for the private `dbus-daemon`'s socket, and how many looks.
pub(crate) const ATSPI_BUS_POLL_MS: u64 = 10;
pub(crate) const ATSPI_BUS_POLLS: u32 = 300;
/// Milliseconds `at-spi2-registryd` gets to take its name on the bus.
pub(crate) const ATSPI_BUS_SETTLE_MS: u64 = 250;

const DBUS_DAEMON: &str = "dbus-daemon";
const SYSTEM_PYTHON: &str = "/usr/bin/python3";
const FALLBACK_PYTHON: &str = "python3";
const ATSPI_CONFIG_CANDIDATES: &[&str] = &[
    "/usr/share/defaults/at-spi2/accessibility.conf",
    "/etc/xdg/at-spi2/accessibility.conf",
];
const ATSPI_REGISTRYD_CANDIDATES: &[&str] = &[
    "/usr/libexec/at-spi2-registryd",
    "/usr/lib/at-spi2-core/at-spi2-registryd",
    "/usr/lib/at-spi2/at-spi2-registryd",
];

/// Commands for running an isolated AT-SPI bus and dumping its accessibility tree.
pub(crate) struct AtspiBus;

impl AtspiBus {
    /// Returns the `unix:path=...` D-Bus address for a socket inside `scratch`.
    pub(crate) fn address(scratch: &Path) -> String {
        format!("unix:path={}", scratch.join(ATSPI_SOCKET_NAME).display())
    }

    /// Finds the system AT-SPI `accessibility.conf` config file.
    pub(crate) fn config_path() -> Option<&'static Path> {
        ATSPI_CONFIG_CANDIDATES
            .iter()
            .map(Path::new)
            .find(|path| path.is_file())
    }

    /// Finds the `at-spi2-registryd` binary.
    pub(crate) fn registryd_path() -> Option<&'static Path> {
        ATSPI_REGISTRYD_CANDIDATES
            .iter()
            .map(Path::new)
            .find(|path| path.is_file())
    }

    /// Returns the `dbus-daemon` command hosting the private AT-SPI bus at `address`.
    pub(crate) fn daemon(config: &Path, address: &str) -> Command {
        let mut command = Command::new(DBUS_DAEMON);
        command
            .arg(format!("--config-file={}", config.display()))
            .arg(format!("--address={address}"))
            .arg("--nofork")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Returns the `at-spi2-registryd` command bound to `address`.
    pub(crate) fn registryd(binary: &Path, address: &str) -> Command {
        let mut command = Command::new(binary);
        command
            .arg("--dbus-name=org.a11y.atspi.Registry")
            .env("AT_SPI_BUS_ADDRESS", address)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Returns the Python command that walks `address` and prints a JSON [`UiSnapshot`].
    pub(crate) fn snapshot(address: &str, viewport: [u32; 2], scale: f64) -> Command {
        let python = if Path::new(SYSTEM_PYTHON).is_file() {
            SYSTEM_PYTHON
        } else {
            FALLBACK_PYTHON
        };
        let mut command = Command::new(python);
        command
            .args([
                "-c",
                ATSPI_SNAPSHOT_PY,
                &viewport[0].to_string(),
                &viewport[1].to_string(),
                &scale.to_string(),
            ])
            .env("AT_SPI_BUS_ADDRESS", address)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

/// Normalizes a raw [`UiSnapshot`] parsed from `atspi_snapshot.py`.
pub(crate) struct AtspiTree;

impl AtspiTree {
    /// Marks the tree as [`SnapshotSource::Atspi`] and classifies every node into [`WidgetKind`].
    pub(crate) fn finish(mut tree: UiSnapshot) -> UiSnapshot {
        tree.source = SnapshotSource::Atspi;
        tree.coordinate_space = CoordinateSpace::Window { origin: [0.0, 0.0] };
        tree.effective_scale_factor = Some(tree.scale_factor);
        Self::classify(&mut tree.root);
        tree
    }

    fn classify(node: &mut WidgetNode) {
        node.kind = WidgetKind::from_atspi_role(&node.role);
        for child in &mut node.children {
            Self::classify(child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jacana_protocol::{Rect, ToolkitKind, WidgetState};

    #[test]
    fn finish_marks_atspi_source_and_classifies_roles() {
        let raw = UiSnapshot {
            protocol_version: 1,
            app_id: "gtk4-notes".to_owned(),
            toolkit: ToolkitKind::Gtk4,
            title: Some("Notes".to_owned()),
            viewport: [640, 480],
            scale_factor: 1.0,
            effective_scale_factor: None,
            coordinate_space: CoordinateSpace::Viewport,
            timestamp_ms: 1,
            source: SnapshotSource::Adapter,
            root: WidgetNode {
                id: "frame-0".to_owned(),
                role: "frame".to_owned(),
                kind: WidgetKind::Other,
                label: Some("Notes".to_owned()),
                value: None,
                bounds: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 640.0,
                    height: 480.0,
                },
                state: WidgetState::default(),
                style_hint: None,
                style: None,
                confidence: None,
                interactable: None,
                children: vec![WidgetNode {
                    id: "push-button-0-0".to_owned(),
                    role: "push button".to_owned(),
                    kind: WidgetKind::Other,
                    label: Some("Add note".to_owned()),
                    value: None,
                    bounds: Rect {
                        x: 540.0,
                        y: 78.0,
                        width: 90.0,
                        height: 34.0,
                    },
                    state: WidgetState::default(),
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![],
                }],
            },
        };

        let finished = AtspiTree::finish(raw);
        assert_eq!(finished.source, SnapshotSource::Atspi);
        assert_eq!(
            finished.coordinate_space,
            CoordinateSpace::Window { origin: [0.0, 0.0] }
        );
        assert_eq!(finished.root.kind, WidgetKind::Window);
        assert_eq!(finished.root.children[0].kind, WidgetKind::Button);
    }

    #[test]
    fn atspi_address_and_snapshot_command_use_isolated_socket() {
        let addr = AtspiBus::address(Path::new("/tmp/test-scratch"));
        assert_eq!(addr, "unix:path=/tmp/test-scratch/atspi.sock");
        let cmd = AtspiBus::snapshot(&addr, [640, 480], 2.0);
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(envs.iter().any(|(k, v)| {
            *k == "AT_SPI_BUS_ADDRESS" && *v == Some(std::ffi::OsStr::new(&addr))
        }));
    }
}

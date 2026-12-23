//! Host OS dependency and capability probing across all capture backends.

#[cfg(all(windows, feature = "ffmpeg"))]
use crate::backend::WindowsDesktopBackend;
use crate::backend::android_adb::ADB;
use crate::backend::{AndroidAdbBackend, CdpBackend, FirefoxBackend};
#[cfg(all(unix, feature = "ffmpeg"))]
use crate::backend::{LinuxWaylandBackend, LinuxX11Backend};
#[cfg(feature = "ffmpeg")]
use crate::common::desktop::AT_THE_ORIGIN;
#[cfg(all(unix, feature = "ffmpeg"))]
use crate::common::desktop::PLACED_BY_OTHERS;
use crate::common::runtime::Runtime;
use crate::common::traits::CaptureBackend;
use crate::session::{BackendKind, BackendReport};
#[cfg(feature = "ffmpeg")]
use std::path::PathBuf;

#[cfg(feature = "ffmpeg")]
const FFMPEG_TOOL: &str = "ffmpeg";
#[cfg(all(unix, feature = "ffmpeg"))]
const XVFB_TOOL: &str = "Xvfb";
#[cfg(all(unix, feature = "ffmpeg"))]
const PYTHON3_TOOL: &str = "python3";
#[cfg(all(unix, feature = "ffmpeg"))]
const DBUS_DAEMON_TOOL: &str = "dbus-daemon";
#[cfg(all(unix, feature = "ffmpeg"))]
const WAYLAND_COMPOSITORS: [&str; 2] = ["weston", "cosmic-comp"];

const CHROMIUM_DEP: &str = "chromium | google-chrome | brave | microsoft-edge";
const CHROMIUM_GUIDANCE: &str = "Install a Chromium-family browser using your OS package manager (e.g. `apt install chromium`, `brew install --cask chromium`) or from https://www.chromium.org/getting-involved/download-chromium/.";
#[cfg(all(unix, feature = "ffmpeg"))]
const X11_GUIDANCE: &str = "Install Xvfb and ffmpeg; for the UI tree and widgets by name, dbus-daemon, at-spi2-core and python3-gi (e.g. `apt install xvfb ffmpeg python3-gi at-spi2-core dbus`).";
#[cfg(all(unix, feature = "ffmpeg"))]
const WAYLAND_GUIDANCE: &str = "Install Xvfb, ffmpeg, python3, dbus-daemon, and weston (e.g. `apt install xvfb ffmpeg python3-gi at-spi2-core dbus weston`), or cosmic-comp.";
#[cfg(all(windows, feature = "ffmpeg"))]
const WINDOWS_GUIDANCE: &str =
    "Install ffmpeg (e.g. `winget install ffmpeg`), or build with the `ffmpeg-vendored` feature.";
const ADB_GUIDANCE: &str =
    "Install Android Platform Tools (`adb`) from https://developer.android.com/tools/adb.";
const FIREFOX_DEP: &str = "firefox";
const FIREFOX_GUIDANCE: &str = "Install Firefox using your OS package manager (e.g. `apt install firefox`, `brew install --cask firefox`) or from https://www.mozilla.org/firefox/, or name one in JACANA_FIREFOX_BIN.";

/// A browser installed on this machine: a Chromium-family one, or else Firefox.
#[must_use]
pub fn installed_browser() -> Option<Box<dyn CaptureBackend>> {
    if let Some(chromium) = CdpBackend::discover() {
        return Some(Box::new(chromium));
    }
    FirefoxBackend::discover().map(|firefox| Box::new(firefox) as Box<dyn CaptureBackend>)
}

fn probe_cdp() -> BackendReport {
    let detected = CdpBackend::installed();
    let available = !detected.is_empty();
    let missing = if available {
        Vec::new()
    } else {
        vec![CHROMIUM_DEP.to_owned()]
    };
    let (id, capabilities) = ("web-chromium-cdp", CdpBackend::CAPABILITIES);

    BackendReport {
        id: id.to_owned(),
        label: "Chromium CDP (Web)".to_owned(),
        kind: BackendKind::Web,
        available,
        capabilities,
        detected_binaries: detected,
        missing_dependencies: missing,
        install_guidance: CHROMIUM_GUIDANCE.to_owned(),
    }
}

/// The `ffmpeg` this build runs, when it is there.
#[cfg(feature = "ffmpeg")]
fn resolve_ffmpeg() -> Option<PathBuf> {
    Runtime::find_program(crate::ffmpeg::path())
}

#[cfg(all(unix, feature = "ffmpeg"))]
fn probe_x11() -> BackendReport {
    let mut detected = Vec::new();
    let mut missing = Vec::new();
    if let Some(path) = resolve_ffmpeg() {
        detected.push(path);
    } else {
        missing.push(FFMPEG_TOOL.to_owned());
    }
    for tool in [XVFB_TOOL, PYTHON3_TOOL] {
        if let Some(path) = Runtime::find_program(tool) {
            detected.push(path);
        } else {
            missing.push(tool.to_owned());
        }
    }
    BackendReport {
        id: "linux-x11-xvfb".to_owned(),
        label: "Linux X11 (Xvfb + ffmpeg)".to_owned(),
        kind: BackendKind::Desktop,
        available: missing.is_empty(),
        capabilities: AT_THE_ORIGIN,
        detected_binaries: detected,
        missing_dependencies: missing,
        install_guidance: X11_GUIDANCE.to_owned(),
    }
}

#[cfg(all(unix, feature = "ffmpeg"))]
fn probe_wayland() -> BackendReport {
    let mut detected = Vec::new();
    let mut missing = Vec::new();
    if let Some(path) = resolve_ffmpeg() {
        detected.push(path);
    } else {
        missing.push(FFMPEG_TOOL.to_owned());
    }
    for tool in [XVFB_TOOL, PYTHON3_TOOL, DBUS_DAEMON_TOOL] {
        if let Some(path) = Runtime::find_program(tool) {
            detected.push(path);
        } else {
            missing.push(tool.to_owned());
        }
    }
    let found = WAYLAND_COMPOSITORS.map(Runtime::find_program);
    // Only `cosmic-comp`: the backend has to be told to use it, and can do less.
    let floating = found[0].is_none() && found[1].is_some();
    if found.iter().all(Option::is_none) {
        missing.push(WAYLAND_COMPOSITORS.join(" | "));
    }
    detected.extend(found.into_iter().flatten());
    BackendReport {
        id: "linux-wayland-nested".to_owned(),
        label: "Linux Wayland (Nested Compositor)".to_owned(),
        kind: BackendKind::Desktop,
        available: missing.is_empty(),
        capabilities: if floating {
            PLACED_BY_OTHERS
        } else {
            AT_THE_ORIGIN
        },
        detected_binaries: detected,
        missing_dependencies: missing,
        install_guidance: WAYLAND_GUIDANCE.to_owned(),
    }
}

#[cfg(all(windows, feature = "ffmpeg"))]
fn probe_windows() -> BackendReport {
    let ffmpeg = resolve_ffmpeg();
    BackendReport {
        id: "windows-desktop".to_owned(),
        label: "Windows desktop (UI Automation + ffmpeg)".to_owned(),
        kind: BackendKind::Desktop,
        available: ffmpeg.is_some(),
        capabilities: AT_THE_ORIGIN,
        missing_dependencies: if ffmpeg.is_some() {
            Vec::new()
        } else {
            vec![FFMPEG_TOOL.to_owned()]
        },
        detected_binaries: ffmpeg.into_iter().collect(),
        install_guidance: WINDOWS_GUIDANCE.to_owned(),
    }
}

fn probe_android() -> BackendReport {
    let mut detected = Vec::new();
    let mut missing = Vec::new();
    if let Some(path) = Runtime::find_program(ADB) {
        detected.push(path);
    } else {
        missing.push(ADB.to_owned());
    }
    BackendReport {
        id: "mobile-android-adb".to_owned(),
        label: "Android (ADB)".to_owned(),
        kind: BackendKind::Mobile,
        available: missing.is_empty(),
        capabilities: AndroidAdbBackend::CAPABILITIES,
        detected_binaries: detected,
        missing_dependencies: missing,
        install_guidance: ADB_GUIDANCE.to_owned(),
    }
}

fn probe_firefox() -> BackendReport {
    let detected = FirefoxBackend::installed();
    let available = !detected.is_empty();
    BackendReport {
        id: "web-firefox".to_owned(),
        label: "Firefox (Web)".to_owned(),
        kind: BackendKind::Web,
        available,
        capabilities: FirefoxBackend::CAPABILITIES,
        detected_binaries: detected,
        missing_dependencies: if available {
            Vec::new()
        } else {
            vec![FIREFOX_DEP.to_owned()]
        },
        install_guidance: FIREFOX_GUIDANCE.to_owned(),
    }
}

/// The backend that calls itself `id`, as [`probe_environment`] lists them, set up as its
/// `default` or `discover` does. `None` for one this platform does not have, or a browser that is
/// not installed.
#[must_use]
pub fn backend_named(id: &str) -> Option<Box<dyn CaptureBackend>> {
    type Find = fn() -> Option<Box<dyn CaptureBackend>>;
    fn boxed(backend: impl CaptureBackend + 'static) -> Box<dyn CaptureBackend> {
        Box::new(backend)
    }
    let backends: &[Find] = &[
        || CdpBackend::discover().map(boxed),
        || FirefoxBackend::discover().map(boxed),
        #[cfg(all(unix, feature = "ffmpeg"))]
        || Some(boxed(LinuxX11Backend::default())),
        #[cfg(all(unix, feature = "ffmpeg"))]
        || Some(boxed(LinuxWaylandBackend::default())),
        #[cfg(all(windows, feature = "ffmpeg"))]
        || Some(boxed(WindowsDesktopBackend)),
        || Some(boxed(AndroidAdbBackend::default())),
    ];
    backends
        .iter()
        .filter_map(|find| find())
        .find(|backend| backend.id() == id)
}

/// Probes the host OS for every supported capture backend, reporting detected binaries,
/// missing dependencies, capabilities, and OS installation guidance.
#[must_use]
pub fn probe_environment() -> Vec<BackendReport> {
    vec![
        probe_cdp(),
        probe_firefox(),
        #[cfg(all(unix, feature = "ffmpeg"))]
        probe_x11(),
        #[cfg(all(unix, feature = "ffmpeg"))]
        probe_wayland(),
        #[cfg(all(windows, feature = "ffmpeg"))]
        probe_windows(),
        probe_android(),
    ]
}

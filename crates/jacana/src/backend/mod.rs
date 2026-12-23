//! The backends as their users configure them, with the commands they start and what reads
//! the answers. The sessions that drive those commands are in `common`.

pub(crate) mod android_adb;
pub(crate) mod android_ui;
#[cfg(feature = "ffmpeg")]
pub(crate) mod annotate;
#[cfg_attr(
    not(feature = "ffmpeg"),
    allow(dead_code, reason = "only the desktop backends use all of it")
)]
pub(crate) mod artifacts;
pub(crate) mod base64;
pub(crate) mod cdp;
#[cfg(feature = "ffmpeg")]
pub(crate) mod desktop;
pub(crate) mod dom_tree;
pub(crate) mod encoder;
pub(crate) mod firefox;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_atspi;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_wayland;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_x11;
pub(crate) mod messages;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod session_bus;
pub(crate) mod tree_query;
pub(crate) mod vision;
#[cfg(all(windows, feature = "ffmpeg"))]
pub(crate) mod windows_desktop;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod xvfb;

pub use android_adb::AndroidAdbBackend;
pub use cdp::CdpBackend;
pub use firefox::FirefoxBackend;
#[cfg(all(unix, feature = "ffmpeg"))]
pub use linux_wayland::LinuxWaylandBackend;
#[cfg(all(unix, feature = "ffmpeg"))]
pub use linux_x11::LinuxX11Backend;
pub use vision::{CommandVisionDetector, VisionDetection};
#[cfg(all(windows, feature = "ffmpeg"))]
pub use windows_desktop::WindowsDesktopBackend;

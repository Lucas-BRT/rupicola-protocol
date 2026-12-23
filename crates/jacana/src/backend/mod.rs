//! The backends as their users configure them, with the commands they start and what reads
//! the answers. The sessions that drive those commands are in `common`.

pub(crate) mod android_adb;
pub(crate) mod android_ui;
#[cfg(feature = "ffmpeg")]
pub(crate) mod annotate;
#[cfg_attr(
    not(all(unix, feature = "ffmpeg")),
    allow(dead_code, reason = "only the Linux desktop backends use all of it")
)]
pub(crate) mod artifacts;
pub(crate) mod base64;
pub(crate) mod cdp;
pub(crate) mod dom_tree;
pub(crate) mod firefox;
#[cfg(unix)]
pub(crate) mod gtk_broadway;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_atspi;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_wayland;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_x11;
pub(crate) mod messages;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod session_bus;
pub(crate) mod tool;
pub(crate) mod tree_query;
pub(crate) mod vision;
pub(crate) mod web;
pub(crate) mod web_driver;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod xvfb;

pub use android_adb::AndroidAdbBackend;
pub use cdp::CdpBackend;
pub use firefox::FirefoxBackend;
#[cfg(unix)]
pub use gtk_broadway::GtkBroadwayBackend;
#[cfg(all(unix, feature = "ffmpeg"))]
pub use linux_wayland::LinuxWaylandBackend;
#[cfg(all(unix, feature = "ffmpeg"))]
pub use linux_x11::LinuxX11Backend;
pub use vision::{CommandVisionDetector, VisionDetection};
pub use web::WebBackend;

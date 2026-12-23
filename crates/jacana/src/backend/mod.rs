//! What every flavour of the backends shares: their configuration, the commands they
//! start and the logic around them. Only the waiting differs, and it lives in
//! [`crate::sync`] and [`crate::asynchronous`].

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
#[cfg(unix)]
pub(crate) mod gtk_broadway;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_atspi;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_wayland;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_x11;
pub(crate) mod messages;
pub(crate) mod tool;
pub(crate) mod vision;
pub(crate) mod web;
pub(crate) mod web_driver;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod xvfb;

pub use android_adb::AndroidAdbBackend;
pub use cdp::CdpBackend;
#[cfg(unix)]
pub use gtk_broadway::GtkBroadwayBackend;
#[cfg(all(unix, feature = "ffmpeg"))]
pub use linux_wayland::LinuxWaylandBackend;
#[cfg(all(unix, feature = "ffmpeg"))]
pub use linux_x11::LinuxX11Backend;
pub use vision::{CommandVisionDetector, VisionDetection};
pub use web::WebBackend;

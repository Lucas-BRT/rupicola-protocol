//! The sessions of every backend, and what runs a plan on them.

pub(crate) mod agent;
pub(crate) mod android_adb;
#[cfg(feature = "ffmpeg")]
pub(crate) mod annotate;
pub(crate) mod bidi;
pub(crate) mod cdp;
#[cfg(feature = "ffmpeg")]
pub(crate) mod desktop;
pub(crate) mod gate;
pub(crate) mod keys;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_wayland;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_x11;
pub(crate) mod network;
pub(crate) mod probe;
pub(crate) mod remote;
pub(crate) mod runner;
#[cfg_attr(
    not(all(unix, feature = "ffmpeg")),
    allow(dead_code, reason = "only the Linux desktop backends use all of it")
)]
pub(crate) mod runtime;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod traits;
#[cfg(all(windows, feature = "ffmpeg"))]
pub(crate) mod uia;
pub(crate) mod vision;
pub(crate) mod web_session;
#[cfg(all(windows, feature = "ffmpeg"))]
pub(crate) mod win32;
#[cfg(all(windows, feature = "ffmpeg"))]
pub(crate) mod windows_desktop;
pub(crate) mod ws;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod x11;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod xvfb;

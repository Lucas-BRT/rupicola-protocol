//! Code written once, async-first, and generated for each flavour by `maybe-async-cfg`:
//! the blocking copy lands in a `sync` module and the tokio copy in `asynchronous`. What
//! differs between the two is the small `rt_sync` / `rt_async` pair, which both expose the
//! same `Runtime`.

pub(crate) mod android_adb;
#[cfg(feature = "ffmpeg")]
pub(crate) mod annotate;
pub(crate) mod cdp;
pub(crate) mod cdp_ws;
#[cfg(unix)]
pub(crate) mod gtk_broadway;
#[cfg(any(feature = "sync", feature = "async"))]
pub(crate) mod keys;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_wayland;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod linux_x11;
pub(crate) mod network;
pub(crate) mod probe;
#[cfg(feature = "async")]
#[cfg_attr(
    not(all(unix, feature = "ffmpeg")),
    allow(dead_code, reason = "only the Linux desktop backends use all of it")
)]
pub(crate) mod rt_async;
#[cfg(feature = "sync")]
#[cfg_attr(
    not(all(unix, feature = "ffmpeg")),
    allow(dead_code, reason = "only the Linux desktop backends use all of it")
)]
pub(crate) mod rt_sync;
pub(crate) mod runner;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod traits;
pub(crate) mod vision;
pub(crate) mod web;
#[cfg(all(unix, feature = "ffmpeg"))]
pub(crate) mod xvfb;

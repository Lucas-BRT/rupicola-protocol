//! Headless capture backends and visual annotation engine built on `jacana-protocol`.
//!
//! A [`CaptureBackend`] starts a [`CaptureSession`] for a target once. [`run_plan`] drives a
//! session from a declarative [`session::Plan`], refusing up front a plan the backend cannot
//! honour unless the plan allows a degraded run.
//!
//! Calls block until they are done, and sessions are [`Send`]: from an async runtime, run them
//! on a thread that may block, such as the ones of `tokio::task::spawn_blocking`.
//!
//! Clips, annotations and the desktop backends need `ffmpeg`, and come with a feature:
//! `ffmpeg` runs the installed one and `ffmpeg-vendored` brings one. Without either, web
//! backends do not offer [`session::Capability::Video`]; Android records on the device.

mod backend;
mod common;
#[cfg(not(feature = "ffmpeg"))]
mod ffmpeg;
#[cfg(feature = "ffmpeg")]
pub mod ffmpeg;
pub mod session;

/// What `jacana-agent` does, for a program that brings its own backends.
pub mod agent {
    pub use crate::common::agent::{join, listen, serve};
}

#[cfg(all(windows, feature = "ffmpeg"))]
pub use backend::WindowsDesktopBackend;
pub use backend::{
    AndroidAdbBackend, CdpBackend, CommandVisionDetector, FirefoxBackend, VisionDetection,
};
#[cfg(all(unix, feature = "ffmpeg"))]
pub use backend::{LinuxWaylandBackend, LinuxX11Backend};
#[cfg(feature = "ffmpeg")]
pub use common::annotate::{annotate_png, annotate_som_png, annotate_video, mp4_to_gif};
pub use common::probe::{backend_named, installed_browser, probe_environment};
pub use common::remote::RemoteBackend;
pub use common::runner::{run_plan, run_plan_with_vision};
pub use common::traits::{CaptureBackend, CaptureSession, VisionDetector};

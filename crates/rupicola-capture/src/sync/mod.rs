//! Blocking capture: backends that drive their processes with `std::process` and wait
//! with `std::thread::sleep`.
//!
//! A [`CaptureBackend`] starts a [`CaptureSession`] for a target once. [`run_plan`] drives
//! a session from a declarative [`crate::session::Plan`], refusing up front a plan the backend cannot
//! honour unless the plan allows a degraded run.

pub use crate::backend::{
    AndroidAdbBackend, CdpBackend, CommandVisionDetector, VisionDetection, WebBackend,
};
#[cfg(unix)]
pub use crate::backend::{GtkBroadwayBackend, LinuxWaylandBackend, LinuxX11Backend};
pub use crate::common::annotate::sync::{
    annotate_png, annotate_som_png, annotate_video, mp4_to_gif,
};
pub use crate::common::cdp::sync::CdpDiscovery;
pub use crate::common::probe::sync::probe_environment;
pub use crate::common::runner::sync::{run_plan, run_plan_with_vision};
pub use crate::common::traits::sync::{CaptureBackend, CaptureSession, VisionDetector};
pub use crate::common::web::sync::WebDiscovery;

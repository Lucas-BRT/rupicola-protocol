//! What a capture is: the declarative [`Plan`], the [`Environment`]
//! and [`Target`] it describes, and the [`Bundle`] of files it produces.
//!
//! A backend starts a session for a target once; the session then performs actions,
//! waits, takes screenshots and records clips for as long as the plan needs, so the target
//! launches once however many checkpoints are taken. [`crate::run_plan`] runs a
//! plan.

use jacana_protocol::{SomIndex, UiSnapshot};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

mod capabilities;
mod error;
mod network;
mod plan;
mod probe;

pub use capabilities::{Capabilities, Capability};
pub use error::{CaptureError, ErrorClass};
pub use network::NetworkPolicy;
pub use plan::{Bundle, Plan, Preflight, Step};
pub use probe::{BackendKind, BackendReport};

/// Pixel ratio used when a plan does not set one.
pub(crate) const DEFAULT_SCALE: f64 = 1.0;
/// Milliseconds a target gets to settle after launch unless the plan says otherwise.
const DEFAULT_WARMUP_MS: u64 = 1200;

const fn default_scale() -> f64 {
    DEFAULT_SCALE
}

const fn default_warmup_ms() -> u64 {
    DEFAULT_WARMUP_MS
}

/// Whether `id` is safe as a file name: ASCII letters, digits, `-` and `_`.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// `id` if it is a safe file name.
///
/// # Errors
///
/// An [`ErrorClass::Environment`] error naming the bad id; plans are checked with this
/// before anything starts.
pub fn checked_id(id: &str) -> Result<&str, CaptureError> {
    if valid_id(id) {
        Ok(id)
    } else {
        Err(CaptureError::environment(format!(
            "`{id}` is not a valid id: use letters, digits, - and _"
        )))
    }
}

/// What is captured. A backend refuses a kind of target it cannot open.
///
/// As JSON: `{"url": "https://example.com"}`, `{"program": {"command": "./app", "args": []}}`,
/// `{"app": "org.example.app"}` or `"screen"`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    /// A page for a web backend.
    Url(String),
    /// An executable for a desktop backend.
    Program {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// An application installed on a device: on Android a package (`org.example.app`) or a
    /// `package/activity`.
    App(String),
    /// Whatever a device already shows.
    Screen,
}

impl Target {
    #[must_use]
    pub fn url(url: impl Into<String>) -> Self {
        Self::Url(url.into())
    }

    #[must_use]
    pub fn program(command: impl Into<String>, args: &[&str]) -> Self {
        Self::Program {
            command: command.into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    /// The URL to open, for the backends that open one.
    pub(crate) fn as_url(&self) -> Result<&str, CaptureError> {
        match self {
            Self::Url(url) => Ok(url),
            other => Err(other.refused("a URL")),
        }
    }

    /// The program to run and its arguments, for the backends that run one.
    #[cfg(all(unix, feature = "ffmpeg"))]
    pub(crate) fn as_program(&self) -> Result<(&str, &[String]), CaptureError> {
        match self {
            Self::Program { command, args } => Ok((command, args)),
            other => Err(other.refused("a program")),
        }
    }

    /// The error of a backend that captures `wanted` instead.
    pub(crate) fn refused(&self, wanted: &str) -> CaptureError {
        let kind = match self {
            Self::Url(_) => "a URL",
            Self::Program { .. } => "a program",
            Self::App(_) => "an app of a device",
            Self::Screen => "the screen of a device",
        };
        CaptureError::environment(format!(
            "this backend captures {wanted}, and the target is {kind}"
        ))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ColorScheme {
    Light,
    Dark,
}

/// Whether a checkpoint keeps the UI tree of what it shows.
///
/// A tree lists the text on screen, which can be personal, so it is off unless a plan asks.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UiTreeMode {
    /// No tree, and a backend does not collect one.
    #[default]
    Off,
    /// The layout: kinds, bounds and states, with no titles, labels or values.
    Structure,
    /// Interactive widgets only: prunes empty containers and non-interactive noise.
    Interactive,
    /// The whole tree, with its text.
    Full,
}

impl UiTreeMode {
    /// What a checkpoint keeps of `snapshot` under this mode.
    #[must_use]
    pub fn apply(self, snapshot: Option<UiSnapshot>) -> Option<UiSnapshot> {
        match self {
            Self::Off => None,
            Self::Structure => snapshot.map(|tree| tree.without_text()),
            Self::Interactive => snapshot.map(|tree| tree.prune_non_interactive()),
            Self::Full => snapshot,
        }
    }
}

/// How the target is shown.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Environment {
    pub viewport: [u32; 2],
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub color_scheme: Option<ColorScheme>,
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default = "default_warmup_ms")]
    pub warmup_ms: u64,
    /// Locale of the target, such as `en-US`; backends that have none ignore it.
    #[serde(default)]
    pub locale: Option<String>,
    /// Extra milliseconds a web target gets after each action, on top of waiting for its
    /// scrolling and next paint to settle; none when unset.
    #[serde(default)]
    pub settle_ms: Option<u64>,
    /// Longest the target gets for one step, in milliseconds; the backend's own limit when
    /// unset. The CDP backend also gives each command to the browser this long to reply
    /// (more for a command that awaits a page script, and 60 s while it opens the first page
    /// if this is unset), so a browser that stops answering fails the capture with a target
    /// error instead of hanging it.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// Milliseconds between the frames of a recording; the backend's own rate when unset.
    #[serde(default)]
    pub frame_interval_ms: Option<u64>,
    /// Whether checkpoints keep the UI tree, and how much of it.
    #[serde(default)]
    pub ui_tree: UiTreeMode,
    /// Whether checkpoints also emit a Set-of-Mark (`SoM`) overlay PNG and `mark_id -> node_id` index.
    #[serde(default)]
    pub som: bool,
    /// Network access policy enforced on web capture targets and subresources.
    #[serde(default)]
    pub network_policy: NetworkPolicy,
    /// Page zoom factor (e.g., `1.0` = 100%, `1.25` = 125%); `None` defaults to 100%.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f64>,
    /// IANA timezone override (e.g., `"UTC"`, `"America/Sao_Paulo"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

impl Environment {
    /// A default environment with the given viewport.
    #[must_use]
    pub const fn new(viewport: [u32; 2]) -> Self {
        Self {
            viewport,
            scale: DEFAULT_SCALE,
            color_scheme: None,
            reduced_motion: false,
            warmup_ms: DEFAULT_WARMUP_MS,
            settle_ms: None,
            locale: None,
            timeout_ms: None,
            frame_interval_ms: None,
            ui_tree: UiTreeMode::Off,
            som: false,
            network_policy: NetworkPolicy::Unrestricted,
            zoom: None,
            timezone: None,
        }
    }
}

/// Actual runtime environment observed by a backend during a capture session.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct EffectiveEnvironment {
    /// Backend identifier that ran the plan (for example `"cdp"`, `"web"`, `"linux-wayland"`).
    pub backend: String,
    /// Actual renderer, browser, or compositor name when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    /// Version string reported by the renderer or platform tool when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer_version: Option<String>,
    /// Platform family (`"linux"`, `"windows"`, `"macos"`, `"android"`, etc.).
    pub platform: String,
    /// Effective viewport dimensions in logical units.
    pub viewport: [u32; 2],
    /// Effective device pixel ratio / scale factor applied during capture.
    pub scale: f64,
}

/// A condition a step waits for.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "wait", rename_all = "kebab-case")]
pub enum WaitCondition {
    /// A fixed pause.
    Delay { ms: u64 },
    /// An element is on screen.
    Visible { target_id: String },
    /// Some text is on screen.
    Text { text: String },
}

impl std::fmt::Display for WaitCondition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Delay { ms } => write!(f, "{ms} ms"),
            Self::Visible { target_id } => write!(f, "'{target_id}' to show"),
            Self::Text { text } => write!(f, "the text '{text}'"),
        }
    }
}

/// Maximum acceptable skew in milliseconds between screenshot capture and UI tree
/// extraction before emitting a temporal-drift warning.
const HIGH_TREE_SKEW_WARNING_MS: u64 = 500;

/// Measured timing between screenshot pixel capture and UI tree extraction.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CaptureTiming {
    /// Milliseconds spent capturing the screenshot PNG.
    pub screenshot_ms: u64,
    /// Milliseconds spent extracting the UI tree, when a tree was collected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_ms: Option<u64>,
    /// Elapsed milliseconds from the end of screenshot capture to the end of tree extraction.
    /// High values indicate possible frame-vs-tree drift during animations or transitions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_skew_ms: Option<u64>,
}

impl CaptureTiming {
    /// Returns a warning if `tree_skew_ms` is so high that the tree may not match the
    /// screenshot.
    #[must_use]
    pub fn high_skew_warning(&self, checkpoint_id: &str) -> Option<String> {
        let skew = self.tree_skew_ms?;
        if skew > HIGH_TREE_SKEW_WARNING_MS {
            return Some(format!(
                "checkpoint '{checkpoint_id}' UI tree skew was {skew} ms (above {HIGH_TREE_SKEW_WARNING_MS} ms threshold; screenshot took {} ms)",
                self.screenshot_ms
            ));
        }
        None
    }
}

/// One screenshot, with the UI tree when the backend has one.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Checkpoint {
    pub id: String,
    pub png: PathBuf,
    pub snapshot: Option<UiSnapshot>,
    /// Path to the Set-of-Mark annotated overlay PNG when `environment.som` is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub som_png: Option<PathBuf>,
    /// Deterministic `mark_id -> WidgetNode.id` index when `environment.som` is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub som_marks: Option<SomIndex>,
    /// Measured screenshot and UI tree extraction timing for temporal-drift checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<CaptureTiming>,
}

/// Minimum ratio of effective FPS to requested FPS before emitting a low-FPS warning.
const LOW_FPS_WARNING_RATIO: f64 = 0.75;

/// Measured frame cadence and rate telemetry for a recorded [`Clip`].
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ClipTelemetry {
    /// Total raw compositor or screencast frame events received from the backend.
    pub raw_frames: usize,
    /// Raw frame events dropped by capture-side rate throttling.
    pub dropped_frames: usize,
    /// Frames written and encoded into the clip.
    pub encoded_frames: usize,
    /// Total recording duration in milliseconds.
    pub duration_ms: f64,
    /// Effective encoded frame rate (`encoded_frames / (duration_ms / 1000.0)`).
    pub effective_fps: f64,
    /// Requested target frame rate (`1000.0 / frame_interval_ms`), when configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_fps: Option<f64>,
    /// Maximum gap between consecutive raw frame timestamps in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_raw_gap_ms: Option<f64>,
}

/// One recorded walkthrough.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Clip {
    pub id: String,
    pub mp4: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<ClipTelemetry>,
}

impl Clip {
    /// Returns a warning if measured [`ClipTelemetry`] fell significantly below the requested FPS.
    #[must_use]
    pub fn low_fps_warning(&self) -> Option<String> {
        let telemetry = self.telemetry.as_ref()?;
        let requested = telemetry.requested_fps?;
        if requested <= 0.0 || telemetry.duration_ms <= 0.0 {
            return None;
        }
        if telemetry.effective_fps < requested * LOW_FPS_WARNING_RATIO {
            let gap_note = telemetry
                .max_raw_gap_ms
                .map_or_else(String::new, |gap| format!(", max raw gap {gap:.0} ms"));
            let static_note = if telemetry.dropped_frames == 0 {
                " (damage-driven screencast; static periods emit no new frames)"
            } else {
                ""
            };
            return Some(format!(
                "clip '{}' averaged {:.1} fps ({} encoded, {} raw, {} dropped over {:.0} ms{gap_note}), below requested {:.1} fps{static_note}",
                self.id,
                telemetry.effective_fps,
                telemetry.encoded_frames,
                telemetry.raw_frames,
                telemetry.dropped_frames,
                telemetry.duration_ms,
                requested,
            ));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_fps_warning_triggers_only_below_threshold() {
        let low = Clip {
            id: "slow".to_owned(),
            mp4: PathBuf::from("slow.mp4"),
            telemetry: Some(ClipTelemetry {
                raw_frames: 17,
                dropped_frames: 0,
                encoded_frames: 17,
                duration_ms: 1284.0,
                effective_fps: 13.24,
                requested_fps: Some(62.5),
                max_raw_gap_ms: Some(650.0),
            }),
        };
        let warning = low.low_fps_warning().expect("expected low-fps warning");
        assert!(warning.contains("13.2 fps"));
        assert!(warning.contains("62.5 fps"));
        assert!(warning.contains("max raw gap 650 ms"));
        assert!(warning.contains("static periods emit no new frames"));

        let dropped = Clip {
            id: "dropped".to_owned(),
            mp4: PathBuf::from("dropped.mp4"),
            telemetry: Some(ClipTelemetry {
                raw_frames: 40,
                dropped_frames: 20,
                encoded_frames: 20,
                duration_ms: 1000.0,
                effective_fps: 20.0,
                requested_fps: Some(62.5),
                max_raw_gap_ms: Some(45.0),
            }),
        };
        let dropped_warning = dropped.low_fps_warning().expect("expected dropped warning");
        assert!(!dropped_warning.contains("static periods"));

        let ok = Clip {
            id: "fast".to_owned(),
            mp4: PathBuf::from("fast.mp4"),
            telemetry: Some(ClipTelemetry {
                raw_frames: 50,
                dropped_frames: 0,
                encoded_frames: 50,
                duration_ms: 1000.0,
                effective_fps: 50.0,
                requested_fps: Some(62.5),
                max_raw_gap_ms: Some(17.0),
            }),
        };
        assert_eq!(ok.low_fps_warning(), None);
    }

    #[test]
    fn high_skew_warning_triggers_only_above_threshold() {
        let fast = CaptureTiming {
            screenshot_ms: 42,
            tree_ms: Some(180),
            tree_skew_ms: Some(180),
        };
        assert_eq!(fast.high_skew_warning("shot"), None);

        let slow = CaptureTiming {
            screenshot_ms: 55,
            tree_ms: Some(740),
            tree_skew_ms: Some(740),
        };
        let warning = slow
            .high_skew_warning("shot")
            .expect("expected high-skew warning");
        assert!(warning.contains("740 ms"));
        assert!(warning.contains("55 ms"));
    }
}

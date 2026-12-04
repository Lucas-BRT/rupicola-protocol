//! Subprocess adapter for external vision/OCR UI detectors (`OmniParser`, `UGround`, OCR).

use rupicola_protocol::{
    CoordinateSpace, PROTOCOL_VERSION, Rect, SnapshotSource, ToolkitKind, UiSnapshot, WidgetKind,
    WidgetNode, WidgetState,
};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const VISION_APP_ID: &str = "vision-detector";
const VISION_ROOT_ID: &str = "vision-root";
const VISION_ROOT_ROLE: &str = "window";

/// External command-based [`crate::sync::VisionDetector`] /
/// [`crate::asynchronous::VisionDetector`].
///
/// Invokes `program` with `args` followed by `<png_path> <viewport_w> <viewport_h> <scale>`.
/// Stdout may be either a full [`UiSnapshot`] JSON object or a JSON array of
/// [`VisionDetection`] records (`OmniParser`-style).
#[derive(Clone, Debug)]
pub struct CommandVisionDetector {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Compact `OmniParser`-style detection record accepted on [`CommandVisionDetector`] stdout.
#[derive(Clone, Debug, Deserialize)]
pub struct VisionDetection {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default = "default_role")]
    pub role: String,
    #[serde(default)]
    pub kind: Option<WidgetKind>,
    #[serde(default)]
    pub label: Option<String>,
    pub bounds: Rect,
    #[serde(default)]
    pub confidence: Option<f32>,
    #[serde(default = "default_interactable")]
    pub interactable: bool,
}

fn default_role() -> String {
    "icon".to_owned()
}

const fn default_interactable() -> bool {
    true
}

impl CommandVisionDetector {
    /// Creates a detector that runs `program` with no fixed leading arguments.
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    /// Appends fixed leading arguments passed before `<png_path> <w> <h> <scale>`.
    #[must_use]
    pub fn with_args(mut self, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub(crate) fn command(&self, png: &Path, viewport: [u32; 2], scale: f64) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .arg(png)
            .arg(viewport[0].to_string())
            .arg(viewport[1].to_string())
            .arg(scale.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Parses either a full [`UiSnapshot`] or a JSON array of [`VisionDetection`] records
    /// from detector stdout.
    ///
    /// # Errors
    ///
    /// Returns an error message when stdout is neither valid JSON format.
    pub(crate) fn parse_stdout(
        stdout: &[u8],
        viewport: [u32; 2],
        scale: f64,
    ) -> Result<UiSnapshot, String> {
        if let Ok(mut snapshot) = serde_json::from_slice::<UiSnapshot>(stdout) {
            snapshot.source = SnapshotSource::Vision;
            snapshot.effective_scale_factor = Some(snapshot.effective_scale());
            return Ok(snapshot);
        }
        let detections: Vec<VisionDetection> = serde_json::from_slice(stdout).map_err(|e| {
            format!("detector stdout is neither UiSnapshot nor detection array: {e}")
        })?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0));
        let visible = WidgetState {
            visible: true,
            enabled: true,
            ..WidgetState::default()
        };
        let children = detections
            .into_iter()
            .enumerate()
            .filter(|(_, det)| det.bounds.is_valid())
            .map(|(idx, det)| {
                let kind = det.kind.unwrap_or_else(|| WidgetKind::from_dom(&det.role));
                WidgetNode {
                    id: det.id.unwrap_or_else(|| format!("vision-{idx}")),
                    role: det.role,
                    kind,
                    label: det.label,
                    value: None,
                    bounds: det.bounds,
                    state: visible,
                    style_hint: None,
                    style: None,
                    confidence: det.confidence,
                    interactable: Some(det.interactable),
                    children: Vec::new(),
                }
            })
            .collect();
        Ok(UiSnapshot {
            protocol_version: PROTOCOL_VERSION,
            app_id: VISION_APP_ID.to_owned(),
            toolkit: ToolkitKind::Other("vision".to_owned()),
            title: None,
            viewport,
            scale_factor: scale,
            effective_scale_factor: Some(scale),
            coordinate_space: CoordinateSpace::Viewport,
            timestamp_ms: now_ms,
            source: SnapshotSource::Vision,
            root: WidgetNode {
                id: VISION_ROOT_ID.to_owned(),
                role: VISION_ROOT_ROLE.to_owned(),
                kind: WidgetKind::Window,
                label: None,
                value: None,
                bounds: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: f64::from(viewport[0]),
                    height: f64::from(viewport[1]),
                },
                state: visible,
                style_hint: None,
                style: None,
                confidence: None,
                interactable: None,
                children,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compact_omniparser_style_detection_array() {
        let payload = br#"[
            {
                "id": "icon-settings",
                "role": "icon",
                "label": "Settings",
                "bounds": { "x": 12.0, "y": 24.0, "width": 32.0, "height": 32.0 },
                "confidence": 0.93,
                "interactable": true
            }
        ]"#;
        let snap = CommandVisionDetector::parse_stdout(payload, [640, 480], 2.0).unwrap();
        assert_eq!(snap.source, SnapshotSource::Vision);
        assert_eq!(snap.effective_scale_factor, Some(2.0));
        let node = snap.find_by_id("icon-settings").unwrap();
        assert_eq!(node.confidence, Some(0.93));
        assert!(node.is_interactive());
    }
}

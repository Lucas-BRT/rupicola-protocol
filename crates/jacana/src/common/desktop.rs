//! A session on a desktop application, whichever system shows it.

use crate::backend::artifacts::Artifacts;
use crate::backend::desktop::{Button, Input, Point, RECORDING_FILE, Source};
use crate::backend::messages::{NO_RECORDING, RECORDING_RUNNING};
use crate::backend::tree_query;
use crate::common::runtime::{Child, Runtime, WORK_LIMIT};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::session::{
    Capabilities, Capability, CaptureError, CaptureTiming, Checkpoint, Clip, EffectiveEnvironment,
    Environment, ErrorClass, UiTreeMode, WaitCondition,
};
use jacana_protocol::{UiAction, UiSnapshot};
use std::time::{Duration, Instant};

/// Presses closer together than this are one double or triple click to a toolkit (400 ms in GTK
/// and Qt, 500 ms in Windows), so the clicks of two actions are kept further apart.
const MULTI_CLICK: Duration = Duration::from_millis(550);
/// Longest a wait condition may take when the environment sets no limit, in milliseconds.
const WAIT_TIMEOUT_MS: u64 = 10_000;
/// Milliseconds between two looks at the tree while waiting.
const WAIT_POLL_MS: u64 = 100;
/// Milliseconds between looks at a recording that has yet to write, and how many looks it gets.
const RECORDING_POLL_MS: u64 = 20;
const RECORDING_POLLS: u32 = 500;

/// What a session can do when it does not know where on screen the target's window is: the tree
/// is relative to the window.
pub(crate) const PLACED_BY_OTHERS: Capabilities = Capabilities::of(&[
    Capability::Pointer,
    Capability::Keyboard,
    Capability::Waits,
    Capability::UiTree,
    Capability::Video,
]);
/// What a session can do when the target's window is at the origin.
pub(crate) const AT_THE_ORIGIN: Capabilities = PLACED_BY_OTHERS
    .with(Capability::Widgets)
    .with(Capability::Hover)
    .with(Capability::Marks);

/// The screen a target runs on, with its mouse and its keyboard. Dropping one stops the target
/// and everything started for it.
pub(crate) trait Desktop: Send {
    /// Moves the pointer to `at`, then presses `button` `repeats` times (0 = only move).
    fn click(&mut self, at: Point, button: Button, repeats: u32) -> Result<(), CaptureError>;

    /// Holds the left button while the pointer goes through `path`.
    fn drag(&mut self, path: &[Point]) -> Result<(), CaptureError>;

    /// Types into whatever has the focus.
    fn write(&mut self, text: &str) -> Result<(), CaptureError>;

    /// Presses `key`, a name or a character, while the modifier keys in `held` are down.
    fn press(&mut self, key: &str, held: &[&str]) -> Result<(), CaptureError>;

    /// The tree of what the target shows now.
    fn tree(&mut self) -> Result<UiSnapshot, CaptureError>;

    /// What `ffmpeg` captures.
    fn source(&self) -> Source;
}

/// A running desktop application.
pub(crate) struct DesktopSession<D> {
    /// Before `desktop`, so that it stops first when dropped.
    recording: Option<Child>,
    desktop: D,
    artifacts: Artifacts,
    pointer: Point,
    /// When a button was last pressed.
    last_press: Option<Instant>,
    /// Whether the plan wants the tree with each screenshot.
    tree: bool,
    timeout_ms: u64,
    capabilities: Capabilities,
    effective_environment: EffectiveEnvironment,
}

/// Whether a plan with this `environment` wants the tree with each screenshot.
pub(crate) fn wants_tree(environment: &Environment) -> bool {
    environment.ui_tree != UiTreeMode::Off || environment.som
}

fn elapsed_ms(from: Instant, to: Instant) -> u64 {
    u64::try_from(to.duration_since(from).as_millis()).unwrap_or(u64::MAX)
}

impl<D: Desktop> DesktopSession<D> {
    /// The session of a target that runs on `desktop`. `renderer` is what the session reports to
    /// run on, and `scale` how many pixels a logical unit has there.
    pub(crate) fn new(
        backend: &dyn CaptureBackend,
        renderer: &str,
        scale: f64,
        desktop: D,
        environment: &Environment,
        artifacts: Artifacts,
    ) -> Self {
        Self {
            recording: None,
            desktop,
            artifacts,
            pointer: environment.viewport.map(|side| f64::from(side / 2)),
            last_press: None,
            tree: wants_tree(environment),
            timeout_ms: environment.timeout_ms.unwrap_or(WAIT_TIMEOUT_MS),
            capabilities: backend.capabilities(),
            effective_environment: EffectiveEnvironment {
                backend: backend.id().to_owned(),
                renderer: Some(renderer.to_owned()),
                renderer_version: None,
                platform: std::env::consts::OS.to_owned(),
                viewport: environment.viewport,
                scale,
            },
        }
    }

    /// Presses `button` `repeats` times in the middle of the widget `target_id` names.
    fn click_on(
        &mut self,
        target_id: &str,
        button: Button,
        repeats: u32,
    ) -> Result<(), CaptureError> {
        if !self.capabilities.contains(Capability::Widgets) {
            return Err(CaptureError::environment(
                "this backend does not know where on screen a widget is: use click-at",
            ));
        }
        let pixel = tree_query::center(&self.desktop.tree()?, target_id)?;
        let at = pixel.map(|side| f64::from(side) / self.effective_environment.scale);
        self.click(at, button, repeats)
    }

    fn click(&mut self, at: Point, button: Button, repeats: u32) -> Result<(), CaptureError> {
        if repeats > 0
            && let Some(last) = self.last_press
        {
            std::thread::sleep(MULTI_CLICK.saturating_sub(last.elapsed()));
        }
        self.desktop.click(at, button, repeats)?;
        if repeats > 0 {
            self.last_press = Some(Instant::now());
        }
        self.pointer = at;
        Ok(())
    }

    /// Waits until ffmpeg has written the start of the recording, or has ended.
    ///
    /// It holds the first frames back for about a second while it starts, and writes no clip
    /// at all when told to stop before that.
    fn wait_until_recording(&self, ffmpeg: &mut Child) {
        let file = self.artifacts.file(RECORDING_FILE);
        for _ in 0..RECORDING_POLLS {
            if Runtime::has_content(&file) || ffmpeg.has_exited() {
                return;
            }
            Runtime::sleep(RECORDING_POLL_MS);
        }
    }
}

impl<D: Desktop> CaptureSession for DesktopSession<D> {
    fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
        match action {
            UiAction::Click { target_id } => return self.click_on(target_id, Button::Left, 1),
            UiAction::DoubleClick { target_id } => {
                return self.click_on(target_id, Button::Left, 2);
            }
            UiAction::RightClick { target_id } => {
                return self.click_on(target_id, Button::Right, 1);
            }
            UiAction::Hover { target_id } => return self.click_on(target_id, Button::Left, 0),
            _ => {}
        }
        for step in Input::of(action, self.pointer)? {
            match step {
                Input::Click {
                    at,
                    button,
                    repeats,
                } => self.click(at, button, repeats)?,
                Input::Drag { path } => {
                    self.desktop.drag(&path)?;
                    self.pointer = path.last().copied().unwrap_or(self.pointer);
                }
                Input::Write { text } => self.desktop.write(&text)?,
                Input::Press { key, held } => self.desktop.press(&key, &held)?,
                Input::Pause { ms } => Runtime::sleep(ms),
            }
        }
        Ok(())
    }

    fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
        if let WaitCondition::Delay { ms } = condition {
            Runtime::sleep(*ms);
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_millis(self.timeout_ms);
        loop {
            // The target may have no window yet, so a tree that cannot be read is not the end.
            let failure = match self.desktop.tree() {
                Ok(tree) if tree_query::meets(&tree, condition)? => return Ok(()),
                Ok(_) => String::new(),
                Err(error) if error.class == ErrorClass::Environment => return Err(error),
                Err(error) => format!(" ({})", error.message),
            };
            if Instant::now() >= deadline {
                return Err(CaptureError::target(format!(
                    "timed out after {} ms waiting for {condition}{failure}",
                    self.timeout_ms
                )));
            }
            Runtime::sleep(WAIT_POLL_MS);
        }
    }

    fn observe(&mut self) -> Result<UiSnapshot, CaptureError> {
        self.desktop.tree()
    }

    fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        let shot_start = Instant::now();
        let png = self.artifacts.png(id)?;
        let output = Runtime::output(self.desktop.source().screenshot(&png))
            .map_err(|e| CaptureError::environment(format!("run ffmpeg: {e}")))?;
        if !output.status.success() {
            return Err(CaptureError::environment(format!(
                "ffmpeg screenshot exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let shot_done = Instant::now();
        let snapshot = if self.tree {
            Some(self.desktop.tree()?)
        } else {
            None
        };
        let tree_ms = self.tree.then(|| elapsed_ms(shot_done, Instant::now()));
        Ok(Checkpoint {
            id: id.to_owned(),
            png,
            snapshot,
            som_png: None,
            som_marks: None,
            timing: Some(CaptureTiming {
                screenshot_ms: elapsed_ms(shot_start, shot_done),
                tree_ms,
                // The tree is read right after the screenshot.
                tree_skew_ms: tree_ms,
            }),
        })
    }

    fn start_recording(&mut self) -> Result<(), CaptureError> {
        if self.recording.is_some() {
            return Err(CaptureError::environment(RECORDING_RUNNING));
        }
        let file = self.artifacts.file(RECORDING_FILE);
        // What an earlier recording left would pass for this one having started.
        let _ = Runtime::remove_file(&file);
        let ffmpeg = Runtime::spawn(self.desktop.source().record(&file))
            .map_err(|e| CaptureError::environment(format!("run ffmpeg: {e}")))?;
        self.recording = Some(ffmpeg);
        Ok(())
    }

    fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
        let mp4 = self.artifacts.mp4(id)?;
        let mut ffmpeg = self
            .recording
            .take()
            .ok_or_else(|| CaptureError::environment(NO_RECORDING))?;
        self.wait_until_recording(&mut ffmpeg);
        // `q` on stdin makes ffmpeg finish the file properly.
        let _ = ffmpeg.write(b"q");
        ffmpeg.close_stdin();
        let status = ffmpeg
            .wait_within(WORK_LIMIT)
            .map_err(|e| CaptureError::environment(format!("wait for ffmpeg: {e}")))?;
        if !status.success() {
            return Err(CaptureError::environment(format!(
                "ffmpeg recording exited with {status}"
            )));
        }
        Runtime::rename(&self.artifacts.file(RECORDING_FILE), &mp4)
            .map_err(|e| CaptureError::environment(format!("save the clip: {e}")))?;
        Ok(Clip {
            id: id.to_owned(),
            mp4,
            telemetry: None,
        })
    }

    fn effective_environment(&self) -> Option<EffectiveEnvironment> {
        Some(self.effective_environment.clone())
    }

    fn finish(self: Box<Self>) -> Result<(), CaptureError> {
        // Dropping the parts stops everything, the recording first.
        Ok(())
    }
}

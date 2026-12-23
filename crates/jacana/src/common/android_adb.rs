//! The Android ADB backend as a session.

use crate::backend::AndroidAdbBackend;
use crate::backend::android_adb::{ADB, App, DUMP_ATTEMPTS, DUMP_RETRY_MS, RECORDING_FLUSH_MS};
use crate::backend::android_ui::{AndroidDump, density_dpi, png_size, scale};
use crate::backend::artifacts::Artifacts;
use crate::backend::messages::{NO_RECORDING, RECORDING_RUNNING};
use crate::backend::tree_query;
use crate::common::keys;
use crate::common::runtime::{Child, Runtime, TOOL_LIMIT, WORK_LIMIT};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::session::{
    Capabilities, Capability, CaptureError, CaptureTiming, Checkpoint, Clip, EffectiveEnvironment,
    Environment, ErrorClass, Target, UiTreeMode, WaitCondition,
};
use jacana_protocol::{UiAction, UiSnapshot};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Longest a wait condition may take when the environment sets no limit, in milliseconds.
const WAIT_TIMEOUT_MS: u64 = 10_000;
/// Milliseconds between two looks at the tree while waiting.
const WAIT_POLL_MS: u64 = 250;
const SWIPE_MS: u64 = 250;
const DOUBLE_TAP_GAP_MS: u64 = 80;
/// Longer than Android's own long-press limit, 500 ms by default.
const LONG_PRESS_MS: u64 = 800;
/// Milliseconds one scrolling swipe takes: slow, so the list does not fly on afterwards.
const SCROLL_SWIPE_MS: u64 = 600;
/// Largest part of the screen one scrolling swipe crosses, away from the edges' own gestures.
const SCROLL_REACH: f64 = 0.5;
/// Most swipes one scroll takes.
const SCROLL_SWIPES: u32 = 50;

impl AndroidAdbBackend {
    /// What a session on a device can do.
    pub(crate) const CAPABILITIES: Capabilities = Capabilities::of(&[
        Capability::Pointer,
        Capability::Keyboard,
        Capability::Widgets,
        Capability::Waits,
        Capability::UiTree,
        Capability::Marks,
        Capability::Video,
    ]);
}

impl CaptureBackend for AndroidAdbBackend {
    fn id(&self) -> &'static str {
        "mobile-android-adb"
    }

    fn capabilities(&self) -> Capabilities {
        Self::CAPABILITIES
    }

    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let app = App::of(target)?;
        if Runtime::find_program(&self.adb).is_none() {
            return Err(CaptureError::environment(format!(
                "{} not found in PATH",
                self.adb.display()
            )));
        }
        let state = Runtime::output(self.get_state())
            .map_err(|e| CaptureError::environment(format!("run {ADB}: {e}")))?;
        if !state.status.success() {
            return Err(CaptureError::environment(format!(
                "no Android device: {}",
                String::from_utf8_lossy(&state.stderr).trim()
            )));
        }
        let artifacts = Artifacts::create(out)?;
        let mut session = AndroidSession {
            backend: self.clone(),
            artifacts,
            recording: None,
            app: None,
            tree: environment.ui_tree != UiTreeMode::Off || environment.som,
            density: 0,
            timeout_ms: environment.timeout_ms.unwrap_or(WAIT_TIMEOUT_MS),
            effective_environment: EffectiveEnvironment {
                backend: self.id().to_owned(),
                renderer: Some("uiautomator".to_owned()),
                renderer_version: None,
                platform: "android".to_owned(),
                viewport: environment.viewport,
                scale: environment.scale,
            },
        };
        if let Some(app) = app {
            session.launch(app)?;
            Runtime::sleep(environment.warmup_ms);
        }
        session.measure()?;
        Ok(Box::new(session))
    }
}

struct AndroidSession {
    backend: AndroidAdbBackend,
    artifacts: Artifacts,
    recording: Option<Child>,
    /// The app this session launched, to be stopped with it.
    app: Option<App>,
    /// Whether the plan wants the view hierarchy with each screenshot.
    tree: bool,
    /// The screen's density in dots per inch.
    density: u32,
    timeout_ms: u64,
    effective_environment: EffectiveEnvironment,
}

impl AndroidSession {
    fn unsupported() -> CaptureError {
        CaptureError::environment(
            "the Android backend only does click, double-click, right-click (a long press), \
             click-at, drag, swipe, scroll without a target, press-key, type-text without a target \
             and wait-ms",
        )
    }

    /// Starts `app`. The session stops it from here on, even when it did not start well.
    fn launch(&mut self, app: App) -> Result<(), CaptureError> {
        let output = Runtime::output(self.backend.launch(&app))
            .map_err(|e| CaptureError::environment(format!("run {ADB}: {e}")))?;
        self.app = Some(app);
        // `am start` exits with success after an error on older devices, and says so in text.
        let said = [output.stdout, output.stderr].map(|text| {
            String::from_utf8_lossy(&text)
                .lines()
                .map(str::trim)
                .find(|line| line.starts_with("Error") || line.contains("No activities found"))
                .map(str::to_owned)
        });
        match said.into_iter().flatten().next() {
            Some(why) => Err(CaptureError::target(format!("launch the app: {why}"))),
            None if output.status.success() => Ok(()),
            None => Err(CaptureError::target(format!(
                "launch the app: {ADB} exited with {}",
                output.status
            ))),
        }
    }

    /// Asks the device for its density and size, which every coordinate depends on.
    fn measure(&mut self) -> Result<(), CaptureError> {
        let output = Runtime::output(self.backend.density())
            .map_err(|e| CaptureError::environment(format!("run {ADB}: {e}")))?;
        self.density = density_dpi(&String::from_utf8_lossy(&output.stdout))
            .ok_or_else(|| CaptureError::target("the device did not state its density"))?;
        let png = self.screencap()?;
        self.set_screen(Self::size_of(&png)?);
        Ok(())
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a screen's size in logical units is positive and below its size in pixels"
    )]
    fn set_screen(&mut self, pixels: [u32; 2]) {
        let scale = scale(self.density);
        self.effective_environment.scale = scale;
        self.effective_environment.viewport =
            pixels.map(|length| (f64::from(length) / scale).round() as u32);
    }

    fn screencap(&self) -> Result<Vec<u8>, CaptureError> {
        let output = Runtime::output(self.backend.screencap())
            .map_err(|e| CaptureError::environment(format!("run {ADB} screencap: {e}")))?;
        if !output.status.success() || output.stdout.is_empty() {
            return Err(CaptureError::target(format!(
                "adb screencap failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    }

    fn size_of(png: &[u8]) -> Result<[u32; 2], CaptureError> {
        png_size(png).ok_or_else(|| CaptureError::target("the screenshot is not a PNG"))
    }

    fn input(command: Command) -> Result<(), CaptureError> {
        let status = Runtime::status(command)
            .map_err(|e| CaptureError::environment(format!("run {ADB} input: {e}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(CaptureError::target(format!(
                "adb input exited with {status}"
            )))
        }
    }

    fn press_key(&self, key: &str, modifiers: &[String]) -> Result<(), CaptureError> {
        let mut codes = keys::modifiers(modifiers)?
            .into_iter()
            .map(keys::android_code)
            .collect::<Result<Vec<_>, _>>()?;
        codes.push(keys::android_code(key)?);
        Self::input(self.backend.press(&codes))
    }

    /// Types `text` into what has the focus. Android only takes printable ASCII this way.
    fn type_text(&self, text: &str) -> Result<(), CaptureError> {
        if let Some(other) = text.chars().find(|c| !matches!(c, ' '..='~' | '\n' | '\t')) {
            return Err(CaptureError::target(format!(
                "Android's input tool cannot type {other:?}"
            )));
        }
        for part in text.split_inclusive(['\n', '\t']) {
            let line = part.trim_end_matches(['\n', '\t']);
            // A typed `%s` would come out as a space, so its two characters go apart.
            for piece in line.split_inclusive('%').filter(|piece| !piece.is_empty()) {
                Self::input(self.backend.text(piece))?;
            }
            match part.chars().last() {
                Some('\n') => self.press_key("Enter", &[])?,
                Some('\t') => self.press_key("Tab", &[])?,
                _ => {}
            }
        }
        Ok(())
    }

    fn tap_px(&self, x: i32, y: i32) -> Result<(), CaptureError> {
        Self::input(self.backend.tap(x, y))
    }

    fn swipe_logical(
        &self,
        from: [f64; 2],
        to: [f64; 2],
        duration_ms: u64,
    ) -> Result<(), CaptureError> {
        self.swipe_px(
            from.map(|length| self.to_device_px(length)),
            to.map(|length| self.to_device_px(length)),
            duration_ms,
        )
    }

    fn swipe_px(&self, from: [i32; 2], to: [i32; 2], duration_ms: u64) -> Result<(), CaptureError> {
        let cmd = self.backend.swipe(from, to, duration_ms);
        let status = Runtime::status(cmd)
            .map_err(|e| CaptureError::environment(format!("run {ADB} input swipe: {e}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(CaptureError::target(format!(
                "adb input swipe exited with {status}"
            )))
        }
    }

    /// Holds a finger on physical pixel `at` long enough for a long press.
    fn long_press(&self, at: [i32; 2]) -> Result<(), CaptureError> {
        self.swipe_px(at, at, LONG_PRESS_MS)
    }

    /// Scrolls by `dx` and `dy` logical units, swiping the other way as a finger would.
    fn scroll(&self, dx: f64, dy: f64) -> Result<(), CaptureError> {
        let [width, height] = self.effective_environment.viewport.map(f64::from);
        let center = [width / 2.0, height / 2.0];
        let reach = [width * SCROLL_REACH, height * SCROLL_REACH];
        let mut left = [dx, dy];
        for _ in 0..SCROLL_SWIPES {
            let step = [0, 1].map(|axis: usize| left[axis].clamp(-reach[axis], reach[axis]));
            if step
                .iter()
                .all(|length| self.to_device_px(length.abs()) == 0)
            {
                break;
            }
            self.swipe_logical(
                [center[0] + step[0] / 2.0, center[1] + step[1] / 2.0],
                [center[0] - step[0] / 2.0, center[1] - step[1] / 2.0],
                SCROLL_SWIPE_MS,
            )?;
            left = [left[0] - step[0], left[1] - step[1]];
        }
        Ok(())
    }

    fn resolve_target_center(&mut self, target_id: &str) -> Result<[i32; 2], CaptureError> {
        tree_query::center(&self.current_tree()?, target_id)
    }

    /// The view hierarchy of what the screen shows now.
    fn current_tree(&mut self) -> Result<UiSnapshot, CaptureError> {
        let screen = Self::size_of(&self.screencap()?)?;
        self.view_tree(screen)
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped finite screen pixel coordinates"
    )]
    fn to_device_px(&self, logical: f64) -> i32 {
        let scale = self.effective_environment.scale;
        (logical * scale).round().clamp(0.0, f64::from(i32::MAX)) as i32
    }

    /// The view hierarchy of what the screen shows, for a screenshot of `screen` pixels.
    fn view_tree(&mut self, screen: [u32; 2]) -> Result<UiSnapshot, CaptureError> {
        let mut failure = String::new();
        for attempt in 0..DUMP_ATTEMPTS {
            if attempt > 0 {
                Runtime::sleep(DUMP_RETRY_MS);
            }
            let output = Runtime::output(self.backend.ui_dump())
                .map_err(|e| CaptureError::environment(format!("run {ADB} uiautomator: {e}")))?;
            match AndroidDump::parse(&String::from_utf8_lossy(&output.stdout)) {
                Ok(dump) => {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(0));
                    let snap = dump.into_snapshot(screen, self.density, now);
                    // The device may have been turned since the last look.
                    self.set_screen(screen);
                    return Ok(snap);
                }
                Err(error) => failure = error.to_string(),
            }
        }
        Err(CaptureError::target(format!(
            "uiautomator gave no view hierarchy after {DUMP_ATTEMPTS} tries: {failure}"
        )))
    }

    /// Leaves nothing of the session running or stored on the device.
    fn close(&mut self) {
        if let Some(mut child) = self.recording.take() {
            // Killing `adb` does not stop the program it runs on the device.
            let _ = Runtime::status(self.backend.stop_record());
            child.kill();
            let _ = Runtime::status(self.backend.remove());
        }
        if let Some(app) = self.app.take() {
            let _ = Runtime::status(self.backend.stop(&app));
        }
    }
}

impl Drop for AndroidSession {
    fn drop(&mut self) {
        self.close();
    }
}

impl CaptureSession for AndroidSession {
    fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
        match action {
            UiAction::WaitMs { ms } => {
                Runtime::sleep(*ms);
                Ok(())
            }
            UiAction::Click { target_id } => {
                let [x, y] = self.resolve_target_center(target_id)?;
                self.tap_px(x, y)
            }
            UiAction::DoubleClick { target_id } => {
                let [x, y] = self.resolve_target_center(target_id)?;
                self.tap_px(x, y)?;
                Runtime::sleep(DOUBLE_TAP_GAP_MS);
                self.tap_px(x, y)
            }
            UiAction::RightClick { target_id } => {
                let at = self.resolve_target_center(target_id)?;
                self.long_press(at)
            }
            UiAction::Scroll {
                target_id: None,
                dx,
                dy,
            } => self.scroll(*dx, *dy),
            UiAction::PressKey { key, modifiers } => self.press_key(key, modifiers),
            UiAction::TypeText { target_id, text } if target_id.is_empty() => self.type_text(text),
            UiAction::ClickAt { x, y } => self.tap_px(self.to_device_px(*x), self.to_device_px(*y)),
            UiAction::Swipe {
                from,
                to,
                duration_ms,
            } => self.swipe_logical(*from, *to, duration_ms.unwrap_or(SWIPE_MS)),
            UiAction::Drag { from, to, .. } => self.swipe_logical(*from, *to, SWIPE_MS),
            _ => Err(Self::unsupported()),
        }
    }

    fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
        if let WaitCondition::Delay { ms } = condition {
            Runtime::sleep(*ms);
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_millis(self.timeout_ms);
        loop {
            // A screen that is still moving gives no tree, so that is not the end.
            let failure = match self.current_tree() {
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
        self.current_tree()
    }

    fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        let shot_start = Instant::now();
        let png = self.artifacts.png(id)?;
        let shot = self.screencap()?;
        Runtime::write(&png, &shot)
            .map_err(|e| CaptureError::environment(format!("write {}: {e}", png.display())))?;
        let shot_done = Instant::now();
        let screenshot_ms =
            u64::try_from(shot_done.duration_since(shot_start).as_millis()).unwrap_or(u64::MAX);
        let (snapshot, tree_ms, tree_skew_ms) = if self.tree {
            let tree_start = Instant::now();
            let snap = self.view_tree(Self::size_of(&shot)?)?;
            let tree_done = Instant::now();
            let elapsed =
                u64::try_from(tree_done.duration_since(tree_start).as_millis()).unwrap_or(u64::MAX);
            let skew =
                u64::try_from(tree_done.duration_since(shot_done).as_millis()).unwrap_or(u64::MAX);
            (Some(snap), Some(elapsed), Some(skew))
        } else {
            (None, None, None)
        };
        Ok(Checkpoint {
            id: id.to_owned(),
            png,
            snapshot,
            som_png: None,
            som_marks: None,
            timing: Some(CaptureTiming {
                screenshot_ms,
                tree_ms,
                tree_skew_ms,
            }),
        })
    }

    fn start_recording(&mut self) -> Result<(), CaptureError> {
        if self.recording.is_some() {
            return Err(CaptureError::environment(RECORDING_RUNNING));
        }
        let child = Runtime::spawn(self.backend.record())
            .map_err(|e| CaptureError::environment(format!("run {ADB} screenrecord: {e}")))?;
        self.recording = Some(child);
        Ok(())
    }

    fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
        let mp4 = self.artifacts.mp4(id)?;
        let Some(mut child) = self.recording.take() else {
            return Err(CaptureError::environment(NO_RECORDING));
        };
        // Fails when the recording already reached the longest the device allows; the file is
        // there all the same.
        let _ = Runtime::status(self.backend.stop_record());
        let _ = child.wait_within(TOOL_LIMIT);
        Runtime::sleep(RECORDING_FLUSH_MS);
        let pulled = Runtime::status_within(self.backend.pull(&mp4), WORK_LIMIT)
            .is_ok_and(|status| status.success());
        let _ = Runtime::status(self.backend.remove());
        if pulled && Runtime::exists(&mp4) {
            Ok(Clip {
                id: id.to_owned(),
                mp4,
                telemetry: None,
            })
        } else {
            Err(CaptureError::target("the recording could not be retrieved"))
        }
    }

    fn effective_environment(&self) -> Option<EffectiveEnvironment> {
        Some(self.effective_environment.clone())
    }

    fn finish(mut self: Box<Self>) -> Result<(), CaptureError> {
        self.close();
        Ok(())
    }
}

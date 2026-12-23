//! A session on a web page, whichever protocol its browser speaks.

use crate::backend::artifacts::Artifacts;
use crate::backend::dom_tree::{DOM_SNAPSHOT_JS, DomTree};
use crate::backend::encoder::{Encoder, FRAME_LIST, FRAMES_DIR, Frame};
use crate::backend::messages::{NO_FRAMES, NO_RECORDING, RECORDING_RUNNING};
use crate::backend::tree_query;
use crate::common::runtime::{Runtime, WORK_LIMIT};
use crate::common::traits::CaptureSession;
use crate::session::{
    CaptureError, CaptureTiming, Checkpoint, Clip, ClipTelemetry, EffectiveEnvironment,
    Environment, UiTreeMode, WaitCondition,
};
use jacana_protocol::{UiAction, UiSnapshot};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a session evaluates in the page to find elements and ask about them.
const PAGE_HELPERS_JS: &str = include_str!("../web_page.js");
/// Milliseconds between two looks at a page that is being waited for.
const POLL_MS: u64 = 100;
const SETTLE_STABLE_FRAMES: u32 = 3;
const SETTLE_LIMIT_MS: u64 = 600;
const VIEW_TRANSITION_SETTLE_LIMIT_MS: u64 = 1500;
/// Extra time a command that awaits a page script gets on top of the step timeout, so the
/// page's own settle limits cannot trip a short step timeout.
const AWAIT_PROMISE_GRACE_MS: u64 = 2000;
/// Milliseconds a step may take when the plan names no limit.
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
/// Milliseconds a browser that is still starting gets to open and load its first page when
/// the plan names no limit; a cold browser on a busy machine can take over ten seconds.
const DEFAULT_STARTUP_TIMEOUT_MS: u64 = 60_000;
/// A browser's helper processes keep writing to its profile for a moment after it is
/// stopped, so removing the profile is tried again this many times, this far apart.
const PROFILE_REMOVE_ATTEMPTS: u32 = 20;
const PROFILE_REMOVE_RETRY_MS: u64 = 100;
/// Default minimum interval between recorded frames.
const RECORDING_STEP_MS: u64 = 40;
/// Tolerance when comparing frame deltas against the interval so 60 Hz vsync jitter does not
/// drop every other frame.
const FRAME_INTERVAL_TOLERANCE_MS: f64 = 1.0;
/// Milliseconds per second.
const MS_PER_SECOND: f64 = 1000.0;
/// Default interpolation steps for pointer drag gestures.
const DEFAULT_DRAG_STEPS: u32 = 8;
/// Default duration in milliseconds for touch swipe and pinch gestures.
const DEFAULT_GESTURE_DURATION_MS: u64 = 250;
/// Initial half-distance in logical pixels between the two fingers of a pinch gesture.
const PINCH_BASE_OFFSET_PX: f64 = 50.0;

/// A position in the page's viewport, in CSS pixels.
pub(crate) type Point = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MouseButton {
    Left,
    Right,
}

/// One thing the mouse does.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Mouse {
    Move(Point),
    Down(MouseButton),
    Up(MouseButton),
}

/// What a browser's protocol offers. [`WebSession`] builds the rest of a session on it.
///
/// Every method that waits also takes the frames of the recording that arrive meanwhile. Dropping
/// one closes the browser.
pub(crate) trait Browser: Send {
    /// Loads `url`, giving the browser `timeout_ms` to answer.
    fn navigate(&mut self, url: &str, timeout_ms: u64) -> Result<(), CaptureError>;

    /// The value of `expression` in the page, once it settles when it is a promise.
    fn evaluate(&mut self, expression: &str, timeout_ms: u64) -> Result<Value, CaptureError>;

    fn wait_ms(&mut self, ms: u64) -> Result<(), CaptureError>;

    /// Waits for a page that is on its way to take the place of this one, at most `limit_ms`,
    /// and says whether there was one. A protocol whose `evaluate` already waits has nothing
    /// to do.
    fn await_navigation(&mut self, _limit_ms: u64) -> Result<bool, CaptureError> {
        Ok(false)
    }

    fn mouse(&mut self, events: &[Mouse]) -> Result<(), CaptureError>;

    /// Moves one finger along each path at the same time, from its first point to its second.
    fn touch(&mut self, paths: &[[Point; 2]], duration_ms: u64) -> Result<(), CaptureError>;

    fn wheel(&mut self, dx: f64, dy: f64) -> Result<(), CaptureError>;

    /// Types into whatever has the focus.
    fn type_text(&mut self, text: &str) -> Result<(), CaptureError>;

    fn press_key(&mut self, key: &str, modifiers: &[String]) -> Result<(), CaptureError>;

    /// A PNG of the viewport, or of the whole page.
    fn png(&mut self, full_page: bool) -> Result<Vec<u8>, CaptureError>;

    /// Starts putting frames into `recording`.
    fn record(&mut self, recording: Recording) -> Result<(), CaptureError>;

    /// Gives the recording back, when one is running.
    fn stop_recording(&mut self) -> Result<Option<Recording>, CaptureError>;
}

/// How long a browser may take, as the plan says.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) step_ms: u64,
    pub(crate) startup_ms: u64,
}

impl Limits {
    pub(crate) fn of(environment: &Environment) -> Self {
        Self {
            step_ms: environment.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
            startup_ms: environment.timeout_ms.unwrap_or(DEFAULT_STARTUP_TIMEOUT_MS),
        }
    }
}

/// A browser's profile folder, new for each session and removed with it.
///
/// Keep it after the browser's process in a struct: fields drop in order, and a running browser
/// would write the folder again.
pub(crate) struct Profile(PathBuf);

impl Profile {
    /// An empty folder called `name` inside `out`.
    pub(crate) fn create(out: &Path, name: &str) -> Result<Self, CaptureError> {
        // Absolute, because a browser may resolve it from another working directory.
        let dir = std::path::absolute(out.join(name))
            .map_err(|e| CaptureError::environment(format!("{}: {e}", out.display())))?;
        let _ = Runtime::remove_dir_all(&dir);
        Runtime::create_dir_all(&dir)
            .map_err(|e| CaptureError::environment(format!("create {}: {e}", dir.display())))?;
        Ok(Self(dir))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        for attempt in 0..PROFILE_REMOVE_ATTEMPTS {
            if attempt > 0 {
                Runtime::sleep(PROFILE_REMOVE_RETRY_MS);
            }
            let _ = Runtime::remove_dir_all(&self.0);
            if !Runtime::exists(&self.0) {
                break;
            }
        }
    }
}

/// The frames of a clip that is being recorded.
pub(crate) struct Recording {
    dir: PathBuf,
    interval_ms: u64,
    started: Instant,
    /// The time of the first frame on the browser's clock, in seconds.
    clock_started: Option<f64>,
    /// When the first frame arrived, which is `clock_started` on this machine's clock.
    first_arrival: Option<Instant>,
    last_kept_ms: Option<f64>,
    last_raw_ms: Option<f64>,
    max_raw_gap_ms: Option<f64>,
    raw_frames: usize,
    dropped_frames: usize,
    frames: Vec<Frame>,
}

impl Recording {
    fn new(dir: PathBuf, interval_ms: u64) -> Result<Self, CaptureError> {
        let _ = Runtime::remove_dir_all(&dir);
        Runtime::create_dir_all(&dir)
            .map_err(|e| CaptureError::environment(format!("create {}: {e}", dir.display())))?;
        Ok(Self {
            dir,
            interval_ms,
            started: Instant::now(),
            clock_started: None,
            first_arrival: None,
            last_kept_ms: None,
            last_raw_ms: None,
            max_raw_gap_ms: None,
            raw_frames: 0,
            dropped_frames: 0,
            frames: Vec::new(),
        })
    }

    pub(crate) const fn interval(&self) -> Duration {
        Duration::from_millis(self.interval_ms)
    }

    /// Stores a frame, a JPEG in base64, unless it comes sooner after the last one than the
    /// interval. `clock` is when the browser showed it, in seconds on any clock.
    pub(crate) fn add(
        &mut self,
        clock: Option<f64>,
        jpeg: Option<&str>,
    ) -> Result<(), CaptureError> {
        let arrival = Instant::now();
        self.raw_frames += 1;
        let elapsed_ms = if let Some(clock) = clock {
            self.first_arrival.get_or_insert(arrival);
            let started = *self.clock_started.get_or_insert(clock);
            (clock - started).max(0.0) * MS_PER_SECOND
        } else {
            arrival.duration_since(self.started).as_secs_f64() * MS_PER_SECOND
        };
        if let Some(previous) = self.last_raw_ms {
            let gap = (elapsed_ms - previous).max(0.0);
            self.max_raw_gap_ms = Some(self.max_raw_gap_ms.map_or(gap, |max| max.max(gap)));
        }
        self.last_raw_ms = Some(elapsed_ms);

        #[allow(clippy::cast_precision_loss)]
        let min_interval_ms = self.interval_ms as f64;
        if self
            .last_kept_ms
            .is_some_and(|last| (elapsed_ms - last) + FRAME_INTERVAL_TOLERANCE_MS < min_interval_ms)
        {
            self.dropped_frames += 1;
            return Ok(());
        }
        let data = decode(jpeg)
            .ok_or_else(|| CaptureError::target("the browser sent an empty screencast frame"))?;
        let file = self.dir.join(format!("frame-{:05}.jpg", self.frames.len()));
        Runtime::write(&file, &data).map_err(|error| {
            CaptureError::environment(format!("write frame {}: {error}", file.display()))
        })?;
        self.frames.push(Frame {
            file,
            ms: elapsed_ms,
        });
        self.last_kept_ms = Some(elapsed_ms);
        Ok(())
    }

    /// Encodes the frames into the clip `id` at `mp4`, holding each until the next was taken
    /// and the last until now.
    fn finish(self, id: &str, mp4: PathBuf) -> Result<Clip, CaptureError> {
        let duration_ms = self.started.elapsed().as_secs_f64() * MS_PER_SECOND;
        // Frame times count from the first frame, so the clip ends that long after it.
        let end_ms = self.first_arrival.map_or(duration_ms, |first| {
            first.elapsed().as_secs_f64() * MS_PER_SECOND
        });
        let encoded = self.encode(end_ms, &mp4);
        let _ = Runtime::remove_dir_all(&self.dir);
        encoded?;
        let encoded_frames = self.frames.len();
        #[allow(clippy::cast_precision_loss)]
        let effective_fps = if duration_ms > 0.0 {
            encoded_frames as f64 / (duration_ms / MS_PER_SECOND)
        } else {
            0.0
        };
        #[allow(clippy::cast_precision_loss)]
        let requested_fps = Some(MS_PER_SECOND / self.interval_ms as f64);
        Ok(Clip {
            id: id.to_owned(),
            mp4,
            telemetry: Some(ClipTelemetry {
                raw_frames: self.raw_frames,
                dropped_frames: self.dropped_frames,
                encoded_frames,
                duration_ms,
                effective_fps,
                requested_fps,
                max_raw_gap_ms: self.max_raw_gap_ms,
            }),
        })
    }

    fn encode(&self, end_ms: f64, mp4: &Path) -> Result<(), CaptureError> {
        if self.frames.is_empty() {
            return Err(CaptureError::target(NO_FRAMES));
        }
        let list = self.dir.join(FRAME_LIST);
        let script = Encoder::frame_list(&self.frames, Some(end_ms));
        Runtime::write(&list, script.as_bytes())
            .map_err(|e| CaptureError::environment(format!("write the frame list: {e}")))?;
        let output = Runtime::output_within(Encoder::command(&list, mp4), WORK_LIMIT)
            .map_err(|e| CaptureError::environment(format!("run ffmpeg: {e}")))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(CaptureError::environment(Encoder::failure_message(&output)))
        }
    }
}

/// The bytes of a picture the browser sent in base64, when there are any.
pub(crate) fn decode(picture: Option<&str>) -> Option<Vec<u8>> {
    picture
        .and_then(crate::backend::base64::decode)
        .filter(|bytes| !bytes.is_empty())
}

/// `value` as a JavaScript literal.
fn literal(value: Option<&str>) -> String {
    Value::from(value).to_string()
}

/// One page of a headless browser.
pub(crate) struct WebSession<B> {
    browser: B,
    artifacts: Artifacts,
    /// Whether the plan wants the page's tree with each screenshot.
    tree: bool,
    limits: Limits,
    settle_ms: u64,
    frame_interval_ms: u64,
    recording: bool,
    effective_environment: EffectiveEnvironment,
}

impl<B: Browser + 'static> WebSession<B> {
    /// Loads `url` into a browser that already shows pages as `environment` says.
    pub(crate) fn open(
        browser: B,
        url: &str,
        environment: &Environment,
        effective_environment: EffectiveEnvironment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let mut session = Self {
            browser,
            artifacts: Artifacts::create(out)?,
            tree: environment.ui_tree != UiTreeMode::Off || environment.som,
            limits: Limits::of(environment),
            settle_ms: environment.settle_ms.unwrap_or(0),
            frame_interval_ms: environment
                .frame_interval_ms
                .unwrap_or(RECORDING_STEP_MS)
                .max(1),
            recording: false,
            effective_environment,
        };
        session.load(url, environment.warmup_ms)?;
        Ok(Box::new(session))
    }

    fn load(&mut self, url: &str, warmup_ms: u64) -> Result<(), CaptureError> {
        self.browser.navigate(url, self.limits.startup_ms)?;
        self.until("pageLoaded()", "the page to load")?;
        self.browser.wait_ms(warmup_ms)
    }

    /// The value of `call`, which may use what `script` declares. Neither leaves anything in
    /// the page's own scope.
    fn call(&mut self, script: &str, call: &str, timeout_ms: u64) -> Result<Value, CaptureError> {
        let expression = format!("(() => {{\n{script}\nreturn {call};\n}})()");
        self.browser.evaluate(&expression, timeout_ms)
    }

    fn helper(&mut self, call: &str) -> Result<Value, CaptureError> {
        self.call(PAGE_HELPERS_JS, call, self.limits.step_ms)
    }

    /// Like [`Self::helper`], for one that waits for the page as long as its own limit says.
    fn waiting_helper(&mut self, call: &str) -> Result<Value, CaptureError> {
        let timeout_ms = self.limits.step_ms.saturating_add(AWAIT_PROMISE_GRACE_MS);
        self.call(PAGE_HELPERS_JS, call, timeout_ms)
    }

    fn settle(&mut self) -> Result<(), CaptureError> {
        let still = format!("pageSettle({SETTLE_STABLE_FRAMES}, {SETTLE_LIMIT_MS})");
        self.waiting_helper(&still)?;
        // What just happened may have asked for another page, which this one is still in the
        // place of.
        if self.browser.await_navigation(self.limits.step_ms)? {
            self.until("pageLoaded()", "the page to load")?;
            self.waiting_helper(&still)?;
        }
        if self.settle_ms > 0 {
            self.browser.wait_ms(self.settle_ms)?;
        }
        Ok(())
    }

    fn center(&mut self, target_id: &str) -> Result<Point, CaptureError> {
        self.waiting_helper(&format!(
            "pageWaitForViewTransition({VIEW_TRANSITION_SETTLE_LIMIT_MS})"
        ))?;
        let center = self.helper(&format!("pageCenter({})", literal(Some(target_id))))?;
        let coordinate = |name| center.get(name).and_then(Value::as_f64);
        coordinate("x")
            .zip(coordinate("y"))
            .map(|(x, y)| [x, y])
            .ok_or_else(|| CaptureError::target(format!("missing coordinates for {target_id}")))
    }

    /// Clicks `count` times in a row.
    fn click(&mut self, at: Point, button: MouseButton, count: usize) -> Result<(), CaptureError> {
        let mut events = vec![Mouse::Move(at)];
        for _ in 0..count {
            events.extend([Mouse::Down(button), Mouse::Up(button)]);
        }
        self.browser.mouse(&events)
    }

    fn drag(&mut self, from: Point, to: Point, steps: Option<u32>) -> Result<(), CaptureError> {
        let count = steps.unwrap_or(DEFAULT_DRAG_STEPS).max(1);
        let mut events = vec![Mouse::Move(from), Mouse::Down(MouseButton::Left)];
        events.extend(
            (1..=count)
                .map(|step| Mouse::Move(between(from, to, f64::from(step) / f64::from(count)))),
        );
        events.push(Mouse::Up(MouseButton::Left));
        self.browser.mouse(&events)
    }

    fn pinch(
        &mut self,
        [x, y]: Point,
        scale: f64,
        duration_ms: Option<u64>,
    ) -> Result<(), CaptureError> {
        let factor = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let finger = |side: f64| {
            let offset = side * PINCH_BASE_OFFSET_PX;
            [[x + offset, y], [x + offset * factor, y]]
        };
        self.browser.touch(
            &[finger(-1.0), finger(1.0)],
            duration_ms.unwrap_or(DEFAULT_GESTURE_DURATION_MS),
        )
    }

    fn focus(&mut self, target_id: &str, clear: bool) -> Result<(), CaptureError> {
        let target = literal(Some(target_id));
        self.helper(&format!("pageFocus({target}, {clear})"))
            .map(|_| ())
    }

    /// Asks the page until `condition`, a call that answers true, holds.
    fn until(&mut self, condition: &str, what: &str) -> Result<(), CaptureError> {
        self.poll(what, |session| {
            Ok(session.helper(condition)? == Value::Bool(true))
        })
    }

    fn poll(
        &mut self,
        what: &str,
        mut holds: impl FnMut(&mut Self) -> Result<bool, CaptureError>,
    ) -> Result<(), CaptureError> {
        let timeout_ms = self.limits.step_ms;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while !holds(self)? {
            if Instant::now() >= deadline {
                return Err(CaptureError::target(format!(
                    "timed out after {timeout_ms} ms waiting for {what}"
                )));
            }
            self.browser.wait_ms(POLL_MS)?;
        }
        Ok(())
    }

    /// The tree of the page as it is now.
    fn page_tree(&mut self) -> Result<UiSnapshot, CaptureError> {
        let value = self.call(DOM_SNAPSHOT_JS, "domSnapshot()", self.limits.step_ms)?;
        let tree: UiSnapshot = serde_json::from_value(value)
            .map_err(|e| CaptureError::target(format!("the page's tree is malformed: {e}")))?;
        Ok(DomTree::finish(tree))
    }

    fn save_screenshot(&mut self, id: &str, full_page: bool) -> Result<Checkpoint, CaptureError> {
        let millis = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        let png = self.artifacts.png(id)?;
        let started = Instant::now();
        let data = self.browser.png(full_page)?;
        Runtime::write(&png, &data)
            .map_err(|e| CaptureError::environment(format!("write {}: {e}", png.display())))?;
        let shot = Instant::now();
        let snapshot = if self.tree {
            let snapshot = self.page_tree()?;
            self.effective_environment.viewport = snapshot.viewport;
            self.effective_environment.scale = snapshot.effective_scale();
            Some(snapshot)
        } else {
            None
        };
        // The tree is read right after the screenshot, so it is as old as it took to read.
        let tree_ms = snapshot.is_some().then(|| millis(shot.elapsed()));
        Ok(Checkpoint {
            id: id.to_owned(),
            png,
            snapshot,
            som_png: None,
            som_marks: None,
            timing: Some(CaptureTiming {
                screenshot_ms: millis(shot.duration_since(started)),
                tree_ms,
                tree_skew_ms: tree_ms,
            }),
        })
    }
}

/// The point that is `part` of the way from one point to another.
pub(crate) fn between(from: Point, to: Point, part: f64) -> Point {
    [0, 1].map(|axis: usize| from[axis] + (to[axis] - from[axis]) * part)
}

impl<B: Browser + 'static> CaptureSession for WebSession<B> {
    fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
        let action = tree_query::on_page(action, || self.page_tree())?;
        match action.as_ref() {
            UiAction::WaitMs { ms } => return self.browser.wait_ms(*ms),
            UiAction::Click { target_id } => {
                let at = self.center(target_id)?;
                self.click(at, MouseButton::Left, 1)?;
            }
            UiAction::ClickAt { x, y } => self.click([*x, *y], MouseButton::Left, 1)?,
            UiAction::DoubleClick { target_id } => {
                let at = self.center(target_id)?;
                self.click(at, MouseButton::Left, 2)?;
            }
            UiAction::RightClick { target_id } => {
                let at = self.center(target_id)?;
                self.click(at, MouseButton::Right, 1)?;
            }
            UiAction::Hover { target_id } => {
                let at = self.center(target_id)?;
                self.browser.mouse(&[Mouse::Move(at)])?;
            }
            UiAction::Drag { from, to, steps } => self.drag(*from, *to, *steps)?,
            UiAction::Swipe {
                from,
                to,
                duration_ms,
            } => self.browser.touch(
                &[[*from, *to]],
                duration_ms.unwrap_or(DEFAULT_GESTURE_DURATION_MS),
            )?,
            UiAction::Pinch {
                center,
                scale,
                duration_ms,
            } => self.pinch(*center, *scale, *duration_ms)?,
            UiAction::Focus { target_id } => self.focus(target_id, false)?,
            UiAction::TypeText { target_id, text } => {
                if !target_id.is_empty() {
                    self.focus(target_id, true)?;
                }
                self.browser.type_text(text)?;
            }
            UiAction::PressKey { key, modifiers } => self.browser.press_key(key, modifiers)?,
            UiAction::Scroll {
                target_id: Some(target_id),
                dx,
                dy,
            } => {
                let target = literal(Some(target_id));
                self.helper(&format!("pageScroll({target}, {dx}, {dy})"))?;
            }
            UiAction::Scroll {
                target_id: None,
                dx,
                dy,
            } => self.browser.wheel(*dx, *dy)?,
            UiAction::ScrollIntoView { target_id } => {
                let target = literal(Some(target_id));
                self.helper(&format!("pageScrollIntoView({target})"))?;
            }
            UiAction::ScrollTo { target_id, x, y } => {
                let target = literal(target_id.as_deref());
                self.helper(&format!("pageScrollTo({target}, {x}, {y})"))?;
            }
            UiAction::ScrollToEnd { target_id } => {
                let target = literal(target_id.as_deref());
                self.helper(&format!("pageScrollTo({target}, null, null)"))?;
            }
        }
        self.settle()
    }

    fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
        match condition {
            WaitCondition::Delay { ms } => self.browser.wait_ms(*ms),
            WaitCondition::Visible { target_id } if tree_query::needs_tree(target_id) => self
                .poll(&condition.to_string(), |session| {
                    tree_query::meets(&session.page_tree()?, condition)
                }),
            WaitCondition::Visible { target_id } => self.until(
                &format!("pageVisible({})", literal(Some(target_id))),
                &format!("{target_id} to show"),
            ),
            WaitCondition::Text { text } => self.until(
                &format!("pageHasText({})", literal(Some(text))),
                &format!("the text {text}"),
            ),
        }
    }

    fn observe(&mut self) -> Result<UiSnapshot, CaptureError> {
        self.page_tree()
    }

    fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        self.save_screenshot(id, false)
    }

    fn screenshot_full_page(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        self.save_screenshot(id, true)
    }

    fn start_recording(&mut self) -> Result<(), CaptureError> {
        crate::ffmpeg::check().map_err(CaptureError::environment)?;
        if self.recording {
            return Err(CaptureError::environment(RECORDING_RUNNING));
        }
        let recording = Recording::new(self.artifacts.file(FRAMES_DIR), self.frame_interval_ms)?;
        self.browser.record(recording)?;
        self.recording = true;
        Ok(())
    }

    fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
        let mp4 = self.artifacts.mp4(id)?;
        self.recording = false;
        self.browser
            .stop_recording()?
            .ok_or_else(|| CaptureError::environment(NO_RECORDING))?
            .finish(id, mp4)
    }

    fn effective_environment(&self) -> Option<EffectiveEnvironment> {
        Some(self.effective_environment.clone())
    }

    fn finish(self: Box<Self>) -> Result<(), CaptureError> {
        drop(self);
        Ok(())
    }
}

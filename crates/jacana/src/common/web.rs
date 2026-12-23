//! The Playwright web backend as a session.

use crate::backend::WebBackend;
use crate::backend::artifacts::Artifacts;
use crate::backend::messages::{DRIVER_EXITED, DRIVER_NO_PIPES, NO_FRAMES};
use crate::backend::tree_query;
use crate::backend::web::{Encoder, FRAME_LIST, FRAMES_DIR};
use crate::backend::web_driver::{DriverReply, DriverRequest, Frame};
use crate::common::keys;
use crate::common::runtime::{Child, ReadMessage, Runtime, WORK_LIMIT};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::session::{
    Capabilities, Capability, CaptureError, CaptureTiming, Checkpoint, Clip, EffectiveEnvironment,
    Environment, Target, UiTreeMode, WaitCondition,
};
use jacana_protocol::{UiAction, UiSnapshot};
use std::borrow::Cow;
use std::path::Path;
use std::time::{Duration, Instant};

impl WebBackend {
    /// Auto-discovers `node` and a local `playwright` module installation for `browser_engine`.
    #[must_use]
    pub fn discover(browser_engine: &str) -> Option<Self> {
        if !Self::is_supported_engine(browser_engine) {
            return None;
        }
        let candidates = Self::candidates()?;
        let mut node_bin = None;
        for node in candidates.nodes {
            let works = node.as_os_str() == "node"
                && Runtime::status(Self::node_probe(&node)).is_ok_and(|status| status.success());
            if works || Runtime::is_file(&node) {
                node_bin = Some(node);
                break;
            }
        }
        let mut playwright_module = None;
        for module in candidates.modules {
            if Runtime::exists(&module) {
                playwright_module = Some(module);
                break;
            }
        }
        Some(Self {
            browser_engine: browser_engine.to_owned(),
            node_bin: node_bin?,
            playwright_module: playwright_module?,
        })
    }

    /// Discovers `WebBackend` for the first supported engine in `preferred` (or
    /// `SUPPORTED_ENGINES` when `preferred` is empty).
    #[must_use]
    pub fn discover_any(preferred: &[&str]) -> Option<Self> {
        let engines = if preferred.is_empty() {
            crate::backend::web::SUPPORTED_ENGINES
        } else {
            preferred
        };
        for engine in engines {
            if let Some(backend) = Self::discover(engine) {
                return Some(backend);
            }
        }
        None
    }
}

impl WebBackend {
    /// What a session can do.
    pub(crate) const CAPABILITIES: Capabilities = Capabilities::of(&[
        Capability::Actions,
        Capability::Waits,
        Capability::UiTree,
        Capability::Marks,
        Capability::ColorScheme,
        Capability::Scale,
        Capability::FullPage,
    ])
    .with_clips();
}

impl CaptureBackend for WebBackend {
    fn id(&self) -> &'static str {
        "web-playwright"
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
        let url = target.as_url()?;
        crate::common::network::check_network_url(environment.network_policy, url)?;
        Runtime::create_dir_all(out)
            .map_err(|e| CaptureError::environment(format!("create {}: {e}", out.display())))?;
        let child = Runtime::spawn(self.driver())
            .map_err(|e| CaptureError::environment(format!("run node: {e}")))?;
        if !child.has_pipes() {
            return Err(CaptureError::environment(DRIVER_NO_PIPES));
        }
        let mut session = WebSession {
            child,
            artifacts: Artifacts::new(out),
            tree: environment.ui_tree != UiTreeMode::Off || environment.som,
            wait_limit: Duration::from_millis(environment.timeout_ms.unwrap_or(WAIT_TIMEOUT_MS)),
            step_limit: DRIVER_GRACE
                + Duration::from_millis(
                    environment.timeout_ms.unwrap_or(0) + environment.settle_ms.unwrap_or(0),
                ),
            effective_environment: EffectiveEnvironment {
                backend: self.id().to_owned(),
                renderer: Some(self.browser_engine.clone()),
                renderer_version: None,
                platform: std::env::consts::OS.to_owned(),
                viewport: environment.viewport,
                scale: environment.scale,
            },
        };
        session.call(&DriverRequest::launch(self, url, environment))?;
        Ok(Box::new(session))
    }
}

/// Milliseconds a wait may take when the plan names no limit; the driver's own default.
const WAIT_TIMEOUT_MS: u64 = 10_000;
/// Milliseconds between two looks at a page that is being waited for.
const WAIT_POLL_MS: u64 = 100;
/// What ends a message of the driver.
const LINE_END: u8 = b'\n';
/// Longest the driver may take over a step on top of the step's own limit: it has limits of its
/// own, so this is only for one that hangs.
const DRIVER_GRACE: Duration = Duration::from_mins(1);

/// A browser page driven through a long-lived Playwright process.
struct WebSession {
    child: Child,
    artifacts: Artifacts,
    /// Whether the plan wants the DOM tree with each screenshot.
    tree: bool,
    /// Longest the driver may take to answer, pauses the plan asks for aside.
    step_limit: Duration,
    /// Longest a wait may take.
    wait_limit: Duration,
    effective_environment: EffectiveEnvironment,
}

impl WebSession {
    /// Sends `request` and waits for the driver's answer.
    fn call(&mut self, request: &DriverRequest<'_>) -> Result<DriverReply, CaptureError> {
        let line = request
            .to_line()
            .map_err(|e| CaptureError::environment(format!("write to the driver: {e}")))?;
        self.child
            .write(&line)
            .map_err(|e| CaptureError::environment(format!("write to the driver: {e}")))?;
        let limit = self.step_limit + request.pause();
        let reply = match self
            .child
            .read_message_timeout(LINE_END, limit)
            .map_err(|e| CaptureError::environment(format!("read from the driver: {e}")))?
        {
            ReadMessage::Message(line) => line,
            ReadMessage::Eof => return Err(CaptureError::environment(DRIVER_EXITED)),
            ReadMessage::Timeout => {
                // Its answer would pass for the one to the next request.
                self.child.kill();
                return Err(CaptureError::target(format!(
                    "timed out after {limit:?} waiting for the browser driver"
                )));
            }
        };
        DriverReply::from_line(&String::from_utf8_lossy(&reply))
            .map_err(|e| CaptureError::environment(format!("read from the driver: {e}")))?
            .into_result()
    }

    /// One checkpoint of the viewport, or of the whole page when `full_page`.
    fn shoot(&mut self, id: &str, full_page: bool) -> Result<Checkpoint, CaptureError> {
        let start = Instant::now();
        let png = self.artifacts.png(id)?;
        let mut reply = self.call(&DriverRequest::Screenshot {
            path: &png,
            tree: self.tree,
            full_page,
        })?;
        let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        let snapshot = reply.tree();
        if let Some(ref snap) = snapshot {
            self.effective_environment.viewport = snap.viewport;
            self.effective_environment.scale = snap.effective_scale();
        }
        Ok(Checkpoint {
            id: id.to_owned(),
            png,
            snapshot,
            som_png: None,
            som_marks: None,
            timing: Some(CaptureTiming {
                screenshot_ms: elapsed,
                tree_ms: None,
                tree_skew_ms: None,
            }),
        })
    }

    /// Encodes `frames` into `mp4`, holding each until the next was taken.
    fn encode(frames: &[Frame], mp4: &Path, list: &Path) -> Result<(), CaptureError> {
        Runtime::write(list, Encoder::frame_list(frames, None).as_bytes())
            .map_err(|e| CaptureError::environment(format!("write the frame list: {e}")))?;
        let output = Runtime::output_within(Encoder::command(list, mp4), WORK_LIMIT)
            .map_err(|e| CaptureError::environment(format!("run ffmpeg: {e}")))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(CaptureError::environment(Encoder::failure_message(&output)))
        }
    }
}

impl CaptureSession for WebSession {
    fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
        let mut action = tree_query::on_page(action, || self.observe())?;
        if let UiAction::PressKey { key, modifiers } = action.as_ref() {
            let modifiers = keys::modifiers(modifiers)?;
            action = Cow::Owned(UiAction::PressKey {
                key: keys::canonical(key).to_owned(),
                modifiers: modifiers.into_iter().map(str::to_owned).collect(),
            });
        }
        self.call(&DriverRequest::Perform { action: &action })
            .map(|_| ())
    }

    fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
        if let WaitCondition::Visible { target_id } = condition
            && tree_query::needs_tree(target_id)
        {
            let deadline = Instant::now() + self.wait_limit;
            while !tree_query::meets(&self.observe()?, condition)? {
                if Instant::now() >= deadline {
                    return Err(CaptureError::target(format!(
                        "timed out after {} ms waiting for {condition}",
                        self.wait_limit.as_millis()
                    )));
                }
                Runtime::sleep(WAIT_POLL_MS);
            }
            return Ok(());
        }
        self.call(&DriverRequest::Wait { condition }).map(|_| ())
    }

    fn observe(&mut self) -> Result<UiSnapshot, CaptureError> {
        self.call(&DriverRequest::Observe)?
            .tree()
            .ok_or_else(|| CaptureError::environment("the driver sent no tree"))
    }

    fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        self.shoot(id, false)
    }

    fn screenshot_full_page(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        self.shoot(id, true)
    }

    fn start_recording(&mut self) -> Result<(), CaptureError> {
        crate::ffmpeg::require()?;
        let dir = self.artifacts.file(FRAMES_DIR);
        let _ = Runtime::remove_dir_all(&dir);
        Runtime::create_dir_all(&dir)
            .map_err(|e| CaptureError::environment(format!("create {}: {e}", dir.display())))?;
        self.call(&DriverRequest::StartRecording { dir: &dir })?;
        Ok(())
    }

    fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
        let mp4 = self.artifacts.mp4(id)?;
        let reply = self.call(&DriverRequest::StopRecording)?;
        let dir = self.artifacts.file(FRAMES_DIR);
        let encoded = if reply.frames.is_empty() {
            Err(CaptureError::environment(NO_FRAMES))
        } else {
            Self::encode(&reply.frames, &mp4, &dir.join(FRAME_LIST))
        };
        let _ = Runtime::remove_dir_all(&dir);
        encoded?;
        Ok(Clip {
            id: id.to_owned(),
            mp4,
            telemetry: None,
        })
    }

    fn effective_environment(&self) -> Option<EffectiveEnvironment> {
        Some(self.effective_environment.clone())
    }

    fn finish(mut self: Box<Self>) -> Result<(), CaptureError> {
        let closed = self.call(&DriverRequest::Close).map(|_| ());
        self.child.kill();
        let _ = Runtime::remove_dir_all(&self.artifacts.file(FRAMES_DIR));
        closed
    }
}

//! The Chromium backend as a session, written once and generated for each flavour.
//!
//! On Unix the session keeps one headless browser and speaks the Chrome `DevTools` Protocol to
//! it over a pair of pipes: JSON messages, each ended by a NUL byte. Elsewhere it launches the
//! browser with `--remote-debugging-port=0` and speaks the protocol over a local `WebSocket`.

#[maybe_async_cfg::maybe(
    idents(
        flavour(sync = "sync", async = "asynchronous"),
        rt(sync = "rt_sync", async = "rt_async")
    ),
    sync(feature = "sync"),
    async(feature = "async")
)]
pub(crate) mod flavour {
    use crate::backend::CdpBackend;
    use crate::backend::artifacts::Artifacts;
    use crate::backend::cdp::{BROWSER_CANDIDATES, PAGE_HELPERS_JS};
    use crate::backend::dom_tree::{DOM_SNAPSHOT_JS, DomTree};
    use crate::backend::messages::NO_FRAMES;
    use crate::backend::tool::Tool;
    use crate::backend::web::{Encoder, FRAME_LIST, FRAMES_DIR};
    use crate::backend::web_driver::Frame;
    #[cfg(not(unix))]
    use crate::common::cdp_ws::flavour::{WsClient, wait_for_devtools_url};
    use crate::common::keys::{KeyPress, SHIFT};
    use crate::common::rt::{Child, ReadMessage, Runtime};
    use crate::common::traits::flavour::{CaptureBackend, CaptureSession};
    use crate::session::{
        Capabilities, Capability, CaptureError, CaptureTiming, Checkpoint, Clip, ClipTelemetry,
        ColorScheme, EffectiveEnvironment, Environment, NetworkPolicy, Target, UiTreeMode,
        WaitCondition,
    };
    use jacana_protocol::{UiAction, UiSnapshot};
    use serde_json::{Value, json};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// The byte that ends every message on the protocol's pipes.
    #[cfg(unix)]
    const MESSAGE_END: u8 = 0;
    /// Folder, inside the output directory, that holds the browser's profile for a session.
    const PROFILE_DIR: &str = ".chromium-profile";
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
    /// the plan names no limit; a cold Chromium on a busy machine can take over ten seconds.
    const DEFAULT_STARTUP_TIMEOUT_MS: u64 = 60_000;
    /// The browser's helper processes keep writing to its profile for a moment after it is
    /// stopped, so removing the profile is tried again this many times, this far apart.
    const PROFILE_REMOVE_ATTEMPTS: u32 = 20;
    const PROFILE_REMOVE_RETRY_MS: u64 = 100;
    /// Default minimum interval between recorded compositor frames.
    const RECORDING_STEP_MS: u64 = 40;
    /// Tolerance when comparing compositor frame deltas against `frame_interval_ms` so 60 Hz
    /// vsync jitter does not drop every other frame.
    const FRAME_INTERVAL_TOLERANCE_MS: f64 = 1.0;
    /// Milliseconds per second.
    const MS_PER_SECOND: f64 = 1000.0;
    /// Default interpolation steps for pointer drag gestures.
    const DEFAULT_DRAG_STEPS: u32 = 8;
    /// Default interpolation steps for touch swipe and pinch gestures.
    const DEFAULT_SWIPE_STEPS: u32 = 8;
    /// Default duration in milliseconds for touch swipe and pinch gestures.
    const DEFAULT_GESTURE_DURATION_MS: u64 = 250;
    /// Initial half-distance in logical pixels between the two fingers of a pinch gesture.
    const PINCH_BASE_OFFSET_PX: f64 = 50.0;

    /// Finds a Chromium-family browser.
    #[cfg_attr(feature = "async", async_trait::async_trait)]
    pub trait CdpDiscovery: Sized {
        /// Discovers a Chromium-family browser binary via env override or `PATH`.
        async fn discover() -> Option<Self>;
    }

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl CdpDiscovery for CdpBackend {
        async fn discover() -> Option<Self> {
            if let Some(env_bin) = Self::env_browser_bin()
                && Runtime::is_file(&env_bin).await
            {
                return Some(Self::new(env_bin));
            }
            for candidate in BROWSER_CANDIDATES {
                if Runtime::is_available(Tool(candidate)).await {
                    return Some(Self::new(candidate));
                }
            }
            None
        }
    }

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl CaptureBackend for CdpBackend {
        fn id(&self) -> &'static str {
            "web-chromium-cdp"
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::of(&[
                Capability::Actions,
                Capability::UiTree,
                Capability::ColorScheme,
                Capability::Scale,
                Capability::FullPage,
            ])
            .with_clips()
        }

        async fn start(
            &self,
            target: &Target,
            environment: &Environment,
            out: &Path,
        ) -> Result<Box<dyn CaptureSession>, CaptureError> {
            crate::common::network::flavour::check_network_url(
                environment.network_policy,
                &target.command,
            )
            .await?;
            Runtime::create_dir_all(out)
                .await
                .map_err(|e| CaptureError::environment(format!("create {}: {e}", out.display())))?;
            let startup_timeout_ms = environment.timeout_ms.unwrap_or(DEFAULT_STARTUP_TIMEOUT_MS);
            let profile = out.join(PROFILE_DIR);
            let _ = Runtime::remove_dir_all(&profile).await;
            #[allow(unused_mut)]
            let mut child = Runtime::spawn(self.launch(environment, &profile)).map_err(|e| {
                CaptureError::environment(format!("run {}: {e}", self.browser_bin.display()))
            })?;
            #[cfg(unix)]
            if !child.has_pipes() {
                return Err(CaptureError::environment(
                    "the browser has no protocol pipes",
                ));
            }
            #[cfg(not(unix))]
            let ws = match connect_devtools_ws(&mut child, &profile, startup_timeout_ms).await {
                Ok(ws) => ws,
                Err(error) => {
                    child.kill().await;
                    return Err(error);
                }
            };
            let mut session = CdpSession {
                child,
                #[cfg(not(unix))]
                ws,
                session_id: String::new(),
                next_id: 0,
                artifacts: Artifacts::new(out),
                profile,
                tree: environment.ui_tree != UiTreeMode::Off || environment.som,
                timeout_ms: environment.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
                startup_timeout_ms,
                settle_ms: environment.settle_ms.unwrap_or(0),
                network_policy: environment.network_policy,
                frame_interval_ms: environment
                    .frame_interval_ms
                    .unwrap_or(RECORDING_STEP_MS)
                    .max(1),
                recording: None,
                effective_environment: EffectiveEnvironment {
                    backend: self.id().to_owned(),
                    renderer: None,
                    renderer_version: None,
                    platform: std::env::consts::OS.to_owned(),
                    viewport: environment.viewport,
                    scale: environment.scale,
                },
            };
            if let Err(error) = session.open(&target.command, environment).await {
                let _ = Box::new(session).finish().await;
                return Err(error);
            }
            Ok(Box::new(session))
        }
    }

    #[cfg(not(unix))]
    async fn connect_devtools_ws(
        child: &mut Child,
        profile: &Path,
        timeout_ms: u64,
    ) -> Result<WsClient, CaptureError> {
        let ws_url = wait_for_devtools_url(child, profile, timeout_ms).await?;
        WsClient::connect(&ws_url).await.map_err(|e| {
            CaptureError::environment(format!("connect to DevTools WebSocket {ws_url}: {e}"))
        })
    }

    /// State of an active compositor-frame recording.
    struct Recording {
        dir: PathBuf,
        started: Instant,
        browser_started: Option<f64>,
        /// When the first frame arrived, which is `browser_started` on this machine's clock.
        first_arrival: Option<Instant>,
        last_kept_ms: Option<f64>,
        last_raw_ms: Option<f64>,
        max_raw_gap_ms: Option<f64>,
        raw_frames: usize,
        dropped_frames: usize,
        frames: Vec<Frame>,
    }

    /// One page of a headless browser, driven over the Chrome `DevTools` Protocol.
    struct CdpSession {
        child: Child,
        #[cfg(not(unix))]
        ws: WsClient,
        /// The page's session on the protocol, once it is attached.
        session_id: String,
        /// The id of the last command sent.
        next_id: u64,
        artifacts: Artifacts,
        profile: PathBuf,
        /// Whether the plan wants the page's tree with each screenshot.
        tree: bool,
        timeout_ms: u64,
        /// How long the browser gets to answer while it is still starting.
        startup_timeout_ms: u64,
        settle_ms: u64,
        network_policy: NetworkPolicy,
        frame_interval_ms: u64,
        recording: Option<Recording>,
        effective_environment: EffectiveEnvironment,
    }

    impl CdpSession {
        async fn send_raw(&mut self, mut bytes: Vec<u8>) -> Result<(), CaptureError> {
            #[cfg(unix)]
            {
                bytes.push(MESSAGE_END);
                self.child
                    .write(&bytes)
                    .await
                    .map_err(|e| CaptureError::environment(format!("write to the browser: {e}")))
            }
            #[cfg(not(unix))]
            {
                let _ = &mut bytes;
                self.ws
                    .send_text(&bytes)
                    .await
                    .map_err(|e| CaptureError::environment(format!("write to the browser: {e}")))
            }
        }

        async fn read_raw_timeout(
            &mut self,
            timeout: Duration,
        ) -> Result<ReadMessage, CaptureError> {
            #[cfg(unix)]
            {
                self.child
                    .read_message_timeout(MESSAGE_END, timeout)
                    .await
                    .map_err(|e| CaptureError::environment(format!("read from the browser: {e}")))
            }
            #[cfg(not(unix))]
            {
                self.ws
                    .read_message_timeout(timeout)
                    .await
                    .map_err(|e| CaptureError::environment(format!("read from the browser: {e}")))
            }
        }

        /// Sends a CDP command without waiting for its reply, returning its assigned id.
        async fn send_only(
            &mut self,
            to_page: bool,
            method: &str,
            params: Value,
        ) -> Result<u64, CaptureError> {
            self.next_id += 1;
            let id = self.next_id;
            let mut message = json!({ "id": id, "method": method });
            message["params"] = params;
            if to_page {
                message["sessionId"] = Value::String(self.session_id.clone());
            }
            let bytes = serde_json::to_vec(&message)
                .map_err(|e| CaptureError::environment(format!("write to the browser: {e}")))?;
            self.send_raw(bytes).await?;
            Ok(id)
        }

        /// Processes one raw CDP message, dispatching async events and returning the JSON reply
        /// when its `id` matches `expected_id`.
        async fn handle_incoming(
            &mut self,
            raw: &[u8],
            expected_id: Option<u64>,
        ) -> Result<Option<Value>, CaptureError> {
            let reply: Value = serde_json::from_slice(raw)
                .map_err(|e| CaptureError::environment(format!("read from the browser: {e}")))?;
            if reply.get("method").and_then(Value::as_str) == Some("Page.screencastFrame") {
                self.record_screencast_frame(&reply).await?;
                return Ok(None);
            }
            if self.network_policy == NetworkPolicy::PublicOnly
                && reply.get("method").and_then(Value::as_str) == Some("Fetch.requestPaused")
                && let Some(req_id) = reply.pointer("/params/requestId").and_then(Value::as_str)
            {
                let req_url = reply
                    .pointer("/params/request/url")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let allowed = crate::common::network::flavour::check_network_url(
                    NetworkPolicy::PublicOnly,
                    req_url,
                )
                .await
                .is_ok();
                if allowed {
                    let _ = self
                        .send_only(
                            true,
                            "Fetch.continueRequest",
                            json!({ "requestId": req_id }),
                        )
                        .await;
                } else {
                    let _ = self
                        .send_only(
                            true,
                            "Fetch.failRequest",
                            json!({ "requestId": req_id, "errorReason": "BlockedByClient" }),
                        )
                        .await;
                }
                return Ok(None);
            }
            if expected_id.is_some_and(|id| reply.get("id").and_then(Value::as_u64) == Some(id)) {
                return Ok(Some(reply));
            }
            Ok(None)
        }

        /// Sends a command and waits for its reply. Events, and replies to anything else,
        /// are read past. `to_page` aims the command at the page instead of the browser.
        async fn request(
            &mut self,
            to_page: bool,
            method: &str,
            params: Value,
        ) -> Result<Value, CaptureError> {
            self.request_within(to_page, method, params, self.timeout_ms)
                .await
        }

        /// Like [`Self::request`], but gives the browser `timeout_ms` to reply. A browser that
        /// stays silent is a target error, so one stalled command cannot hang the capture.
        async fn request_within(
            &mut self,
            to_page: bool,
            method: &str,
            params: Value,
            timeout_ms: u64,
        ) -> Result<Value, CaptureError> {
            let id = self.send_only(to_page, method, params).await?;
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let raw = match self.read_raw_timeout(remaining).await? {
                    ReadMessage::Message(raw) => raw,
                    ReadMessage::Timeout => {
                        return Err(CaptureError::target(format!(
                            "{method} timed out after {timeout_ms} ms"
                        )));
                    }
                    ReadMessage::Eof => {
                        return Err(CaptureError::environment("the browser exited"));
                    }
                };
                let maybe_reply = self.handle_incoming(&raw, Some(id)).await?;
                let Some(reply) = maybe_reply else {
                    continue;
                };
                if let Some(error) = reply.get("error") {
                    let said = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("no reason given");
                    return Err(CaptureError::target(format!("{method} failed: {said}")));
                }
                return Ok(reply.get("result").cloned().unwrap_or(Value::Null));
            }
        }

        /// Acknowledges compositor frames promptly and stores them at the requested rate.
        async fn record_screencast_frame(&mut self, event: &Value) -> Result<(), CaptureError> {
            let params = event.get("params").unwrap_or(&Value::Null);
            if let Some(session_id) = params.get("sessionId").and_then(Value::as_u64) {
                self.send_only(
                    true,
                    "Page.screencastFrameAck",
                    json!({ "sessionId": session_id }),
                )
                .await
                .map(|_| ())?;
            }

            let arrival = Instant::now();
            let Some(recording) = self.recording.as_mut() else {
                return Ok(());
            };
            recording.raw_frames += 1;

            let timestamp = params
                .pointer("/metadata/timestamp")
                .and_then(Value::as_f64);
            let elapsed_ms = if let Some(timestamp) = timestamp {
                recording.first_arrival.get_or_insert(arrival);
                let started = *recording.browser_started.get_or_insert(timestamp);
                (timestamp - started).max(0.0) * MS_PER_SECOND
            } else {
                arrival.duration_since(recording.started).as_secs_f64() * MS_PER_SECOND
            };
            if let Some(prev_raw_ms) = recording.last_raw_ms {
                let gap = (elapsed_ms - prev_raw_ms).max(0.0);
                recording.max_raw_gap_ms =
                    Some(recording.max_raw_gap_ms.map_or(gap, |max| max.max(gap)));
            }
            recording.last_raw_ms = Some(elapsed_ms);

            #[allow(clippy::cast_precision_loss)]
            let min_interval_ms = self.frame_interval_ms as f64;
            if recording.last_kept_ms.is_some_and(|last| {
                (elapsed_ms - last) + FRAME_INTERVAL_TOLERANCE_MS < min_interval_ms
            }) {
                recording.dropped_frames += 1;
                return Ok(());
            }

            let data = params
                .get("data")
                .and_then(Value::as_str)
                .and_then(crate::backend::base64::decode)
                .filter(|bytes| !bytes.is_empty())
                .ok_or_else(|| {
                    CaptureError::target("the browser sent an empty screencast frame")
                })?;
            let path = recording
                .dir
                .join(format!("frame-{:05}.jpg", recording.frames.len()));
            Runtime::write(&path, &data).await.map_err(|error| {
                CaptureError::environment(format!(
                    "write screencast frame {}: {error}",
                    path.display()
                ))
            })?;
            recording.frames.push(Frame {
                file: path,
                ms: elapsed_ms,
            });
            recording.last_kept_ms = Some(elapsed_ms);
            Ok(())
        }

        /// Runs `expression` in the page and returns its value, optionally awaiting promises.
        async fn evaluate_raw(
            &mut self,
            expression: &str,
            await_promise: bool,
        ) -> Result<Value, CaptureError> {
            // An awaited script may legitimately run as long as the page's own settle limits.
            let timeout_ms = if await_promise {
                self.timeout_ms.saturating_add(AWAIT_PROMISE_GRACE_MS)
            } else {
                self.timeout_ms
            };
            let result = self
                .request_within(
                    true,
                    "Runtime.evaluate",
                    json!({
                        "expression": expression,
                        "returnByValue": true,
                        "awaitPromise": await_promise
                    }),
                    timeout_ms,
                )
                .await?;
            if let Some(exception) = result.get("exceptionDetails") {
                let text = exception
                    .pointer("/exception/description")
                    .or_else(|| exception.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("the script failed");
                return Err(CaptureError::target(format!(
                    "the page script failed: {text}"
                )));
            }
            Ok(result
                .pointer("/result/value")
                .cloned()
                .unwrap_or(Value::Null))
        }

        /// Runs `expression` in the page and returns its value.
        async fn evaluate(&mut self, expression: &str) -> Result<Value, CaptureError> {
            self.evaluate_raw(expression, false).await
        }

        async fn helper(&mut self, call: &str) -> Result<Value, CaptureError> {
            self.evaluate(&format!("{PAGE_HELPERS_JS}\n{call}")).await
        }

        async fn settle(&mut self) -> Result<(), CaptureError> {
            let expr =
                format!("{PAGE_HELPERS_JS}\ncdpSettle({SETTLE_STABLE_FRAMES}, {SETTLE_LIMIT_MS})");
            self.evaluate_raw(&expr, true).await?;
            if self.settle_ms > 0 {
                self.wait_ms(self.settle_ms).await?;
            }
            Ok(())
        }

        async fn target_center(&mut self, target_id: &str) -> Result<(f64, f64), CaptureError> {
            let arg = serde_json::to_string(target_id)
                .map_err(|e| CaptureError::environment(e.to_string()))?;
            let transition_wait = format!(
                "{PAGE_HELPERS_JS}\ncdpWaitForViewTransition({VIEW_TRANSITION_SETTLE_LIMIT_MS})"
            );
            self.evaluate_raw(&transition_wait, true).await?;
            let val = self.helper(&format!("cdpCenter({arg})")).await?;
            let x = val.get("x").and_then(Value::as_f64);
            let y = val.get("y").and_then(Value::as_f64);
            match (x, y) {
                (Some(x), Some(y)) => Ok((x, y)),
                _ => Err(CaptureError::target(format!(
                    "missing coordinates for {target_id}"
                ))),
            }
        }

        async fn mouse_click(&mut self, x: f64, y: f64) -> Result<(), CaptureError> {
            self.mouse_button(x, y, "left", 1, 1).await
        }

        async fn mouse_button(
            &mut self,
            x: f64,
            y: f64,
            button: &str,
            buttons: u8,
            click_count: u8,
        ) -> Result<(), CaptureError> {
            self.request(
                true,
                "Input.dispatchMouseEvent",
                json!({ "type": "mouseMoved", "x": x, "y": y }),
            )
            .await?;
            self.request(
                true,
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mousePressed",
                    "x": x,
                    "y": y,
                    "button": button,
                    "buttons": buttons,
                    "clickCount": click_count
                }),
            )
            .await?;
            self.request(
                true,
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseReleased",
                    "x": x,
                    "y": y,
                    "button": button,
                    "clickCount": click_count
                }),
            )
            .await?;
            Ok(())
        }

        async fn mouse_drag(
            &mut self,
            from: [f64; 2],
            to: [f64; 2],
            steps: Option<u32>,
        ) -> Result<(), CaptureError> {
            let count = steps.unwrap_or(DEFAULT_DRAG_STEPS).max(1);
            self.request(
                true,
                "Input.dispatchMouseEvent",
                json!({ "type": "mouseMoved", "x": from[0], "y": from[1] }),
            )
            .await?;
            self.request(
                true,
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mousePressed",
                    "x": from[0],
                    "y": from[1],
                    "button": "left",
                    "buttons": 1,
                    "clickCount": 1
                }),
            )
            .await?;
            for i in 1..=count {
                let t = f64::from(i) / f64::from(count);
                let x = from[0] + (to[0] - from[0]) * t;
                let y = from[1] + (to[1] - from[1]) * t;
                self.request(
                    true,
                    "Input.dispatchMouseEvent",
                    json!({ "type": "mouseMoved", "x": x, "y": y, "buttons": 1 }),
                )
                .await?;
            }
            self.request(
                true,
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseReleased",
                    "x": to[0],
                    "y": to[1],
                    "button": "left",
                    "clickCount": 1
                }),
            )
            .await?;
            Ok(())
        }

        async fn touch_swipe(
            &mut self,
            from: [f64; 2],
            to: [f64; 2],
            duration_ms: Option<u64>,
        ) -> Result<(), CaptureError> {
            let step_ms =
                duration_ms.unwrap_or(DEFAULT_GESTURE_DURATION_MS) / u64::from(DEFAULT_SWIPE_STEPS);
            self.request(
                true,
                "Input.dispatchTouchEvent",
                json!({
                    "type": "touchStart",
                    "touchPoints": [{ "x": from[0], "y": from[1], "id": 0 }]
                }),
            )
            .await?;
            for i in 1..=DEFAULT_SWIPE_STEPS {
                let t = f64::from(i) / f64::from(DEFAULT_SWIPE_STEPS);
                let x = from[0] + (to[0] - from[0]) * t;
                let y = from[1] + (to[1] - from[1]) * t;
                self.request(
                    true,
                    "Input.dispatchTouchEvent",
                    json!({
                        "type": "touchMove",
                        "touchPoints": [{ "x": x, "y": y, "id": 0 }]
                    }),
                )
                .await?;
                if step_ms > 0 {
                    self.wait_ms(step_ms).await?;
                }
            }
            self.request(
                true,
                "Input.dispatchTouchEvent",
                json!({ "type": "touchEnd", "touchPoints": [] }),
            )
            .await?;
            Ok(())
        }

        async fn touch_pinch(
            &mut self,
            center: [f64; 2],
            scale: f64,
            duration_ms: Option<u64>,
        ) -> Result<(), CaptureError> {
            let factor = if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            };
            let step_ms =
                duration_ms.unwrap_or(DEFAULT_GESTURE_DURATION_MS) / u64::from(DEFAULT_SWIPE_STEPS);
            let start_dx = PINCH_BASE_OFFSET_PX;
            let end_dx = PINCH_BASE_OFFSET_PX * factor;
            self.request(
                true,
                "Input.dispatchTouchEvent",
                json!({
                    "type": "touchStart",
                    "touchPoints": [
                        { "x": center[0] - start_dx, "y": center[1], "id": 0 },
                        { "x": center[0] + start_dx, "y": center[1], "id": 1 }
                    ]
                }),
            )
            .await?;
            for i in 1..=DEFAULT_SWIPE_STEPS {
                let t = f64::from(i) / f64::from(DEFAULT_SWIPE_STEPS);
                let dx = start_dx + (end_dx - start_dx) * t;
                self.request(
                    true,
                    "Input.dispatchTouchEvent",
                    json!({
                        "type": "touchMove",
                        "touchPoints": [
                            { "x": center[0] - dx, "y": center[1], "id": 0 },
                            { "x": center[0] + dx, "y": center[1], "id": 1 }
                        ]
                    }),
                )
                .await?;
                if step_ms > 0 {
                    self.wait_ms(step_ms).await?;
                }
            }
            self.request(
                true,
                "Input.dispatchTouchEvent",
                json!({ "type": "touchEnd", "touchPoints": [] }),
            )
            .await?;
            Ok(())
        }

        async fn perform_scroll(
            &mut self,
            target_id: Option<&str>,
            dx: f64,
            dy: f64,
        ) -> Result<(), CaptureError> {
            if let Some(target_id) = target_id {
                let arg = serde_json::to_string(target_id)
                    .map_err(|e| CaptureError::environment(e.to_string()))?;
                self.helper(&format!("cdpScroll({arg}, {dx}, {dy})"))
                    .await
                    .map(|_| ())
            } else {
                self.request(
                    true,
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseWheel",
                        "x": 1.0,
                        "y": 1.0,
                        "deltaX": dx,
                        "deltaY": dy
                    }),
                )
                .await
                .map(|_| ())
            }
        }

        async fn perform_scroll_to(
            &mut self,
            target_id: Option<&str>,
            coords: Option<(f64, f64)>,
        ) -> Result<(), CaptureError> {
            let arg = target_id
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| CaptureError::environment(e.to_string()))?
                .unwrap_or_else(|| "null".to_owned());
            let expr = match coords {
                Some((x, y)) => format!("cdpScrollTo({arg}, {x}, {y})"),
                None => format!("cdpScrollTo({arg}, null, null)"),
            };
            self.helper(&expr).await.map(|_| ())
        }

        async fn perform_focus(
            &mut self,
            target_id: &str,
            clear: bool,
        ) -> Result<(), CaptureError> {
            let arg = serde_json::to_string(target_id)
                .map_err(|e| CaptureError::environment(e.to_string()))?;
            self.helper(&format!("cdpFocus({arg}, {clear})"))
                .await
                .map(|_| ())
        }

        async fn perform_press_key(
            &mut self,
            key: &str,
            modifiers: &[String],
        ) -> Result<(), CaptureError> {
            let mods = Self::modifier_mask(modifiers);
            let press = KeyPress::parse(key, mods & SHIFT != 0)
                .ok_or_else(|| CaptureError::target(format!("`{key}` is not a key")))?;
            self.request(true, "Input.dispatchKeyEvent", press.down(mods))
                .await?;
            self.request(true, "Input.dispatchKeyEvent", press.up(mods))
                .await?;
            Ok(())
        }

        fn modifier_mask(modifiers: &[String]) -> u32 {
            let mut mask = 0_u32;
            for m in modifiers {
                match m.to_ascii_lowercase().as_str() {
                    "alt" => mask |= 1,
                    "control" | "ctrl" => mask |= 2,
                    "meta" | "command" | "cmd" => mask |= 4,
                    "shift" => mask |= 8,
                    _ => {}
                }
            }
            mask
        }

        async fn save_screenshot(
            &mut self,
            id: &str,
            full_page: bool,
        ) -> Result<Checkpoint, CaptureError> {
            let shot_start = Instant::now();
            let png = self.artifacts.png(id)?;
            let params = if full_page {
                json!({ "format": "png", "captureBeyondViewport": true })
            } else {
                json!({ "format": "png" })
            };
            let shot = self.request(true, "Page.captureScreenshot", params).await?;
            let data = shot
                .get("data")
                .and_then(Value::as_str)
                .and_then(crate::backend::base64::decode)
                .filter(|bytes| !bytes.is_empty())
                .ok_or_else(|| CaptureError::target("the browser sent no screenshot"))?;
            Runtime::write(&png, &data)
                .await
                .map_err(|e| CaptureError::environment(format!("write {}: {e}", png.display())))?;
            let shot_done = Instant::now();
            let screenshot_ms =
                u64::try_from(shot_done.duration_since(shot_start).as_millis()).unwrap_or(u64::MAX);
            let (snapshot, tree_ms, tree_skew_ms) = if self.tree {
                let tree_start = Instant::now();
                let snap = self.page_tree().await?;
                let tree_done = Instant::now();
                self.effective_environment.viewport = snap.viewport;
                self.effective_environment.scale = snap.effective_scale();
                let elapsed = u64::try_from(tree_done.duration_since(tree_start).as_millis())
                    .unwrap_or(u64::MAX);
                let skew = u64::try_from(tree_done.duration_since(shot_done).as_millis())
                    .unwrap_or(u64::MAX);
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

        /// Looks at the page until `condition`, a script that answers true, holds.
        async fn until(&mut self, condition: &str, what: &str) -> Result<(), CaptureError> {
            let expression = format!("{PAGE_HELPERS_JS}\n{condition}");
            let deadline = Instant::now() + Duration::from_millis(self.timeout_ms);
            loop {
                if self.evaluate(&expression).await? == Value::Bool(true) {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(CaptureError::target(format!(
                        "timed out after {} ms waiting for {what}",
                        self.timeout_ms
                    )));
                }
                // While recording, this reads the browser too, so frames are acknowledged as
                // they arrive instead of once per poll.
                self.wait_ms(POLL_MS).await?;
            }
        }

        /// Attaches to a page, shows it as `environment` says, and loads `url` into it.
        async fn open(&mut self, url: &str, environment: &Environment) -> Result<(), CaptureError> {
            let startup = self.startup_timeout_ms;
            if let Ok(version) = self
                .request_within(false, "Browser.getVersion", json!({}), startup)
                .await
                && let Some(product) = version.get("product").and_then(Value::as_str)
            {
                let (renderer, renderer_version) = match product.split_once('/') {
                    Some((name, ver)) => (name.to_owned(), Some(ver.to_owned())),
                    None => (product.to_owned(), None),
                };
                self.effective_environment.renderer = Some(renderer);
                self.effective_environment.renderer_version = renderer_version;
            }
            let created = self
                .request_within(
                    false,
                    "Target.createTarget",
                    json!({ "url": "about:blank" }),
                    startup,
                )
                .await?;
            let target = Self::text(&created, "targetId")?;
            let attached = self
                .request_within(
                    false,
                    "Target.attachToTarget",
                    json!({ "targetId": target, "flatten": true }),
                    startup,
                )
                .await?;
            self.session_id = Self::text(&attached, "sessionId")?;
            self.apply_environment(environment).await?;
            if self.network_policy == NetworkPolicy::PublicOnly {
                self.request(
                    true,
                    "Fetch.enable",
                    json!({ "patterns": [{ "urlPattern": "*" }] }),
                )
                .await?;
            }
            let navigated = self
                .request_within(true, "Page.navigate", json!({ "url": url }), startup)
                .await?;
            if let Some(why) = navigated.get("errorText").and_then(Value::as_str) {
                return Err(CaptureError::target(format!("{url} did not load: {why}")));
            }
            self.until("cdpLoaded()", "the page to load").await?;
            let _ = self.request(true, "Page.bringToFront", json!({})).await;
            let _ = self
                .request(
                    true,
                    "Emulation.setFocusEmulationEnabled",
                    json!({ "enabled": true }),
                )
                .await;
            Runtime::sleep(environment.warmup_ms).await;
            Ok(())
        }

        async fn apply_environment(
            &mut self,
            environment: &Environment,
        ) -> Result<(), CaptureError> {
            let [width, height] = environment.viewport;
            self.request(
                true,
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": width,
                    "height": height,
                    "deviceScaleFactor": environment.scale,
                    "mobile": false,
                }),
            )
            .await?;
            let mut features = Vec::new();
            if let Some(scheme) = environment.color_scheme {
                let value = match scheme {
                    ColorScheme::Light => "light",
                    ColorScheme::Dark => "dark",
                };
                features.push(json!({ "name": "prefers-color-scheme", "value": value }));
            }
            if environment.reduced_motion {
                features.push(json!({ "name": "prefers-reduced-motion", "value": "reduce" }));
            }
            if !features.is_empty() {
                self.request(
                    true,
                    "Emulation.setEmulatedMedia",
                    json!({ "features": features }),
                )
                .await?;
            }
            if let Some(locale) = &environment.locale {
                // Some browsers refuse the override; a page without it still loads.
                let _ = self
                    .request(
                        true,
                        "Emulation.setLocaleOverride",
                        json!({ "locale": locale }),
                    )
                    .await;
            }
            if let Some(timezone) = &environment.timezone {
                self.request(
                    true,
                    "Emulation.setTimezoneOverride",
                    json!({ "timezoneId": timezone }),
                )
                .await?;
            }
            if let Some(zoom) = environment.zoom {
                if !zoom.is_finite() || zoom <= 0.0 {
                    return Err(CaptureError::environment(format!(
                        "environment zoom must be finite and > 0, got {zoom}"
                    )));
                }
                self.request(
                    true,
                    "Emulation.setPageScaleFactor",
                    json!({ "pageScaleFactor": zoom }),
                )
                .await?;
            }
            Ok(())
        }

        fn text(value: &Value, key: &str) -> Result<String, CaptureError> {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| CaptureError::environment(format!("the browser sent no {key}")))
        }

        /// The tree of the page as it is now.
        async fn page_tree(&mut self) -> Result<UiSnapshot, CaptureError> {
            let value = self
                .evaluate(&format!("{DOM_SNAPSHOT_JS}\ndomSnapshot()"))
                .await?;
            let tree: UiSnapshot = serde_json::from_value(value)
                .map_err(|e| CaptureError::target(format!("the page's tree is malformed: {e}")))?;
            Ok(DomTree::finish(tree))
        }

        /// Waits while servicing CDP so screencast frames are acknowledged immediately on arrival.
        async fn wait_ms(&mut self, ms: u64) -> Result<(), CaptureError> {
            if self.recording.is_none() {
                Runtime::sleep(ms).await;
                return Ok(());
            }
            let deadline = Instant::now() + Duration::from_millis(ms);
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let remaining = deadline.saturating_duration_since(now);
                match self.read_raw_timeout(remaining).await? {
                    ReadMessage::Message(raw) => {
                        let _ = self.handle_incoming(&raw, None).await?;
                    }
                    // The deadline has passed; the loop ends.
                    ReadMessage::Timeout => {}
                    ReadMessage::Eof => {
                        return Err(CaptureError::environment("the browser exited"));
                    }
                }
            }
            Ok(())
        }

        /// Encodes `frames` into `mp4`, holding each until the next was taken and the last
        /// until the recording stopped at `end_ms`.
        async fn encode(
            frames: &[Frame],
            end_ms: f64,
            mp4: &Path,
            list: &Path,
        ) -> Result<(), CaptureError> {
            Runtime::write(list, Encoder::frame_list(frames, Some(end_ms)).as_bytes())
                .await
                .map_err(|e| CaptureError::environment(format!("write the frame list: {e}")))?;
            let output = Runtime::output(Encoder::command(list, mp4))
                .await
                .map_err(|e| CaptureError::environment(format!("run ffmpeg: {e}")))?;
            if output.status.success() {
                Ok(())
            } else {
                Err(CaptureError::environment(Encoder::failure_message(&output)))
            }
        }
    }

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl CaptureSession for CdpSession {
        async fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
            match action {
                UiAction::WaitMs { ms } => {
                    return self.wait_ms(*ms).await;
                }
                UiAction::Click { target_id } => {
                    let (x, y) = self.target_center(target_id).await?;
                    self.mouse_click(x, y).await?;
                }
                UiAction::ClickAt { x, y } => {
                    self.mouse_click(*x, *y).await?;
                }
                UiAction::Hover { target_id } => {
                    let (x, y) = self.target_center(target_id).await?;
                    self.request(
                        true,
                        "Input.dispatchMouseEvent",
                        json!({ "type": "mouseMoved", "x": x, "y": y }),
                    )
                    .await?;
                }
                UiAction::Focus { target_id } => {
                    self.perform_focus(target_id, false).await?;
                }
                UiAction::TypeText { target_id, text } => {
                    self.perform_focus(target_id, true).await?;
                    self.request(true, "Input.insertText", json!({ "text": text }))
                        .await?;
                }
                UiAction::PressKey { key, modifiers } => {
                    self.perform_press_key(key, modifiers).await?;
                }
                UiAction::Scroll { target_id, dx, dy } => {
                    self.perform_scroll(target_id.as_deref(), *dx, *dy).await?;
                }
                UiAction::ScrollIntoView { target_id } => {
                    let arg = serde_json::to_string(target_id)
                        .map_err(|e| CaptureError::environment(e.to_string()))?;
                    self.helper(&format!("cdpScrollIntoView({arg})")).await?;
                }
                UiAction::ScrollTo { target_id, x, y } => {
                    self.perform_scroll_to(target_id.as_deref(), Some((*x, *y)))
                        .await?;
                }
                UiAction::ScrollToEnd { target_id } => {
                    self.perform_scroll_to(target_id.as_deref(), None).await?;
                }
                UiAction::DoubleClick { target_id } => {
                    let (x, y) = self.target_center(target_id).await?;
                    self.mouse_button(x, y, "left", 1, 1).await?;
                    self.mouse_button(x, y, "left", 1, 2).await?;
                }
                UiAction::RightClick { target_id } => {
                    let (x, y) = self.target_center(target_id).await?;
                    self.mouse_button(x, y, "right", 2, 1).await?;
                }
                UiAction::Drag { from, to, steps } => {
                    self.mouse_drag(*from, *to, *steps).await?;
                }
                UiAction::Swipe {
                    from,
                    to,
                    duration_ms,
                } => {
                    self.touch_swipe(*from, *to, *duration_ms).await?;
                }
                UiAction::Pinch {
                    center,
                    scale,
                    duration_ms,
                } => {
                    self.touch_pinch(*center, *scale, *duration_ms).await?;
                }
            }
            self.settle().await?;
            Ok(())
        }

        async fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
            match condition {
                WaitCondition::Delay { ms } => self.wait_ms(*ms).await,
                WaitCondition::Visible { target_id } => {
                    let target = serde_json::to_string(target_id)
                        .map_err(|e| CaptureError::environment(e.to_string()))?;
                    self.until(
                        &format!("cdpVisible({target})"),
                        &format!("{target_id} to show"),
                    )
                    .await
                }
                WaitCondition::Text { text } => {
                    let wanted = serde_json::to_string(text)
                        .map_err(|e| CaptureError::environment(e.to_string()))?;
                    self.until(
                        &format!("cdpHasText({wanted})"),
                        &format!("the text {text}"),
                    )
                    .await
                }
            }
        }

        async fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
            self.save_screenshot(id, false).await
        }

        async fn screenshot_full_page(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
            self.save_screenshot(id, true).await
        }

        async fn start_recording(&mut self) -> Result<(), CaptureError> {
            crate::ffmpeg::require()?;
            let dir = self.artifacts.file(FRAMES_DIR);
            let _ = Runtime::remove_dir_all(&dir).await;
            Runtime::create_dir_all(&dir)
                .await
                .map_err(|e| CaptureError::environment(format!("create {}: {e}", dir.display())))?;
            self.recording = Some(Recording {
                dir,
                started: Instant::now(),
                browser_started: None,
                first_arrival: None,
                last_kept_ms: None,
                last_raw_ms: None,
                max_raw_gap_ms: None,
                raw_frames: 0,
                dropped_frames: 0,
                frames: Vec::new(),
            });
            if let Err(error) = self
                .request(
                    true,
                    "Page.startScreencast",
                    json!({
                        "format": "jpeg",
                        "quality": 90,
                        "everyNthFrame": 1,
                    }),
                )
                .await
            {
                self.recording = None;
                return Err(error);
            }
            Ok(())
        }

        async fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
            if self.recording.is_none() {
                return Err(CaptureError::environment("no recording is running"));
            }
            self.request(true, "Page.stopScreencast", json!({})).await?;
            let rec = self
                .recording
                .take()
                .ok_or_else(|| CaptureError::environment("no recording is running"))?;
            let mp4 = self.artifacts.mp4(id)?;
            if rec.frames.is_empty() {
                let _ = Runtime::remove_dir_all(&rec.dir).await;
                return Err(CaptureError::target(NO_FRAMES));
            }
            let duration_ms = rec.started.elapsed().as_secs_f64() * MS_PER_SECOND;
            // Frame times count from the first frame, so the clip ends that long after it.
            let end_ms = rec.first_arrival.map_or(duration_ms, |first| {
                first.elapsed().as_secs_f64() * MS_PER_SECOND
            });
            let list = rec.dir.join(FRAME_LIST);
            let encoded = Self::encode(&rec.frames, end_ms, &mp4, &list).await;
            let _ = Runtime::remove_dir_all(&rec.dir).await;
            encoded?;
            #[allow(clippy::cast_precision_loss)]
            let encoded_frames = rec.frames.len();
            #[allow(clippy::cast_precision_loss)]
            let effective_fps = if duration_ms > 0.0 {
                encoded_frames as f64 / (duration_ms / MS_PER_SECOND)
            } else {
                0.0
            };
            #[allow(clippy::cast_precision_loss)]
            let requested_fps = Some(MS_PER_SECOND / self.frame_interval_ms as f64);
            Ok(Clip {
                id: id.to_owned(),
                mp4,
                telemetry: Some(ClipTelemetry {
                    raw_frames: rec.raw_frames,
                    dropped_frames: rec.dropped_frames,
                    encoded_frames,
                    duration_ms,
                    effective_fps,
                    requested_fps,
                    max_raw_gap_ms: rec.max_raw_gap_ms,
                }),
            })
        }

        fn effective_environment(&self) -> Option<EffectiveEnvironment> {
            Some(self.effective_environment.clone())
        }

        async fn finish(mut self: Box<Self>) -> Result<(), CaptureError> {
            // The browser may be gone before it answers; there is nothing to do about that.
            let _ = self.request(false, "Browser.close", json!({})).await;
            self.child.kill().await;
            for attempt in 0..PROFILE_REMOVE_ATTEMPTS {
                if attempt > 0 {
                    Runtime::sleep(PROFILE_REMOVE_RETRY_MS).await;
                }
                let _ = Runtime::remove_dir_all(&self.profile).await;
                if !Runtime::exists(&self.profile).await {
                    break;
                }
            }
            Ok(())
        }
    }
}

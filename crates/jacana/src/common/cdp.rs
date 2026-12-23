//! The Chromium backend's protocol.
//!
//! On Unix it speaks the Chrome `DevTools` Protocol to one headless browser over a pair of
//! pipes: JSON messages, each ended by a NUL byte. Elsewhere it launches the browser with
//! `--remote-debugging-port=0` and speaks the protocol over a local `WebSocket`.

use crate::backend::CdpBackend;
use crate::backend::cdp::{
    BROWSER_CANDIDATES, PREFERENCES_FILE, PROXIED_PREFERENCES, browser_paths,
};
use crate::common::gate::{Gate, explain};
use crate::common::keys::{self, KeyPress, SHIFT};
use crate::common::network::check_network_url;
use crate::common::runtime::{Child, ReadMessage, Runtime};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::web_session::{
    Browser, Limits, Mouse, MouseButton, Point, Profile, Recording, WebSession, between, decode,
};
#[cfg(not(unix))]
use crate::common::ws::{Endpoint, WsClient};
use crate::session::{
    Capabilities, Capability, CaptureError, ColorScheme, EffectiveEnvironment, Environment, Target,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The byte that ends every message on the protocol's pipes.
#[cfg(unix)]
const MESSAGE_END: u8 = 0;
/// Folder, inside the output directory, that holds the browser's profile for a session.
const PROFILE_DIR: &str = ".chromium-profile";
/// The error of a navigation that the browser gave up, and how often one is asked for.
const ABORTED: &str = "net::ERR_ABORTED";
const NAVIGATE_ATTEMPTS: u32 = 3;
/// What the browser says of a script whose page is no longer there.
const PAGE_GONE: [&str; 2] = [
    "Inspected target navigated or closed",
    "Execution context was destroyed",
];
/// Events a finger's path is made of.
const TOUCH_STEPS: u32 = 8;

impl CdpBackend {
    /// Every Chromium-family browser found: the one `JACANA_CHROMIUM_BIN` or `CHROME_BIN` names,
    /// the ones on `PATH`, and the ones where their installers leave them.
    pub(crate) fn installed() -> Vec<PathBuf> {
        let on_path = BROWSER_CANDIDATES.iter().filter_map(Runtime::find_program);
        let mut found: Vec<PathBuf> = Self::env_browser_bin()
            .into_iter()
            .chain(on_path)
            .chain(browser_paths())
            .filter(|path| Runtime::is_file(path))
            .collect();
        found.dedup();
        found
    }

    /// The first Chromium-family browser found: the one `JACANA_CHROMIUM_BIN` or `CHROME_BIN`
    /// names, one on `PATH`, or one where its installer leaves it.
    #[must_use]
    pub fn discover() -> Option<Self> {
        Self::installed().into_iter().next().map(Self::new)
    }
}

impl CdpBackend {
    /// What a session can do on this machine, which may have no `ffmpeg` for clips.
    pub(crate) fn supported() -> Capabilities {
        Capabilities::of(&[
            Capability::Actions,
            Capability::Touch,
            Capability::Waits,
            Capability::UiTree,
            Capability::Marks,
            Capability::ColorScheme,
            Capability::Scale,
            Capability::FullPage,
        ])
        .with_clips()
    }
}

impl CaptureBackend for CdpBackend {
    fn id(&self) -> &'static str {
        "web-chromium-cdp"
    }

    fn capabilities(&self) -> Capabilities {
        Self::supported()
    }

    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let url = target.as_url()?;
        check_network_url(environment.network_policy, url)?;
        let gate = Gate::of(environment.network_policy)?;
        self.open(url, environment, out, gate)
    }
}

impl CdpBackend {
    /// Writes what the profile in `profile` sets.
    fn prepare(profile: &Path) -> std::io::Result<()> {
        let preferences = profile.join(PREFERENCES_FILE);
        if let Some(dir) = preferences.parent() {
            Runtime::create_dir_all(dir)?;
        }
        Runtime::write(&preferences, PROXIED_PREFERENCES.as_bytes())
    }

    /// Starts a session whose browser reaches everything through `gate`, if there is one.
    pub(crate) fn open(
        &self,
        url: &str,
        environment: &Environment,
        out: &Path,
        gate: Option<Gate>,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let proxy = gate.as_ref().map(Gate::address);
        let limits = Limits::of(environment);
        let profile = Profile::create(out, PROFILE_DIR)?;
        if gate.is_some() {
            Self::prepare(profile.path()).map_err(|e| {
                CaptureError::environment(format!("write the browser's profile: {e}"))
            })?;
        }
        #[cfg_attr(unix, expect(unused_mut, reason = "only the `WebSocket` needs it"))]
        let mut child =
            Runtime::spawn(self.launch(environment, profile.path(), proxy)).map_err(|e| {
                CaptureError::environment(format!("run {}: {e}", self.browser_bin.display()))
            })?;
        #[cfg(unix)]
        if !child.has_pipes() {
            return Err(CaptureError::environment(
                "the browser has no protocol pipes",
            ));
        }
        let mut browser = Cdp {
            #[cfg(not(unix))]
            ws: WsClient::reach(
                Endpoint::DevTools,
                &mut child,
                profile.path(),
                limits.startup_ms,
            )?,
            child,
            session_id: String::new(),
            next_id: 0,
            limits,
            recording: None,
            _profile: profile,
            gate,
        };
        let mut effective = EffectiveEnvironment {
            backend: self.id().to_owned(),
            renderer: None,
            renderer_version: None,
            platform: std::env::consts::OS.to_owned(),
            viewport: environment.viewport,
            scale: environment.scale,
        };
        browser.attach(environment, &mut effective)?;
        WebSession::open(browser, url, environment, effective, out)
    }
}

/// A headless browser and the page it shows, driven over the Chrome `DevTools` Protocol.
struct Cdp {
    child: Child,
    #[cfg(not(unix))]
    ws: WsClient,
    /// The page's session on the protocol, once it is attached.
    session_id: String,
    /// The id of the last command sent.
    next_id: u64,
    limits: Limits,
    recording: Option<Recording>,
    /// Removed once the browser is gone.
    _profile: Profile,
    gate: Option<Gate>,
}

impl Cdp {
    fn send_raw(&mut self, mut bytes: Vec<u8>) -> Result<(), CaptureError> {
        #[cfg(unix)]
        {
            bytes.push(MESSAGE_END);
            self.child
                .write(&bytes)
                .map_err(|e| CaptureError::environment(format!("write to the browser: {e}")))
        }
        #[cfg(not(unix))]
        {
            let _ = &mut bytes;
            self.ws
                .send_text(&bytes)
                .map_err(|e| CaptureError::environment(format!("write to the browser: {e}")))
        }
    }

    fn read_raw_timeout(&mut self, timeout: Duration) -> Result<ReadMessage, CaptureError> {
        #[cfg(unix)]
        {
            self.child
                .read_message_timeout(MESSAGE_END, timeout)
                .map_err(|e| CaptureError::environment(format!("read from the browser: {e}")))
        }
        #[cfg(not(unix))]
        {
            self.ws
                .read_message_timeout(timeout)
                .map_err(|e| CaptureError::environment(format!("read from the browser: {e}")))
        }
    }

    /// Sends a CDP command without waiting for its reply, returning its assigned id.
    fn send_only(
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
        self.send_raw(bytes)?;
        Ok(id)
    }

    /// Processes one raw CDP message, dispatching async events and returning the JSON reply
    /// when its `id` matches `expected_id`.
    fn handle_incoming(
        &mut self,
        raw: &[u8],
        expected_id: Option<u64>,
    ) -> Result<Option<Value>, CaptureError> {
        let reply: Value = serde_json::from_slice(raw)
            .map_err(|e| CaptureError::environment(format!("read from the browser: {e}")))?;
        if reply.get("method").and_then(Value::as_str) == Some("Page.screencastFrame") {
            self.record_screencast_frame(&reply)?;
            return Ok(None);
        }
        if expected_id.is_some_and(|id| reply.get("id").and_then(Value::as_u64) == Some(id)) {
            return Ok(Some(reply));
        }
        Ok(None)
    }

    /// Sends a command and waits for its reply. Events, and replies to anything else,
    /// are read past. `to_page` aims the command at the page instead of the browser.
    fn request(
        &mut self,
        to_page: bool,
        method: &str,
        params: Value,
    ) -> Result<Value, CaptureError> {
        self.request_within(to_page, method, params, self.limits.step_ms)
    }

    /// Like [`Self::request`], but gives the browser `timeout_ms` to reply. A browser that
    /// stays silent is a target error, so one stalled command cannot hang the capture.
    fn request_within(
        &mut self,
        to_page: bool,
        method: &str,
        params: Value,
        timeout_ms: u64,
    ) -> Result<Value, CaptureError> {
        let id = self.send_only(to_page, method, params)?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let raw = match self.read_raw_timeout(remaining)? {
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
            let maybe_reply = self.handle_incoming(&raw, Some(id))?;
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

    /// Acknowledges compositor frames promptly and records them.
    fn record_screencast_frame(&mut self, event: &Value) -> Result<(), CaptureError> {
        let params = event.get("params").unwrap_or(&Value::Null);
        if let Some(session_id) = params.get("sessionId").and_then(Value::as_u64) {
            self.send_only(
                true,
                "Page.screencastFrameAck",
                json!({ "sessionId": session_id }),
            )?;
        }
        let Some(recording) = self.recording.as_mut() else {
            return Ok(());
        };
        recording.add(
            params
                .pointer("/metadata/timestamp")
                .and_then(Value::as_f64),
            params.get("data").and_then(Value::as_str),
        )
    }

    fn mouse_event(&mut self, params: Value) -> Result<(), CaptureError> {
        self.request(true, "Input.dispatchMouseEvent", params)
            .map(|_| ())
    }

    fn touch_event(&mut self, kind: &str, fingers: &[Point]) -> Result<(), CaptureError> {
        let points: Vec<_> = fingers
            .iter()
            .enumerate()
            .map(|(id, [x, y])| json!({ "x": x, "y": y, "id": id }))
            .collect();
        self.request(
            true,
            "Input.dispatchTouchEvent",
            json!({ "type": kind, "touchPoints": points }),
        )
        .map(|_| ())
    }

    fn modifier_mask(modifiers: &[String]) -> Result<u32, CaptureError> {
        let bits = keys::modifiers(modifiers)?
            .into_iter()
            .map(|name| match name {
                "Alt" => 1,
                "Control" => 2,
                "Meta" => 4,
                _ => SHIFT,
            });
        Ok(bits.fold(0, |mask, bit| mask | bit))
    }

    /// Attaches to a new page and shows it as `environment` says.
    fn attach(
        &mut self,
        environment: &Environment,
        effective: &mut EffectiveEnvironment,
    ) -> Result<(), CaptureError> {
        let startup = self.limits.startup_ms;
        if let Ok(version) = self.request_within(false, "Browser.getVersion", json!({}), startup)
            && let Some(product) = version.get("product").and_then(Value::as_str)
        {
            let (renderer, renderer_version) = match product.split_once('/') {
                Some((name, ver)) => (name.to_owned(), Some(ver.to_owned())),
                None => (product.to_owned(), None),
            };
            effective.renderer = Some(renderer);
            effective.renderer_version = renderer_version;
        }
        let created = self.request_within(
            false,
            "Target.createTarget",
            json!({ "url": "about:blank" }),
            startup,
        )?;
        let target = Self::text(&created, "targetId")?;
        let attached = self.request_within(
            false,
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
            startup,
        )?;
        self.session_id = Self::text(&attached, "sessionId")?;
        self.apply_environment(environment)?;
        let _ = self.request(
            true,
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        );
        Ok(())
    }

    fn apply_environment(&mut self, environment: &Environment) -> Result<(), CaptureError> {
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
        )?;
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
            )?;
        }
        if let Some(locale) = &environment.locale {
            // Some browsers refuse the override; a page without it still loads.
            let _ = self.request(
                true,
                "Emulation.setLocaleOverride",
                json!({ "locale": locale }),
            );
        }
        if let Some(timezone) = &environment.timezone {
            self.request(
                true,
                "Emulation.setTimezoneOverride",
                json!({ "timezoneId": timezone }),
            )?;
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
            )?;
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
}

impl Browser for Cdp {
    fn navigate(&mut self, url: &str, timeout_ms: u64) -> Result<(), CaptureError> {
        let mut attempts = 0;
        loop {
            attempts += 1;
            let navigated =
                self.request_within(true, "Page.navigate", json!({ "url": url }), timeout_ms)?;
            let Some(why) = navigated.get("errorText").and_then(Value::as_str) else {
                break;
            };
            // Chrome on Windows sometimes drops a new page's first request before sending it,
            // seen with several browsers starting at once.
            let download = navigated.get("isDownload").and_then(Value::as_bool);
            if why == ABORTED && download != Some(true) && attempts < NAVIGATE_ATTEMPTS {
                continue;
            }
            let error = CaptureError::target(format!("{url} did not load: {why}"));
            return Err(explain(self.gate.as_ref(), error));
        }
        let _ = self.request(true, "Page.bringToFront", json!({}));
        Ok(())
    }

    fn evaluate(&mut self, expression: &str, timeout_ms: u64) -> Result<Value, CaptureError> {
        let params = json!({
            "expression": expression,
            "returnByValue": true,
            "awaitPromise": true
        });
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let result = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let left_ms = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
            match self.request_within(true, "Runtime.evaluate", params.clone(), left_ms) {
                // The script waited for a page that another one replaced; it asks the new one.
                Err(error)
                    if left_ms > 0 && PAGE_GONE.iter().any(|g| error.message.contains(g)) => {}
                result => break result?,
            }
        };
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

    fn wait_ms(&mut self, ms: u64) -> Result<(), CaptureError> {
        let deadline = Instant::now() + Duration::from_millis(ms);
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            match self.read_raw_timeout(remaining)? {
                ReadMessage::Message(raw) => {
                    let _ = self.handle_incoming(&raw, None)?;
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

    fn mouse(&mut self, events: &[Mouse]) -> Result<(), CaptureError> {
        let [mut x, mut y] = [0.0, 0.0];
        let mut held = 0;
        let mut clicks = 0;
        for event in events {
            match *event {
                Mouse::Move(to) => {
                    [x, y] = to;
                    self.mouse_event(
                        json!({ "type": "mouseMoved", "x": x, "y": y, "buttons": held }),
                    )?;
                }
                Mouse::Down(button) | Mouse::Up(button) => {
                    let (name, bit) = match button {
                        MouseButton::Left => ("left", 1),
                        MouseButton::Right => ("right", 2),
                    };
                    let kind = if matches!(event, Mouse::Down(_)) {
                        held = bit;
                        clicks += 1;
                        "mousePressed"
                    } else {
                        held = 0;
                        "mouseReleased"
                    };
                    self.mouse_event(json!({
                        "type": kind,
                        "x": x,
                        "y": y,
                        "button": name,
                        "buttons": held,
                        "clickCount": clicks
                    }))?;
                }
            }
        }
        Ok(())
    }

    fn touch(&mut self, paths: &[[Point; 2]], duration_ms: u64) -> Result<(), CaptureError> {
        let at = |part: f64| -> Vec<Point> {
            let along = |[from, to]: &[Point; 2]| between(*from, *to, part);
            paths.iter().map(along).collect()
        };
        self.touch_event("touchStart", &at(0.0))?;
        for step in 1..=TOUCH_STEPS {
            self.touch_event("touchMove", &at(f64::from(step) / f64::from(TOUCH_STEPS)))?;
            self.wait_ms(duration_ms / u64::from(TOUCH_STEPS))?;
        }
        self.touch_event("touchEnd", &[])
    }

    fn wheel(&mut self, dx: f64, dy: f64) -> Result<(), CaptureError> {
        self.mouse_event(
            json!({ "type": "mouseWheel", "x": 1.0, "y": 1.0, "deltaX": dx, "deltaY": dy }),
        )
    }

    fn type_text(&mut self, text: &str) -> Result<(), CaptureError> {
        self.request(true, "Input.insertText", json!({ "text": text }))
            .map(|_| ())
    }

    fn press_key(&mut self, key: &str, modifiers: &[String]) -> Result<(), CaptureError> {
        let held = Self::modifier_mask(modifiers)?;
        let press = KeyPress::parse(key, held & SHIFT != 0)
            .ok_or_else(|| CaptureError::target(format!("`{key}` is not a key")))?;
        self.request(true, "Input.dispatchKeyEvent", press.down(held))?;
        self.request(true, "Input.dispatchKeyEvent", press.up(held))?;
        Ok(())
    }

    fn png(&mut self, full_page: bool) -> Result<Vec<u8>, CaptureError> {
        let shot = self.request(
            true,
            "Page.captureScreenshot",
            json!({ "format": "png", "captureBeyondViewport": full_page }),
        )?;
        decode(shot.get("data").and_then(Value::as_str))
            .ok_or_else(|| CaptureError::target("the browser sent no screenshot"))
    }

    fn record(&mut self, recording: Recording) -> Result<(), CaptureError> {
        self.recording = Some(recording);
        let started = self.request(
            true,
            "Page.startScreencast",
            json!({ "format": "jpeg", "quality": 90, "everyNthFrame": 1 }),
        );
        if started.is_err() {
            self.recording = None;
        }
        started.map(|_| ())
    }

    fn stop_recording(&mut self) -> Result<Option<Recording>, CaptureError> {
        if self.recording.is_some() {
            self.request(true, "Page.stopScreencast", json!({}))?;
        }
        Ok(self.recording.take())
    }
}

impl Drop for Cdp {
    fn drop(&mut self) {
        // The browser may be gone before it answers; there is nothing to do about that.
        let _ = self.request(false, "Browser.close", json!({}));
        self.child.kill();
    }
}

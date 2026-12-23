//! The Firefox backend's protocol: `WebDriver` `BiDi`, JSON messages over a local `WebSocket`.

use crate::backend::FirefoxBackend;
use crate::backend::firefox::{
    FIREFOX_CANDIDATES, FIREFOX_PATHS, PREFERENCES_FILE, STYLES, STYLES_FILE,
};
use crate::common::gate::{Gate, explain};
use crate::common::keys;
use crate::common::network::check_network_url;
use crate::common::runtime::{Child, ReadMessage, Runtime};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::web_session::{
    Browser, Limits, Mouse, MouseButton, Point, Profile, Recording, WebSession, decode,
};
use crate::common::ws::{Endpoint, WsClient};
use crate::session::{
    Capabilities, Capability, CaptureError, EffectiveEnvironment, Environment, Target,
};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Folder, inside the output directory, that holds the browser's profile for a session.
const PROFILE_DIR: &str = ".firefox-profile";
const EVALUATE: &str = "script.evaluate";
/// The event of a page that takes the place of another.
const PAGE_EVENT: &str = "browsingContext.navigationCommitted";
/// The event of a page that was asked for, and the ones after which none is on its way.
const LOADING_EVENT: &str = "browsingContext.navigationStarted";
const NOT_LOADING_EVENTS: [&str; 3] = [
    "browsingContext.navigationFailed",
    "browsingContext.fragmentNavigated",
    "browsingContext.downloadWillBegin",
];

impl FirefoxBackend {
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

    /// Writes what the profile in `profile` sets.
    fn prepare(
        environment: &Environment,
        profile: &Path,
        proxy: Option<SocketAddr>,
    ) -> std::io::Result<()> {
        let styles = profile.join(STYLES_FILE);
        if let Some(dir) = styles.parent() {
            Runtime::create_dir_all(dir)?;
        }
        Runtime::write(&styles, STYLES.as_bytes())?;
        let preferences = Self::preferences(environment, proxy);
        Runtime::write(&profile.join(PREFERENCES_FILE), preferences.as_bytes())
    }

    /// Every Firefox found: the one `JACANA_FIREFOX_BIN` names, the ones on `PATH`, and the
    /// ones where its installers leave it.
    pub(crate) fn installed() -> Vec<PathBuf> {
        let on_path = FIREFOX_CANDIDATES.iter().filter_map(Runtime::find_program);
        let mut found: Vec<PathBuf> = Self::env_browser_bin()
            .into_iter()
            .chain(on_path)
            .chain(FIREFOX_PATHS.map(PathBuf::from))
            .filter(|path| Runtime::is_file(path))
            .collect();
        found.dedup();
        found
    }

    /// The first Firefox found: the one `JACANA_FIREFOX_BIN` names, one on `PATH`, or one where
    /// its installers leave it.
    #[must_use]
    pub fn discover() -> Option<Self> {
        Self::installed().into_iter().next().map(Self::new)
    }
}

impl CaptureBackend for FirefoxBackend {
    fn id(&self) -> &'static str {
        "web-firefox"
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

impl FirefoxBackend {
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
        Self::prepare(environment, profile.path(), proxy)
            .map_err(|e| CaptureError::environment(format!("write the browser's profile: {e}")))?;
        let mut child = Runtime::spawn(self.launch(profile.path())).map_err(|e| {
            CaptureError::environment(format!("run {}: {e}", self.browser_bin.display()))
        })?;
        let ws = WsClient::reach(
            Endpoint::Bidi,
            &mut child,
            profile.path(),
            limits.startup_ms,
        )?;
        let mut browser = Bidi {
            child,
            ws,
            context: String::new(),
            next_id: 0,
            loading: false,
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

/// A recording. The protocol has no stream of frames, so it is made of screenshots.
struct Film {
    recording: Recording,
    started: Instant,
    /// When the next screenshot is due.
    next: Instant,
    /// The screenshot that was asked for: its command and when.
    asked: Option<(u64, Instant)>,
}

/// Why [`Bidi::serve`] came back.
enum Served {
    Reply(Value),
    /// Another page took the place of the one that was there.
    NewPage,
    Deadline,
}

/// A headless Firefox and the page it shows.
struct Bidi {
    child: Child,
    ws: WsClient,
    /// The page's browsing context, once it is known.
    context: String,
    /// The id of the last command sent.
    next_id: u64,
    /// Whether another page was asked for and has not taken this one's place yet.
    loading: bool,
    limits: Limits,
    recording: Option<Film>,
    /// Removed once the browser is gone.
    _profile: Profile,
    gate: Option<Gate>,
}

impl Bidi {
    /// Sends a command without waiting for its reply, and returns its id.
    fn send(&mut self, method: &str, params: &Value) -> Result<u64, CaptureError> {
        self.next_id += 1;
        let message = json!({ "id": self.next_id, "method": method, "params": params });
        self.ws
            .send_text(message.to_string().as_bytes())
            .map_err(|e| CaptureError::environment(format!("write to the browser: {e}")))?;
        Ok(self.next_id)
    }

    /// Serves the browser until it replies to the command `id`, shows a new page, or `deadline`.
    fn serve(&mut self, id: Option<u64>, deadline: Instant) -> Result<Served, CaptureError> {
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Ok(Served::Deadline);
            }
            let wake = self.film(now)?.map_or(deadline, |due| due.min(deadline));
            let read = self
                .ws
                .read_message_timeout(wake.saturating_duration_since(now))
                .map_err(|e| CaptureError::environment(format!("read from the browser: {e}")))?;
            let raw = match read {
                ReadMessage::Message(raw) => raw,
                ReadMessage::Timeout => continue,
                ReadMessage::Eof => return Err(CaptureError::environment("the browser exited")),
            };
            let message: Value = serde_json::from_slice(&raw)
                .map_err(|e| CaptureError::environment(format!("read from the browser: {e}")))?;
            let replied = message.get("id").and_then(Value::as_u64);
            if id.is_some() && replied == id {
                return Ok(Served::Reply(message));
            }
            if let Some(replied) = replied {
                self.keep_frame(replied, &message)?;
                continue;
            }
            let context = message.pointer("/params/context").and_then(Value::as_str);
            if context != Some(&self.context) {
                continue;
            }
            match message.get("method").and_then(Value::as_str) {
                Some(PAGE_EVENT) => {
                    self.loading = false;
                    return Ok(Served::NewPage);
                }
                Some(LOADING_EVENT) => self.loading = true,
                Some(event) if NOT_LOADING_EVENTS.contains(&event) => self.loading = false,
                _ => {}
            }
        }
    }

    /// Asks for the next frame of the recording when it is due. Returns when to look again,
    /// unless there is nothing to do until a reply arrives.
    fn film(&mut self, now: Instant) -> Result<Option<Instant>, CaptureError> {
        match &self.recording {
            Some(film) if film.asked.is_some() => return Ok(None),
            Some(film) if film.next > now => return Ok(Some(film.next)),
            Some(_) => {}
            None => return Ok(None),
        }
        let params = json!({
            "context": self.context,
            "origin": "viewport",
            "format": { "type": "image/jpeg", "quality": 0.9 },
        });
        let id = self.send("browsingContext.captureScreenshot", &params)?;
        if let Some(film) = &mut self.recording {
            film.asked = Some((id, now));
            film.next = now + film.recording.interval();
        }
        Ok(None)
    }

    /// Records the reply `id`, when it is the frame that was asked for.
    fn keep_frame(&mut self, id: u64, reply: &Value) -> Result<(), CaptureError> {
        let Some(film) = &mut self.recording else {
            return Ok(());
        };
        let Some((_, asked)) = film.asked.take_if(|(asked, _)| *asked == id) else {
            return Ok(());
        };
        // A page that is being replaced has no picture; the next frame shows the new one.
        let Some(data) = reply.pointer("/result/data").and_then(Value::as_str) else {
            return Ok(());
        };
        let clock = asked.duration_since(film.started).as_secs_f64();
        film.recording.add(Some(clock), Some(data))
    }

    /// Sends a command and returns its result. A browser that stays silent is a target error,
    /// so one stalled command cannot hang the capture.
    fn request_within(
        &mut self,
        method: &str,
        params: &Value,
        timeout_ms: u64,
    ) -> Result<Value, CaptureError> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut id = self.send(method, params)?;
        let mut reply = loop {
            match self.serve(Some(id), deadline)? {
                Served::Reply(reply) => break reply,
                // A script that waits for its page gets no answer once the page is gone.
                Served::NewPage if method == EVALUATE => id = self.send(method, params)?,
                Served::NewPage => {}
                Served::Deadline => {
                    return Err(CaptureError::target(format!(
                        "{method} timed out after {timeout_ms} ms"
                    )));
                }
            }
        };
        if reply.get("type").and_then(Value::as_str) == Some("error") {
            let said = |key| reply.get(key).and_then(Value::as_str);
            let why = said("message").or_else(|| said("error"));
            return Err(CaptureError::target(format!(
                "{method} failed: {}",
                why.unwrap_or("no reason given")
            )));
        }
        Ok(reply["result"].take())
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, CaptureError> {
        self.request_within(method, params, self.limits.step_ms)
    }

    /// Opens a page and shows it as `environment` says.
    fn attach(
        &mut self,
        environment: &Environment,
        effective: &mut EffectiveEnvironment,
    ) -> Result<(), CaptureError> {
        let startup = self.limits.startup_ms;
        let session =
            self.request_within("session.new", &json!({ "capabilities": {} }), startup)?;
        let capability = |name| {
            let value = session.get("capabilities")?.get(name)?;
            value.as_str().map(str::to_owned)
        };
        effective.renderer = capability("browserName");
        effective.renderer_version = capability("browserVersion");
        // The tab the browser starts with keeps the focus in the address bar.
        let tab = json!({ "type": "tab" });
        let created = self.request_within("browsingContext.create", &tab, startup)?;
        self.context = created
            .get("context")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| CaptureError::environment("the browser opened no page"))?;
        let mut events = vec![PAGE_EVENT, LOADING_EVENT];
        events.extend(NOT_LOADING_EVENTS);
        self.request("session.subscribe", &json!({ "events": events }))?;
        self.apply_environment(environment)?;
        Ok(())
    }

    fn apply_environment(&mut self, environment: &Environment) -> Result<(), CaptureError> {
        let zoom = environment.zoom.unwrap_or(1.0);
        if !zoom.is_finite() || zoom <= 0.0 {
            return Err(CaptureError::environment(format!(
                "environment zoom must be finite and > 0, got {zoom}"
            )));
        }
        // A zoomed page has larger CSS pixels, so fewer of them fit in the same window.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let [width, height] = environment
            .viewport
            .map(|side| (f64::from(side) / zoom).round().max(1.0) as u32);
        self.request(
            "browsingContext.setViewport",
            &json!({
                "context": self.context,
                "viewport": { "width": width, "height": height },
                "devicePixelRatio": environment.scale * zoom,
            }),
        )?;
        if let Some(locale) = &environment.locale {
            self.request(
                "emulation.setLocaleOverride",
                &json!({ "locale": locale, "contexts": [self.context] }),
            )?;
        }
        if let Some(timezone) = &environment.timezone {
            self.request(
                "emulation.setTimezoneOverride",
                &json!({ "timezone": timezone, "contexts": [self.context] }),
            )?;
        }
        Ok(())
    }

    /// Does what `sources` say, each an input device with its actions.
    fn act(&mut self, sources: &Value, timeout_ms: u64) -> Result<(), CaptureError> {
        self.request_within(
            "input.performActions",
            &json!({ "context": self.context, "actions": sources }),
            timeout_ms,
        )
        .map(|_| ())
    }

    fn keyboard(&mut self, actions: &[Value]) -> Result<(), CaptureError> {
        let source = json!([{ "type": "key", "id": "keyboard", "actions": actions }]);
        self.act(&source, self.limits.step_ms)
    }
}

fn key_event(kind: &str, key: char) -> Value {
    json!({ "type": kind, "value": key })
}

impl Browser for Bidi {
    fn await_navigation(&mut self, limit_ms: u64) -> Result<bool, CaptureError> {
        let was_loading = self.loading;
        let deadline = Instant::now() + Duration::from_millis(limit_ms);
        while self.loading {
            if let Served::Deadline = self.serve(None, deadline)? {
                break;
            }
        }
        Ok(was_loading)
    }

    fn navigate(&mut self, url: &str, timeout_ms: u64) -> Result<(), CaptureError> {
        self.request_within(
            "browsingContext.navigate",
            &json!({ "context": self.context, "url": url, "wait": "complete" }),
            timeout_ms,
        )
        .map(|_| ())
        .map_err(|error| {
            let error = CaptureError {
                message: format!("{url} did not load: {}", error.message),
                ..error
            };
            explain(self.gate.as_ref(), error)
        })
    }

    fn evaluate(&mut self, expression: &str, timeout_ms: u64) -> Result<Value, CaptureError> {
        // The protocol describes values its own way; JSON in a string comes through as it is.
        let result = self.request_within(
            EVALUATE,
            &json!({
                "expression": format!(
                    "Promise.resolve({expression}).then((value) => JSON.stringify(value ?? null))"
                ),
                "target": { "context": self.context },
                "awaitPromise": true,
            }),
            timeout_ms,
        )?;
        if let Some(exception) = result.get("exceptionDetails") {
            let text = exception
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("the script failed");
            return Err(CaptureError::target(format!(
                "the page script failed: {text}"
            )));
        }
        result
            .pointer("/result/value")
            .and_then(Value::as_str)
            .and_then(|json| serde_json::from_str(json).ok())
            .ok_or_else(|| CaptureError::target("the page script gave no value"))
    }

    fn wait_ms(&mut self, ms: u64) -> Result<(), CaptureError> {
        let deadline = Instant::now() + Duration::from_millis(ms);
        while !matches!(self.serve(None, deadline)?, Served::Deadline) {}
        Ok(())
    }

    fn mouse(&mut self, events: &[Mouse]) -> Result<(), CaptureError> {
        let number = |button| match button {
            MouseButton::Left => 0,
            MouseButton::Right => 2,
        };
        let actions: Vec<_> = events
            .iter()
            .map(|event| match *event {
                Mouse::Move([x, y]) => json!({ "type": "pointerMove", "x": x, "y": y }),
                Mouse::Down(button) => json!({ "type": "pointerDown", "button": number(button) }),
                Mouse::Up(button) => json!({ "type": "pointerUp", "button": number(button) }),
            })
            .collect();
        let source = json!([{ "type": "pointer", "id": "mouse", "actions": actions }]);
        self.act(&source, self.limits.step_ms)
    }

    fn touch(&mut self, paths: &[[Point; 2]], duration_ms: u64) -> Result<(), CaptureError> {
        let fingers: Vec<_> = paths
            .iter()
            .enumerate()
            .map(|(finger, [from, to])| {
                json!({
                    "type": "pointer",
                    "id": format!("finger{finger}"),
                    "parameters": { "pointerType": "touch" },
                    "actions": [
                        { "type": "pointerMove", "x": from[0], "y": from[1] },
                        { "type": "pointerDown", "button": 0 },
                        { "type": "pointerMove", "x": to[0], "y": to[1], "duration": duration_ms },
                        { "type": "pointerUp", "button": 0 },
                    ],
                })
            })
            .collect();
        let timeout_ms = self.limits.step_ms.saturating_add(duration_ms);
        self.act(&Value::from(fingers), timeout_ms)
    }

    fn wheel(&mut self, dx: f64, dy: f64) -> Result<(), CaptureError> {
        let [dx, dy] = [dx, dy].map(|delta| {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "the protocol takes integers"
            )]
            let whole = delta.round() as i64;
            whole
        });
        let scroll = json!({ "type": "scroll", "x": 1, "y": 1, "deltaX": dx, "deltaY": dy });
        let source = json!([{ "type": "wheel", "id": "wheel", "actions": [scroll] }]);
        self.act(&source, self.limits.step_ms)
    }

    fn type_text(&mut self, text: &str) -> Result<(), CaptureError> {
        let mut strokes = Vec::new();
        for character in text.chars().filter(|character| *character != '\r') {
            let key = match character {
                '\n' => keys::webdriver("Enter", false)?,
                '\t' => keys::webdriver("Tab", false)?,
                character => character,
            };
            strokes.extend(["keyDown", "keyUp"].map(|kind| key_event(kind, key)));
        }
        self.keyboard(&strokes)
    }

    fn press_key(&mut self, key: &str, modifiers: &[String]) -> Result<(), CaptureError> {
        let held = keys::modifiers(modifiers)?;
        let key = keys::webdriver(key, held.contains(&"Shift"))?;
        let held = held
            .into_iter()
            .map(|name| keys::webdriver(name, false))
            .collect::<Result<Vec<_>, _>>()?;
        let down = held.iter().chain([&key]);
        let up = [&key].into_iter().chain(held.iter().rev());
        let strokes: Vec<_> = down
            .map(|key| key_event("keyDown", *key))
            .chain(up.map(|key| key_event("keyUp", *key)))
            .collect();
        self.keyboard(&strokes)
    }

    fn png(&mut self, full_page: bool) -> Result<Vec<u8>, CaptureError> {
        let origin = if full_page { "document" } else { "viewport" };
        let shot = self.request(
            "browsingContext.captureScreenshot",
            &json!({ "context": self.context, "origin": origin }),
        )?;
        decode(shot.get("data").and_then(Value::as_str))
            .ok_or_else(|| CaptureError::target("the browser sent no screenshot"))
    }

    fn record(&mut self, recording: Recording) -> Result<(), CaptureError> {
        let now = Instant::now();
        self.recording = Some(Film {
            recording,
            started: now,
            next: now,
            asked: None,
        });
        // The clip starts with what the page shows now.
        self.film(now).map(|_| ())
    }

    fn stop_recording(&mut self) -> Result<Option<Recording>, CaptureError> {
        // The frame that was asked for is still on its way.
        let deadline = Instant::now() + Duration::from_millis(self.limits.step_ms);
        while let Some((id, _)) = self.recording.as_ref().and_then(|film| film.asked) {
            match self.serve(Some(id), deadline)? {
                Served::Reply(reply) => self.keep_frame(id, &reply)?,
                Served::NewPage => {}
                Served::Deadline => break,
            }
        }
        Ok(self.recording.take().map(|film| film.recording))
    }
}

impl Drop for Bidi {
    fn drop(&mut self) {
        // The browser may be gone before it answers; there is nothing to do about that.
        let _ = self.request("browser.close", &json!({}));
        self.child.kill();
    }
}

//! The Windows desktop backend as a session.

use crate::backend::WindowsDesktopBackend;
use crate::backend::artifacts::Artifacts;
use crate::backend::desktop::{Button, Point, Source};
use crate::common::desktop::{AT_THE_ORIGIN, Desktop, DesktopSession};
use crate::common::keys;
use crate::common::runtime::{Child, Runtime};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::uia;
use crate::common::win32::{
    self, Event, Job, MOUSE_HWHEEL, MOUSE_LEFT_DOWN, MOUSE_LEFT_UP, MOUSE_RIGHT_DOWN,
    MOUSE_RIGHT_UP, MOUSE_WHEEL, RealPixels, Window,
};
use crate::session::{Capabilities, CaptureError, Environment, Target};
use jacana_protocol::{CoordinateSpace, PROTOCOL_VERSION, SnapshotSource, ToolkitKind, UiSnapshot};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Longest a target may take to open its window when the environment sets no limit, in
/// milliseconds.
const WINDOW_TIMEOUT_MS: u64 = 30_000;
/// Longest wait for a window once the program ended, in case it asked another one to open it.
const LAUNCHER_GRACE: Duration = Duration::from_secs(5);
/// Milliseconds between two looks for the target's window.
const WINDOW_POLL_MS: u64 = 50;
/// Tries at giving the target the keyboard, and the milliseconds between them.
const FOCUS_TRIES: u32 = 20;
const FOCUS_POLL_MS: u64 = 25;
/// What one notch of the wheel turns it by.
const WHEEL_NOTCH: i32 = 120;
/// Milliseconds between two moves of a drag. Windows only tells an application where the pointer
/// is when it asks, so quicker moves would become one.
const DRAG_STEP_MS: u64 = 10;

/// A target running on the desktop.
struct WindowsDesktop {
    /// What the backend started.
    app: Child,
    /// The same process with everything it starts, which is stopped with it.
    job: Job,
    /// Windows that were there before the target.
    others: Vec<Window>,
    window: Option<Window>,
    viewport: [u32; 2],
    /// Pixels a logical unit has.
    scale: f64,
    /// Pixels captured.
    size: [i32; 2],
    screen: [i32; 2],
}

impl WindowsDesktop {
    fn start(program: (&str, &[String]), environment: &Environment) -> Result<Self, CaptureError> {
        let _pixels = RealPixels::measure();
        let viewport = environment.viewport;
        let scale = win32::screen_scale();
        let size = viewport.map(|side| pixel(f64::from(side) * scale));
        let screen = win32::screen_size();
        if size[0] > screen[0] || size[1] > screen[1] {
            return Err(CaptureError::environment(format!(
                "the viewport takes {}x{} pixels and the primary screen has {}x{}",
                size[0], size[1], screen[0], screen[1]
            )));
        }
        // Out of the way while the window opens, wherever Windows puts it first: a widget that
        // showed up under the pointer would look hovered. Not the bottom corner, which hides
        // every window.
        Self::send(&[Event::move_to([screen[0] - 1, 0], screen)])?;
        let others = Window::visible();
        let app = Runtime::spawn(WindowsDesktopBackend::app(program))
            .map_err(|e| CaptureError::target(format!("launch '{}': {e}", program.0)))?;
        let job = Job::of(app.handle())
            .map_err(|e| CaptureError::environment(format!("watch '{}': {e}", program.0)))?;
        let mut desktop = Self {
            app,
            job,
            others,
            window: None,
            viewport,
            scale,
            size,
            screen,
        };
        let limit = environment.timeout_ms.unwrap_or(WINDOW_TIMEOUT_MS);
        let mut deadline = Instant::now() + Duration::from_millis(limit);
        let mut has_ended = false;
        while desktop.window().is_none() {
            if !has_ended && desktop.app.has_exited() {
                has_ended = true;
                deadline = deadline.min(Instant::now() + LAUNCHER_GRACE);
            }
            if Instant::now() >= deadline {
                let how = if has_ended {
                    "ended without opening a window"
                } else {
                    "opened no window in time"
                };
                return Err(CaptureError::target(format!("'{}' {how}", program.0)));
            }
            Runtime::sleep(WINDOW_POLL_MS);
        }
        // Where the session takes it to be.
        Self::send(&[Event::move_to(size.map(|side| side / 2), screen)])?;
        desktop.focus();
        Ok(desktop)
    }

    /// Whether `window` is of the target, or of something it started.
    fn owns(&self, window: Window) -> bool {
        self.job.has(window.process()) || self.window == Some(window.root_owner())
    }

    /// The target's main window. A new one is put in its place first: an application may close
    /// the window it started with, such as a splash screen, and open another.
    fn window(&mut self) -> Option<Window> {
        if let Some(window) = self.window.filter(|window| window.is_seen()) {
            return Some(window);
        }
        let windows = Window::visible();
        let mut mains = windows.into_iter().filter(|window| window.is_main());
        // Some programs only ask another one to open the window, and end.
        let has_ended = self.app.has_exited();
        let window = mains.find(|window| {
            self.job.has(window.process()) || (has_ended && !self.others.contains(window))
        })?;
        // One that cannot be moved is captured where it is.
        let _ = window.place(self.size);
        self.window = Some(window);
        Some(window)
    }

    fn require_window(&mut self) -> Result<Window, CaptureError> {
        self.window()
            .ok_or_else(|| CaptureError::target("the target has no window"))
    }

    /// Gives the keyboard to the target, unless a window of its own already has it.
    fn focus(&mut self) {
        for _ in 0..FOCUS_TRIES {
            let front = Window::in_front();
            if self.owns(front) {
                return;
            }
            let Some(window) = self.window() else { return };
            if window.focus() {
                return;
            }
            Runtime::sleep(FOCUS_POLL_MS);
        }
    }

    fn move_to(&self, at: Point) -> Event {
        Event::move_to(at.map(|side| pixel(side * self.scale)), self.screen)
    }

    fn send(events: &[Event]) -> Result<(), CaptureError> {
        win32::send(events).map_err(|e| Self::refused(&e))
    }

    fn refused(error: &io::Error) -> CaptureError {
        CaptureError::environment(format!(
            "Windows did not take the input: {error}. The session needs the unlocked desktop of a \
             logged-in user, and the same rights as the target"
        ))
    }
}

/// The nearest pixel to `side`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a number out of range becomes the nearest one in it"
)]
fn pixel(side: f64) -> i32 {
    side.round() as i32
}

/// The virtual key code of `key`, a name or a character.
fn key_code(key: &str) -> Result<u16, CaptureError> {
    let mut characters = key.chars();
    let only = characters.next().filter(|_| characters.next().is_none());
    only.and_then(win32::key_of)
        .or_else(|| keys::virtual_key(key))
        .ok_or_else(|| CaptureError::target(format!("`{key}` is not a key this backend has")))
}

impl Desktop for WindowsDesktop {
    fn click(&mut self, at: Point, button: Button, repeats: u32) -> Result<(), CaptureError> {
        let _pixels = RealPixels::measure();
        self.require_window()?;
        let press: &[Event] = match button {
            Button::Left => &[
                Event::mouse(MOUSE_LEFT_DOWN, 0),
                Event::mouse(MOUSE_LEFT_UP, 0),
            ],
            Button::Right => &[
                Event::mouse(MOUSE_RIGHT_DOWN, 0),
                Event::mouse(MOUSE_RIGHT_UP, 0),
            ],
            Button::WheelUp => &[Event::mouse(MOUSE_WHEEL, WHEEL_NOTCH)],
            Button::WheelDown => &[Event::mouse(MOUSE_WHEEL, -WHEEL_NOTCH)],
            Button::WheelLeft => &[Event::mouse(MOUSE_HWHEEL, -WHEEL_NOTCH)],
            Button::WheelRight => &[Event::mouse(MOUSE_HWHEEL, WHEEL_NOTCH)],
        };
        let mut events = vec![self.move_to(at)];
        for _ in 0..repeats {
            events.extend_from_slice(press);
        }
        Self::send(&events)
    }

    fn drag(&mut self, path: &[Point]) -> Result<(), CaptureError> {
        let _pixels = RealPixels::measure();
        self.require_window()?;
        for (index, at) in path.iter().enumerate() {
            Self::send(&[self.move_to(*at)])?;
            if index == 0 {
                Self::send(&[Event::mouse(MOUSE_LEFT_DOWN, 0)])?;
            }
            Runtime::sleep(DRAG_STEP_MS);
        }
        Self::send(&[Event::mouse(MOUSE_LEFT_UP, 0)])
    }

    fn write(&mut self, text: &str) -> Result<(), CaptureError> {
        self.require_window()?;
        self.focus();
        let mut events = Vec::new();
        for character in text.chars() {
            if let '\n' | '\t' = character {
                let key = key_code(if character == '\n' { "Enter" } else { "Tab" })?;
                events.extend([false, true].map(|up| Event::key(key, up)));
            } else if character.is_control() {
                return Err(CaptureError::target(format!("no key writes {character:?}")));
            } else {
                let mut units = [0; 2];
                for unit in character.encode_utf16(&mut units) {
                    events.extend(Event::unit(*unit));
                }
            }
        }
        Self::send(&events)
    }

    fn press(&mut self, key: &str, held: &[&str]) -> Result<(), CaptureError> {
        let key = key_code(key)?;
        let held = held.iter().map(|key| key_code(key));
        let held = held.collect::<Result<Vec<_>, _>>()?;
        self.require_window()?;
        self.focus();
        let down = held.iter().chain([&key]);
        let up = [&key].into_iter().chain(held.iter().rev());
        let events: Vec<_> = down
            .map(|key| Event::key(*key, false))
            .chain(up.map(|key| Event::key(*key, true)))
            .collect();
        Self::send(&events)
    }

    fn tree(&mut self) -> Result<UiSnapshot, CaptureError> {
        let main = self.require_window()?;
        // Menus, dialogs and lists that drop down are windows of their own.
        let more = Window::visible();
        let more = more
            .into_iter()
            .filter(|window| *window != main && self.owns(*window));
        let windows = std::iter::once(main).chain(more).collect();
        let reading = uia::read(windows, self.scale)?;
        Ok(UiSnapshot {
            protocol_version: PROTOCOL_VERSION,
            app_id: format!("process-{}", main.process()),
            toolkit: match reading.framework.as_deref() {
                Some("Qt") => ToolkitKind::Qt,
                name => ToolkitKind::Other(name.unwrap_or("Win32").to_owned()),
            },
            title: reading.root.label.clone(),
            viewport: self.viewport,
            scale_factor: self.scale,
            effective_scale_factor: Some(self.scale),
            coordinate_space: CoordinateSpace::Window { origin: [0.0, 0.0] },
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |now| u64::try_from(now.as_millis()).unwrap_or(u64::MAX)),
            source: SnapshotSource::Uia,
            root: reading.root,
        })
    }

    fn source(&self) -> Source {
        Source {
            device: "gdigrab",
            screen: "desktop".to_owned(),
            size: self.size.map(i32::unsigned_abs),
        }
    }
}

impl Drop for WindowsDesktop {
    fn drop(&mut self) {
        // The job stops the rest, but not a program that was running before the target.
        if let Some(window) = self.window
            && !self.job.has(window.process())
        {
            window.close();
        }
    }
}

impl CaptureBackend for WindowsDesktopBackend {
    fn id(&self) -> &'static str {
        "windows-desktop"
    }

    fn capabilities(&self) -> Capabilities {
        AT_THE_ORIGIN
    }

    fn start(
        &self,
        target: &Target,
        environment: &Environment,
        out: &Path,
    ) -> Result<Box<dyn CaptureSession>, CaptureError> {
        let program = target.as_program()?;
        let artifacts = Artifacts::create(out)?;
        let desktop = WindowsDesktop::start(program, environment)?;
        Runtime::sleep(environment.warmup_ms);
        let scale = desktop.scale;
        Ok(Box::new(DesktopSession::new(
            self,
            "gdi",
            scale,
            desktop,
            environment,
            artifacts,
        )))
    }
}

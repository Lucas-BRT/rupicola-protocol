//! The session on a virtual X display, shared by the X11 and Wayland backends.

use crate::backend::artifacts::Artifacts;
use crate::backend::linux_atspi::{
    ATSPI_BUS_POLL_MS, ATSPI_BUS_POLLS, ATSPI_BUS_SETTLE_MS, ATSPI_SOCKET_NAME, AtspiBus, AtspiTree,
};
use crate::backend::messages::{NO_RECORDING, RECORDING_RUNNING};
use crate::backend::session_bus::{BUS_CONFIG, BUS_CONFIG_FILE, RUNTIME_DIR, SessionBus};
use crate::backend::tree_query;
use crate::backend::xvfb::{
    BUTTON_LEFT, BUTTON_RIGHT, Input, RECORDING_FILE, RECORDING_POLL_MS, RECORDING_POLLS, Screen,
    XVFB_POLL_MS, XVFB_POLLS,
};
use crate::common::runtime::{Child, Runtime, WORK_LIMIT};
use crate::common::traits::{CaptureBackend, CaptureSession};
use crate::common::x11::X11;
use crate::session::{
    Capabilities, Capability, CaptureError, CaptureTiming, Checkpoint, Clip, DEFAULT_SCALE,
    EffectiveEnvironment, Environment, ErrorClass, UiTreeMode, WaitCondition,
};
use jacana_protocol::{UiAction, UiSnapshot};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Presses closer together than this are one double or triple click to a toolkit (400 ms in GTK
/// and Qt), so the clicks of two actions are kept further apart.
const MULTI_CLICK: Duration = Duration::from_millis(500);

/// What a session can do when the target's window has its place decided by a compositor: the
/// tree is relative to the window, so where a widget is on screen is not known.
pub(crate) const COMPOSITED: Capabilities = Capabilities::of(&[
    Capability::Pointer,
    Capability::Keyboard,
    Capability::Waits,
    Capability::UiTree,
    Capability::Video,
]);
/// What a session can do when the target's window is at the origin: without a window manager on
/// X11, and with a compositor that shows nothing else on Wayland.
pub(crate) const DIRECT: Capabilities = COMPOSITED
    .with(Capability::Widgets)
    .with(Capability::Hover)
    .with(Capability::Marks);
/// Longest a wait condition may take when the environment sets no limit, in milliseconds.
const WAIT_TIMEOUT_MS: u64 = 10_000;
/// Milliseconds between two looks at the tree while waiting.
const WAIT_POLL_MS: u64 = 100;

/// A running Xvfb display with the session's processes on it.
pub(crate) struct XvfbSession {
    screen: Screen,
    artifacts: Artifacts,
    /// Everything started for the session, in start order; stopped in reverse.
    processes: Vec<Child>,
    recording: Option<Child>,
    pointer: [i16; 2],
    x11: X11,
    scratch: Option<PathBuf>,
    effective_environment: EffectiveEnvironment,
    capabilities: Capabilities,
    /// The private accessibility bus, when this system can run one.
    atspi_address: Option<String>,
    /// When a button was last pressed.
    last_press: Option<Instant>,
    /// Whether a compositor stands between the display and the target, with a keyboard layout of
    /// its own that cannot be added to.
    nested: bool,
    /// Whether the plan wants the tree with each screenshot.
    tree: bool,
    timeout_ms: u64,
}

impl XvfbSession {
    /// Starts Xvfb as display `display_num`, or as the first free one, sized to the
    /// environment's viewport; files go under `out`. `backend` and `renderer` are what the
    /// session reports to run on.
    ///
    /// # Errors
    ///
    /// An environment error when the output directory or Xvfb cannot be set up, or when the
    /// display is already in use.
    pub(crate) fn open(
        backend: &dyn CaptureBackend,
        renderer: &str,
        display_num: Option<u16>,
        environment: &Environment,
        out: &Path,
    ) -> Result<Self, CaptureError> {
        Runtime::create_dir_all(out)
            .map_err(|e| CaptureError::environment(format!("create {}: {e}", out.display())))?;
        let viewport = environment.viewport;
        let (xvfb, display) = Self::start_server(display_num, viewport)?;
        let screen = Screen::new(display, viewport);
        let x11 = X11::connect(display)?;
        Ok(Self {
            pointer: screen.center(),
            screen,
            x11,
            artifacts: Artifacts::new(out),
            processes: vec![xvfb],
            recording: None,
            scratch: None,
            effective_environment: EffectiveEnvironment {
                backend: backend.id().to_owned(),
                renderer: Some(renderer.to_owned()),
                renderer_version: None,
                platform: std::env::consts::OS.to_owned(),
                viewport,
                // The virtual screen has no scale to set.
                scale: DEFAULT_SCALE,
            },
            capabilities: backend.capabilities(),
            atspi_address: None,
            last_press: None,
            nested: false,
            tree: environment.ui_tree != UiTreeMode::Off || environment.som,
            timeout_ms: environment.timeout_ms.unwrap_or(WAIT_TIMEOUT_MS),
        })
    }

    /// Starts Xvfb on the first display it can take; returns it with the display's number.
    fn start_server(
        display_num: Option<u16>,
        viewport: [u32; 2],
    ) -> Result<(Child, u16), CaptureError> {
        for candidate in Screen::candidates(display_num) {
            let mut server = Runtime::spawn(Screen::server(candidate, viewport))
                .map_err(|e| CaptureError::environment(format!("spawn Xvfb: {e}")))?;
            if Self::opens_display(&mut server, candidate)? {
                return Ok((server, candidate));
            }
        }
        Err(Screen::no_display(display_num))
    }

    /// Waits until ffmpeg has written the start of `file`, or has ended.
    ///
    /// It holds the first frames back for about a second while it starts, and writes no clip
    /// at all when told to stop before that.
    fn wait_until_recording(ffmpeg: &mut Child, file: &Path) {
        for _ in 0..RECORDING_POLLS {
            if Runtime::has_content(file) || ffmpeg.has_exited() {
                return;
            }
            Runtime::sleep(RECORDING_POLL_MS);
        }
    }

    /// Waits until `server` serves display `:display_num`; false when it exits instead,
    /// because the display is taken.
    fn opens_display(server: &mut Child, display_num: u16) -> Result<bool, CaptureError> {
        for _ in 0..XVFB_POLLS {
            if server.has_exited() {
                return Ok(false);
            }
            if Screen::is_served_by(display_num, server.id()) {
                return Ok(true);
            }
            Runtime::sleep(XVFB_POLL_MS);
        }
        Err(CaptureError::environment(format!(
            "Xvfb did not open display :{display_num} in time"
        )))
    }

    /// The display name, such as `:93`.
    pub(crate) fn display(&self) -> &str {
        self.screen.display()
    }

    /// The directory files are written to.
    pub(crate) fn out(&self) -> &Path {
        self.artifacts.dir()
    }

    /// Tells the session that a compositor now runs on its display, and gives it the keyboard.
    ///
    /// # Errors
    ///
    /// An environment error when the X server does not answer.
    pub(crate) fn nest(&mut self) -> Result<(), CaptureError> {
        self.nested = true;
        self.x11.focus()
    }

    /// Hands a process to the session, which stops it on finish or drop.
    pub(crate) fn adopt(&mut self, child: Child) {
        self.processes.push(child);
    }

    /// Creates the runtime directory of the session's applications, with a session bus of
    /// their own; returns its path.
    ///
    /// Without `dbus-daemon` the applications find no bus, which they tolerate.
    ///
    /// # Errors
    ///
    /// An environment error when the directory or the bus's configuration cannot be written.
    pub(crate) fn runtime_dir(&mut self) -> Result<PathBuf, CaptureError> {
        let scratch = self.scratch()?;
        let runtime = scratch.join(RUNTIME_DIR);
        let config = scratch.join(BUS_CONFIG_FILE);
        Runtime::create_dir_all(&runtime)
            .and_then(|()| Runtime::set_private(&runtime))
            .and_then(|()| Runtime::write(&config, BUS_CONFIG.as_bytes()))
            .map_err(|e| CaptureError::environment(format!("set up {}: {e}", scratch.display())))?;
        if let Ok(mut bus) = Runtime::spawn(SessionBus::daemon(&config, &runtime))
            && Self::wait_for_bus(&mut bus, &SessionBus::socket(&runtime)).is_ok()
        {
            self.adopt(bus);
        }
        Ok(runtime)
    }

    /// Starts an accessibility bus of the session's own and aims `app` at it, so that the
    /// session can act on widgets by name and read the tree.
    ///
    /// A session whose plan wants no tree goes on without the bus when the system cannot run
    /// one; only acting on a widget by name fails then.
    ///
    /// # Errors
    ///
    /// An environment error when the plan wants the tree and `dbus-daemon`,
    /// `accessibility.conf` or `at-spi2-registryd` cannot be started.
    pub(crate) fn offer_tree(&mut self, app: &mut Command) -> Result<(), CaptureError> {
        match self.start_atspi() {
            Ok(address) => {
                app.env("AT_SPI_BUS_ADDRESS", &address)
                    .env("GTK_A11Y", "atspi");
                self.atspi_address = Some(address);
                Ok(())
            }
            Err(error) if self.tree => Err(error),
            Err(_) => Ok(()),
        }
    }

    /// Starts an isolated AT-SPI D-Bus daemon and registry in the session's scratch
    /// directory, returning the bus address.
    fn start_atspi(&mut self) -> Result<String, CaptureError> {
        let config = AtspiBus::config_path().ok_or_else(|| {
            CaptureError::environment("AT-SPI accessibility.conf not found on this system")
        })?;
        let registryd = AtspiBus::registryd_path().ok_or_else(|| {
            CaptureError::environment("at-spi2-registryd not found on this system")
        })?;
        let scratch = self.scratch()?;
        let address = AtspiBus::address(&scratch);
        let mut daemon = Runtime::spawn(AtspiBus::daemon(config, &address))
            .map_err(|e| CaptureError::environment(format!("spawn AT-SPI dbus-daemon: {e}")))?;
        Self::wait_for_bus(&mut daemon, &scratch.join(ATSPI_SOCKET_NAME))?;
        self.adopt(daemon);
        let registry = Runtime::spawn(AtspiBus::registryd(registryd, &address))
            .map_err(|e| CaptureError::environment(format!("spawn at-spi2-registryd: {e}")))?;
        self.adopt(registry);
        Runtime::sleep(ATSPI_BUS_SETTLE_MS);
        Ok(address)
    }

    fn wait_for_bus(daemon: &mut Child, socket: &Path) -> Result<(), CaptureError> {
        for _ in 0..ATSPI_BUS_POLLS {
            if UnixStream::connect(socket).is_ok() {
                return Ok(());
            }
            if daemon.has_exited() {
                break;
            }
            Runtime::sleep(ATSPI_BUS_POLL_MS);
        }
        Err(CaptureError::environment(
            "the dbus-daemon did not open its socket",
        ))
    }

    /// The tree of what the target shows now.
    fn read_tree(&self) -> Result<UiSnapshot, CaptureError> {
        let address = self.atspi_address.as_ref().ok_or_else(|| {
            CaptureError::environment(
                "acting on widgets by name needs dbus-daemon and at-spi2-core on this system",
            )
        })?;
        let environment = &self.effective_environment;
        let dump = Runtime::output(AtspiBus::snapshot(
            address,
            environment.viewport,
            environment.scale,
        ))
        .map_err(|e| CaptureError::environment(format!("run AT-SPI snapshot: {e}")))?;
        if !dump.status.success() {
            return Err(CaptureError::target(format!(
                "AT-SPI snapshot failed ({}): {}",
                dump.status,
                String::from_utf8_lossy(&dump.stderr).trim()
            )));
        }
        let parsed: UiSnapshot = serde_json::from_slice(&dump.stdout)
            .map_err(|e| CaptureError::target(format!("malformed AT-SPI snapshot JSON: {e}")))?;
        Ok(AtspiTree::finish(parsed))
    }

    /// Presses `button` `repeats` times in the middle of the widget `target_id` names.
    fn pointer_on(
        &mut self,
        target_id: &str,
        button: u8,
        repeats: u32,
    ) -> Result<(), CaptureError> {
        if !self.capabilities.contains(Capability::Widgets) {
            return Err(CaptureError::environment(
                "this backend does not know where on screen a widget is: use click-at",
            ));
        }
        let at = tree_query::center(&self.read_tree()?, target_id)?;
        let at = at.map(|pixel| i16::try_from(pixel).unwrap_or(i16::MAX));
        self.pointer_input(at, button, repeats)
    }

    /// A private scratch directory (mode 0700), removed when the session ends.
    ///
    /// # Errors
    ///
    /// An environment error when it cannot be created.
    pub(crate) fn scratch(&mut self) -> Result<PathBuf, CaptureError> {
        if let Some(dir) = &self.scratch {
            return Ok(dir.clone());
        }
        let dir = Runtime::private_dir()
            .map_err(|e| CaptureError::environment(format!("create a temporary directory: {e}")))?;
        self.scratch = Some(dir.clone());
        Ok(dir)
    }

    /// Moves the pointer to `at`, then presses `button` `repeats` times (0 = only move).
    fn pointer_input(
        &mut self,
        at: [i16; 2],
        button: u8,
        repeats: u32,
    ) -> Result<(), CaptureError> {
        if repeats > 0
            && let Some(last) = self.last_press
        {
            thread::sleep(MULTI_CLICK.saturating_sub(last.elapsed()));
        }
        self.x11.click(at, button, repeats)?;
        if repeats > 0 {
            self.last_press = Some(Instant::now());
        }
        self.pointer = at;
        Ok(())
    }

    /// Stops everything the session started, the last started first.
    fn shutdown(&mut self) {
        if let Some(mut recording) = self.recording.take() {
            recording.kill();
        }
        while let Some(mut child) = self.processes.pop() {
            child.kill();
        }
        if let Some(dir) = self.scratch.take() {
            let _ = Runtime::remove_dir_all(&dir);
        }
    }
}

impl Drop for XvfbSession {
    /// Children stop when dropped, the last started first; the scratch directory
    /// needs a blocking removal, which only matters when the session was dropped
    /// without `finish`.
    fn drop(&mut self) {
        drop(self.recording.take());
        while let Some(child) = self.processes.pop() {
            drop(child);
        }
        if let Some(dir) = self.scratch.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl CaptureSession for XvfbSession {
    fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
        match action {
            UiAction::Click { target_id } => return self.pointer_on(target_id, BUTTON_LEFT, 1),
            UiAction::DoubleClick { target_id } => {
                return self.pointer_on(target_id, BUTTON_LEFT, 2);
            }
            UiAction::RightClick { target_id } => {
                return self.pointer_on(target_id, BUTTON_RIGHT, 1);
            }
            UiAction::Hover { target_id } => return self.pointer_on(target_id, 0, 0),
            _ => {}
        }
        for step in Screen::input(action, self.pointer)? {
            match step {
                Input::Click {
                    at,
                    button,
                    repeats,
                } => self.pointer_input(at, button, repeats)?,
                Input::Drag { path } => {
                    self.x11.drag(&path, BUTTON_LEFT)?;
                    self.pointer = path.last().copied().unwrap_or(self.pointer);
                }
                Input::Keys { symbols, held } => {
                    self.x11.press(&symbols, &held, !self.nested)?;
                }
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
            let failure = match self.read_tree() {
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
        self.read_tree()
    }

    fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
        let shot_start = Instant::now();
        let png = self.artifacts.png(id)?;
        let mut command = self.screen.grab(false);
        command.args(["-frames:v", "1"]).arg(&png);
        let output = Runtime::output(command)
            .map_err(|e| CaptureError::environment(format!("run ffmpeg: {e}")))?;
        if !output.status.success() {
            return Err(CaptureError::environment(format!(
                "ffmpeg screenshot exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let shot_done = Instant::now();
        let screenshot_ms =
            u64::try_from(shot_done.duration_since(shot_start).as_millis()).unwrap_or(u64::MAX);
        let (snapshot, tree_ms, tree_skew_ms) = if self.tree {
            let tree_start = Instant::now();
            let snapshot = self.read_tree()?;
            let tree_done = Instant::now();
            let elapsed =
                u64::try_from(tree_done.duration_since(tree_start).as_millis()).unwrap_or(u64::MAX);
            let skew =
                u64::try_from(tree_done.duration_since(shot_done).as_millis()).unwrap_or(u64::MAX);
            (Some(snapshot), Some(elapsed), Some(skew))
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
        // What an earlier recording left would pass for this one having started.
        let _ = Runtime::remove_file(&self.artifacts.file(RECORDING_FILE));
        let mut command = self.screen.grab(true);
        command
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .args(["-movflags", "+faststart"])
            .arg(self.artifacts.file(RECORDING_FILE))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        let child = Runtime::spawn(command)
            .map_err(|e| CaptureError::environment(format!("run ffmpeg: {e}")))?;
        self.recording = Some(child);
        Ok(())
    }

    fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
        let mp4 = self.artifacts.mp4(id)?;
        let mut child = self
            .recording
            .take()
            .ok_or_else(|| CaptureError::environment(NO_RECORDING))?;
        Self::wait_until_recording(&mut child, &self.artifacts.file(RECORDING_FILE));
        // `q` on stdin makes ffmpeg finish the file properly.
        let _ = child.write(b"q");
        child.close_stdin();
        let status = child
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

    fn finish(mut self: Box<Self>) -> Result<(), CaptureError> {
        self.shutdown();
        Ok(())
    }
}

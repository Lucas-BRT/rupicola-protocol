//! The virtual X display that the X11 and Wayland backends run on, with everything a target
//! needs there.

use crate::backend::desktop::{Button, Point, Source};
use crate::backend::linux_atspi::{
    ATSPI_BUS_POLL_MS, ATSPI_BUS_POLLS, ATSPI_BUS_SETTLE_MS, ATSPI_SOCKET_NAME, AtspiBus, AtspiTree,
};
use crate::backend::session_bus::{BUS_CONFIG, BUS_CONFIG_FILE, RUNTIME_DIR, SessionBus};
use crate::backend::xvfb::{Screen, XVFB_POLL_MS, XVFB_POLLS};
use crate::common::desktop::{self, Desktop};
use crate::common::keys;
use crate::common::runtime::{Child, Runtime};
use crate::common::x11::{self, X11};
use crate::session::{CaptureError, DEFAULT_SCALE, Environment};
use jacana_protocol::UiSnapshot;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Largest pointer coordinate sent to the X server.
const MAX_COORDINATE: f64 = 32_767.0;

/// A running Xvfb display with the session's processes on it.
pub(crate) struct Xvfb {
    screen: Screen,
    x11: X11,
    /// Everything started for the session, in start order; stopped in reverse.
    processes: Vec<Child>,
    scratch: Option<PathBuf>,
    /// The private accessibility bus, when this system can run one.
    atspi_address: Option<String>,
    /// Whether a compositor stands between the display and the target, with a keyboard layout of
    /// its own that cannot be added to.
    nested: bool,
}

impl Xvfb {
    /// Starts Xvfb as display `display_num`, or as the first free one, with `viewport` pixels.
    ///
    /// # Errors
    ///
    /// An environment error when Xvfb cannot be set up, or when the display is already in use.
    pub(crate) fn open(display_num: Option<u16>, viewport: [u32; 2]) -> Result<Self, CaptureError> {
        let (server, display) = Self::start_server(display_num, viewport)?;
        Ok(Self {
            screen: Screen::new(display, viewport),
            x11: X11::connect(display)?,
            processes: vec![server],
            scratch: None,
            atspi_address: None,
            nested: false,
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
    pub(crate) fn offer_tree(
        &mut self,
        app: &mut Command,
        environment: &Environment,
    ) -> Result<(), CaptureError> {
        match self.start_atspi() {
            Ok(address) => {
                app.env("AT_SPI_BUS_ADDRESS", &address)
                    .env("GTK_A11Y", "atspi");
                self.atspi_address = Some(address);
                Ok(())
            }
            Err(error) if desktop::wants_tree(environment) => Err(error),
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
}

impl Drop for Xvfb {
    /// Stops everything the session started, the last started first.
    fn drop(&mut self) {
        while let Some(child) = self.processes.pop() {
            drop(child);
        }
        if let Some(dir) = self.scratch.take() {
            let _ = Runtime::remove_dir_all(&dir);
        }
    }
}

impl Desktop for Xvfb {
    fn click(&mut self, at: Point, button: Button, repeats: u32) -> Result<(), CaptureError> {
        self.x11.click(pixel(at), code(button), repeats)
    }

    fn drag(&mut self, path: &[Point]) -> Result<(), CaptureError> {
        let path: Vec<_> = path.iter().copied().map(pixel).collect();
        self.x11.drag(&path, code(Button::Left))
    }

    fn write(&mut self, text: &str) -> Result<(), CaptureError> {
        let symbols = text.chars().map(|character| {
            x11::symbol_of(character)
                .ok_or_else(|| CaptureError::target(format!("no key writes {character:?}")))
        });
        let symbols = symbols.collect::<Result<Vec<_>, _>>()?;
        self.x11.press(&symbols, &[], !self.nested)
    }

    fn press(&mut self, key: &str, held: &[&str]) -> Result<(), CaptureError> {
        let held = held.iter().map(|key| keys::x11_symbol(key));
        let held = held.collect::<Result<Vec<_>, _>>()?;
        self.x11
            .press(&[keys::x11_symbol(key)?], &held, !self.nested)
    }

    fn tree(&mut self) -> Result<UiSnapshot, CaptureError> {
        let address = self.atspi_address.as_ref().ok_or_else(|| {
            CaptureError::environment(
                "acting on widgets by name needs dbus-daemon and at-spi2-core on this system",
            )
        })?;
        let dump = Runtime::output(AtspiBus::snapshot(
            address,
            self.screen.source().size,
            DEFAULT_SCALE,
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

    fn source(&self) -> Source {
        self.screen.source()
    }
}

/// The X11 number of `button`.
const fn code(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Right => 3,
        Button::WheelUp => 4,
        Button::WheelDown => 5,
        Button::WheelLeft => 6,
        Button::WheelRight => 7,
    }
}

/// The pixel at `at` that the X server accepts; the virtual screen has no scale.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is rounded and clamped to the X11 coordinate range first"
)]
fn pixel(at: Point) -> [i16; 2] {
    at.map(|side| side.round().clamp(0.0, MAX_COORDINATE) as i16)
}

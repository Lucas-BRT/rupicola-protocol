//! A virtual X display shared by the X11 and Wayland session backends: the commands that
//! grab frames with `ffmpeg` and inject pointer input with `XTest`, and the logic that
//! turns a UI action into pointer inputs. Running them is up to [`crate::sync`] or
//! [`crate::asynchronous`].

use super::messages::NO_UI_TREE_WAIT;
use crate::session::{CaptureError, WaitCondition};
use jacana_protocol::UiAction;
use std::ops::RangeInclusive;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};

/// Milliseconds between looks at a starting Xvfb, and how many looks it gets.
pub(crate) const XVFB_POLL_MS: u64 = 20;
pub(crate) const XVFB_POLLS: u32 = 500;
/// Milliseconds between looks at a recording that has yet to write, and how many looks it gets.
pub(crate) const RECORDING_POLL_MS: u64 = 20;
pub(crate) const RECORDING_POLLS: u32 = 500;
/// Displays tried when the backend names none: above those desktops and nested servers take.
const FREE_DISPLAYS: RangeInclusive<u16> = 100..=999;
/// Colour depth of the virtual screen, in bits.
const SCREEN_DEPTH: u32 = 24;
/// Frames per second of recorded clips.
const RECORDING_FRAMERATE: &str = "15";
/// Name of a clip while it is being recorded, before it has an id.
pub(crate) const RECORDING_FILE: &str = ".recording.mp4";
/// Pixels one scroll-wheel notch stands for.
const SCROLL_NOTCH_PX: f64 = 40.0;
/// Largest pointer coordinate sent to the X server.
const MAX_COORDINATE: f64 = 65_535.0;
/// X11 pointer buttons: left, right, and the four wheel directions.
pub(crate) const BUTTON_LEFT: u8 = 1;
pub(crate) const BUTTON_RIGHT: u8 = 3;
const BUTTON_WHEEL_UP: u8 = 4;
const BUTTON_WHEEL_DOWN: u8 = 5;
const BUTTON_WHEEL_LEFT: u8 = 6;
const BUTTON_WHEEL_RIGHT: u8 = 7;
const DEFAULT_DRAG_STEPS: u32 = 8;
const NO_UI_TREE_ACTION: &str =
    "this backend has no UI tree: use click-at, drag, swipe, scroll without a target or wait-ms";
/// Moves the pointer to `x y`, then presses and releases `button` `repeats` times (once
/// per wheel notch). Arguments: x, y, button (0 = move only), repeats.
const POINTER_SCRIPT: &str = r#"
import sys, ctypes as c
x11 = c.CDLL("libX11.so.6")
xt = c.CDLL("libXtst.so.6")
x11.XOpenDisplay.restype = c.c_void_p
display = c.c_void_p(x11.XOpenDisplay(None))
if not display:
    raise SystemExit("cannot open the display")
x, y, button, repeats = map(int, sys.argv[1:5])
xt.XTestFakeMotionEvent(display, -1, x, y, 0)
if button:
    for _ in range(repeats):
        xt.XTestFakeButtonEvent(display, button, 1, 0)
        xt.XTestFakeButtonEvent(display, button, 0, 0)
x11.XSync(display, 0)
x11.XCloseDisplay(display)
"#;

/// Drags the left mouse button from `(x1, y1)` to `(x2, y2)` in `steps` interpolated moves.
const DRAG_SCRIPT: &str = r#"
import sys, ctypes as c
x11 = c.CDLL("libX11.so.6")
xt = c.CDLL("libXtst.so.6")
x11.XOpenDisplay.restype = c.c_void_p
display = c.c_void_p(x11.XOpenDisplay(None))
if not display:
    raise SystemExit("cannot open the display")
x1, y1, x2, y2, steps = map(int, sys.argv[1:6])
steps = max(1, steps)
xt.XTestFakeMotionEvent(display, -1, x1, y1, 0)
xt.XTestFakeButtonEvent(display, 1, 1, 0)
for i in range(1, steps + 1):
    x = round(x1 + (x2 - x1) * i / steps)
    y = round(y1 + (y2 - y1) * i / steps)
    xt.XTestFakeMotionEvent(display, -1, x, y, 0)
xt.XTestFakeButtonEvent(display, 1, 0, 0)
x11.XSync(display, 0)
x11.XCloseDisplay(display)
"#;

/// A coordinate as a pixel the X server accepts.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is rounded and clamped to the X11 coordinate range first"
)]
fn pixel(value: f64) -> i32 {
    value.round().clamp(0.0, MAX_COORDINATE) as i32
}

/// One thing a session does to the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointerMove {
    /// Moves to `at`, then presses `button` `repeats` times (0 = only move).
    Input {
        at: [i32; 2],
        button: u8,
        repeats: u32,
    },
    /// Drags the left button from `from` to `to` across `steps` moves.
    Drag {
        from: [i32; 2],
        to: [i32; 2],
        steps: u32,
    },
    /// Waits.
    Pause { ms: u64 },
}

/// A virtual screen: how to start it, grab it and move its pointer.
#[derive(Clone, Debug)]
pub(crate) struct Screen {
    display: String,
    size: String,
    center: [i32; 2],
}

impl Screen {
    /// A screen of `viewport` pixels on display `:display_num`.
    pub(crate) fn new(display_num: u16, viewport: [u32; 2]) -> Self {
        let [width, height] = viewport;
        Self {
            display: format!(":{display_num}"),
            size: format!("{width}x{height}"),
            center: [
                i32::try_from(width / 2).unwrap_or(0),
                i32::try_from(height / 2).unwrap_or(0),
            ],
        }
    }

    /// The display name, such as `:93`.
    pub(crate) fn display(&self) -> &str {
        &self.display
    }

    /// Where the pointer starts.
    pub(crate) const fn center(&self) -> [i32; 2] {
        self.center
    }

    /// The displays to try, in order: only `display_num` when it is set.
    pub(crate) fn candidates(display_num: Option<u16>) -> RangeInclusive<u16> {
        display_num.map_or(FREE_DISPLAYS, |num| num..=num)
    }

    /// The command that starts an X server with a screen of `viewport` pixels on display
    /// `:display_num`. The server exits when the display is taken.
    ///
    /// `-displayfd` would pick a free display by itself, but a server started with it creates no
    /// lock file, so another server can take the same display while the session runs.
    pub(crate) fn server(display_num: u16, viewport: [u32; 2]) -> Command {
        let [width, height] = viewport;
        let mut command = Command::new("Xvfb");
        command
            .args([&format!(":{display_num}"), "-screen", "0"])
            .arg(format!("{width}x{height}x{SCREEN_DEPTH}"))
            .args(["-nolisten", "tcp"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Whether the process `pid` owns display `:display_num` and accepts connections on it.
    ///
    /// The lock file is what tells the session's own server from another one that already
    /// answers on that display.
    pub(crate) fn is_served_by(display_num: u16, pid: u32) -> bool {
        let owner = std::fs::read_to_string(format!("/tmp/.X{display_num}-lock"));
        owner.is_ok_and(|text| text.trim().parse() == Ok(pid))
            && UnixStream::connect(format!("/tmp/.X11-unix/X{display_num}")).is_ok()
    }

    /// The message for a server that ended without serving a display.
    pub(crate) fn no_display(display_num: Option<u16>) -> CaptureError {
        CaptureError::environment(display_num.map_or_else(
            || "Xvfb could not open any display".to_owned(),
            |num| {
                format!(
                    "Xvfb could not open display :{num}; it is probably in use (leave \
                     `display_num` unset to take a free one)"
                )
            },
        ))
    }

    /// `ffmpeg` arguments that read the display, up to the output file.
    ///
    /// `interactive` leaves stdin open so a recording can be told to quit with `q`.
    pub(crate) fn grab(&self, interactive: bool) -> Command {
        let mut command = crate::ffmpeg::command();
        if !interactive {
            command.arg("-nostdin");
        }
        command.args([
            "-loglevel",
            "error",
            "-y",
            "-f",
            "x11grab",
            "-video_size",
            &self.size,
        ]);
        if interactive {
            command.args(["-framerate", RECORDING_FRAMERATE]);
        }
        command.args(["-draw_mouse", "0", "-i", &self.display]);
        command
    }

    /// The command that moves the pointer to `at` and presses `button` `repeats` times.
    pub(crate) fn pointer(&self, at: [i32; 2], button: u8, repeats: u32) -> Command {
        let mut command = Command::new("python3");
        command
            .args(["-c", POINTER_SCRIPT])
            .args([at[0].to_string(), at[1].to_string()])
            .args([button.to_string(), repeats.to_string()])
            .env("DISPLAY", &self.display)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// The command that drags the left pointer button from `from` to `to` in `steps` moves.
    pub(crate) fn drag(&self, from: [i32; 2], to: [i32; 2], steps: u32) -> Command {
        let mut command = Command::new("python3");
        command
            .args(["-c", DRAG_SCRIPT])
            .args([
                from[0].to_string(),
                from[1].to_string(),
                to[0].to_string(),
                to[1].to_string(),
                steps.max(1).to_string(),
            ])
            .env("DISPLAY", &self.display)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// The pointer moves that carry out `action`, with the pointer now at `pointer`.
    ///
    /// # Errors
    ///
    /// For an action that needs a UI tree.
    pub(crate) fn moves(
        action: &UiAction,
        pointer: [i32; 2],
    ) -> Result<Vec<PointerMove>, CaptureError> {
        match action {
            UiAction::ClickAt { x, y } => Ok(vec![PointerMove::Input {
                at: [pixel(*x), pixel(*y)],
                button: BUTTON_LEFT,
                repeats: 1,
            }]),
            UiAction::Drag { from, to, steps } => Ok(vec![PointerMove::Drag {
                from: [pixel(from[0]), pixel(from[1])],
                to: [pixel(to[0]), pixel(to[1])],
                steps: steps.unwrap_or(DEFAULT_DRAG_STEPS).max(1),
            }]),
            UiAction::Swipe { from, to, .. } => Ok(vec![PointerMove::Drag {
                from: [pixel(from[0]), pixel(from[1])],
                to: [pixel(to[0]), pixel(to[1])],
                steps: DEFAULT_DRAG_STEPS,
            }]),
            UiAction::Scroll {
                target_id: None,
                dx,
                dy,
            } => Ok([
                (*dy, BUTTON_WHEEL_UP, BUTTON_WHEEL_DOWN),
                (*dx, BUTTON_WHEEL_LEFT, BUTTON_WHEEL_RIGHT),
            ]
            .into_iter()
            .filter_map(|(delta, negative, positive)| {
                let notches = pixel((delta.abs() / SCROLL_NOTCH_PX).ceil());
                (notches > 0).then(|| PointerMove::Input {
                    at: pointer,
                    button: if delta < 0.0 { negative } else { positive },
                    repeats: u32::try_from(notches).unwrap_or(0),
                })
            })
            .collect()),
            UiAction::WaitMs { ms } => Ok(vec![PointerMove::Pause { ms: *ms }]),
            _ => Err(CaptureError::environment(NO_UI_TREE_ACTION)),
        }
    }

    /// How long a wait lasts.
    ///
    /// # Errors
    ///
    /// For a condition that needs a UI tree.
    pub(crate) fn wait_ms(condition: &WaitCondition) -> Result<u64, CaptureError> {
        match condition {
            WaitCondition::Delay { ms } => Ok(*ms),
            WaitCondition::Visible { .. } | WaitCondition::Text { .. } => {
                Err(CaptureError::environment(NO_UI_TREE_WAIT))
            }
        }
    }

    /// The message for a pointer command that failed.
    pub(crate) fn pointer_failed(status: std::process::ExitStatus) -> CaptureError {
        CaptureError::environment(format!(
            "pointer input failed ({status}); it needs python3, libX11 and libXtst"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_display_is_the_only_one_tried() {
        assert_eq!(Screen::candidates(Some(72)), 72..=72);
        assert_eq!(Screen::candidates(None), FREE_DISPLAYS);
    }

    #[test]
    fn moves_maps_drag_and_swipe_to_pointer_drag() {
        let drag = Screen::moves(
            &UiAction::Drag {
                from: [10.0, 20.0],
                to: [110.0, 220.0],
                steps: Some(4),
            },
            [0, 0],
        )
        .unwrap();
        assert_eq!(
            drag,
            vec![PointerMove::Drag {
                from: [10, 20],
                to: [110, 220],
                steps: 4,
            }]
        );

        let swipe = Screen::moves(
            &UiAction::Swipe {
                from: [50.0, 300.0],
                to: [50.0, 80.0],
                duration_ms: Some(200),
            },
            [0, 0],
        )
        .unwrap();
        assert_eq!(
            swipe,
            vec![PointerMove::Drag {
                from: [50, 300],
                to: [50, 80],
                steps: DEFAULT_DRAG_STEPS,
            }]
        );
    }
}

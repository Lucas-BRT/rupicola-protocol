//! A virtual X display shared by the X11 and Wayland session backends: the commands that
//! start it and grab frames with `ffmpeg`, and the logic that turns a UI action into what the mouse
//! and keyboard do. The session in `common` runs them.

use crate::common::{keys, x11};
use crate::session::CaptureError;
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
const MAX_COORDINATE: f64 = 32_767.0;
/// X11 pointer buttons: left, right, and the four wheel directions.
pub(crate) const BUTTON_LEFT: u8 = 1;
pub(crate) const BUTTON_RIGHT: u8 = 3;
const BUTTON_WHEEL_UP: u8 = 4;
const BUTTON_WHEEL_DOWN: u8 = 5;
const BUTTON_WHEEL_LEFT: u8 = 6;
const BUTTON_WHEEL_RIGHT: u8 = 7;
const DEFAULT_DRAG_STEPS: u32 = 8;
const UNSUPPORTED_ACTION: &str = "the Linux desktop backends only do click, double-click, \
    right-click, hover, click-at, drag, swipe, scroll without a target, press-key, type-text without \
    a target and wait-ms";
/// A coordinate as a pixel the X server accepts.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is rounded and clamped to the X11 coordinate range first"
)]
fn pixel(value: f64) -> i16 {
    value.round().clamp(0.0, MAX_COORDINATE) as i16
}

/// The pixels of a straight way from `from` to `to` in `steps` moves, both ends included.
fn line(from: [f64; 2], to: [f64; 2], steps: u32) -> Vec<[i16; 2]> {
    let steps = steps.max(1);
    (0..=steps)
        .map(|step| {
            let done = f64::from(step) / f64::from(steps);
            [0, 1].map(|axis: usize| pixel(from[axis] + (to[axis] - from[axis]) * done))
        })
        .collect()
}

/// One thing a session does to the mouse or the keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Input {
    /// Moves to `at`, then presses `button` `repeats` times (0 = only move).
    Click {
        at: [i16; 2],
        button: u8,
        repeats: u32,
    },
    /// Holds the left button while the pointer goes through `path`.
    Drag { path: Vec<[i16; 2]> },
    /// Presses the keys that make `symbols` in turn, while those of `held` are down.
    Keys { symbols: Vec<u32>, held: Vec<u32> },
    /// Waits.
    Pause { ms: u64 },
}

/// A virtual screen: how to start it, grab it and act on it.
#[derive(Clone, Debug)]
pub(crate) struct Screen {
    display: String,
    size: String,
    center: [i16; 2],
}

impl Screen {
    /// A screen of `viewport` pixels on display `:display_num`.
    pub(crate) fn new(display_num: u16, viewport: [u32; 2]) -> Self {
        let [width, height] = viewport;
        Self {
            display: format!(":{display_num}"),
            size: format!("{width}x{height}"),
            center: [
                i16::try_from(width / 2).unwrap_or(0),
                i16::try_from(height / 2).unwrap_or(0),
            ],
        }
    }

    /// The display name, such as `:93`.
    pub(crate) fn display(&self) -> &str {
        &self.display
    }

    /// Where the pointer starts.
    pub(crate) const fn center(&self) -> [i16; 2] {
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

    /// The input that carries out `action`, with the pointer now at `pointer`.
    ///
    /// # Errors
    ///
    /// For an action the mouse and keyboard alone cannot do, or a key that does not exist.
    pub(crate) fn input(action: &UiAction, pointer: [i16; 2]) -> Result<Vec<Input>, CaptureError> {
        match action {
            UiAction::ClickAt { x, y } => Ok(vec![Input::Click {
                at: [pixel(*x), pixel(*y)],
                button: BUTTON_LEFT,
                repeats: 1,
            }]),
            UiAction::Drag { from, to, steps } => Ok(vec![Input::Drag {
                path: line(*from, *to, steps.unwrap_or(DEFAULT_DRAG_STEPS)),
            }]),
            UiAction::Swipe { from, to, .. } => Ok(vec![Input::Drag {
                path: line(*from, *to, DEFAULT_DRAG_STEPS),
            }]),
            UiAction::PressKey { key, modifiers } => Ok(vec![Input::Keys {
                symbols: vec![keys::x11_symbol(key)?],
                held: keys::modifiers(modifiers)?
                    .into_iter()
                    .map(keys::x11_symbol)
                    .collect::<Result<_, _>>()?,
            }]),
            UiAction::TypeText { target_id, text } if target_id.is_empty() => {
                let symbols = text.chars().map(|character| {
                    x11::symbol_of(character)
                        .ok_or_else(|| CaptureError::target(format!("no key writes {character:?}")))
                });
                Ok(vec![Input::Keys {
                    symbols: symbols.collect::<Result<_, _>>()?,
                    held: Vec::new(),
                }])
            }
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
                (notches > 0).then(|| Input::Click {
                    at: pointer,
                    button: if delta < 0.0 { negative } else { positive },
                    repeats: u32::try_from(notches).unwrap_or(0),
                })
            })
            .collect()),
            UiAction::WaitMs { ms } => Ok(vec![Input::Pause { ms: *ms }]),
            _ => Err(CaptureError::environment(UNSUPPORTED_ACTION)),
        }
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
    fn input_maps_drag_and_swipe_to_pointer_drag() {
        let drag = Screen::input(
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
            vec![Input::Drag {
                path: vec![[10, 20], [35, 70], [60, 120], [85, 170], [110, 220]],
            }]
        );

        let swipe = Screen::input(
            &UiAction::Swipe {
                from: [50.0, 300.0],
                to: [50.0, 80.0],
                duration_ms: Some(200),
            },
            [0, 0],
        )
        .unwrap();
        let [Input::Drag { path }] = &swipe[..] else {
            panic!("{swipe:?}");
        };
        assert_eq!(
            (path.first(), path.last()),
            (Some(&[50, 300]), Some(&[50, 80]))
        );
    }
}

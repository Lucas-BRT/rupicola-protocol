//! What the desktop backends share: what an action does to the mouse and the keyboard, and the
//! `ffmpeg` commands that grab the screen.

use crate::backend::encoder::{EVEN_SIZE, H264};
use crate::common::keys;
use crate::session::CaptureError;
use jacana_protocol::UiAction;
use std::path::Path;
use std::process::{Command, Stdio};

/// Frames per second of recorded clips.
const RECORDING_FRAMERATE: &str = "15";
/// Name of a clip while it is being recorded, before it has an id.
pub(crate) const RECORDING_FILE: &str = ".recording.mp4";
/// Pixels one scroll-wheel notch stands for.
const SCROLL_NOTCH_PX: f64 = 40.0;
/// Most notches one scroll may turn the wheel.
const MAX_NOTCHES: f64 = 1000.0;
const DEFAULT_DRAG_STEPS: u32 = 8;
const UNSUPPORTED_ACTION: &str = "the desktop backends only do click, double-click, \
    right-click, hover, click-at, drag, swipe, scroll without a target, press-key, type-text without \
    a target and wait-ms";

/// A place on screen, in logical units from its top left corner.
pub(crate) type Point = [f64; 2];

/// What a mouse can press. A notch of its wheel is a press too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Left,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

/// One thing a session does to the mouse or the keyboard.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Input {
    /// Moves to `at`, then presses `button` `repeats` times (0 = only move).
    Click {
        at: Point,
        button: Button,
        repeats: u32,
    },
    /// Holds the left button while the pointer goes through `path`.
    Drag { path: Vec<Point> },
    /// Types into whatever has the focus.
    Write { text: String },
    /// Presses `key`, a name or a character, while the modifier keys in `held` are down.
    Press {
        key: String,
        held: Vec<&'static str>,
    },
    /// Waits.
    Pause { ms: u64 },
}

impl Input {
    /// The input that carries out `action`, with the pointer now at `pointer`.
    ///
    /// # Errors
    ///
    /// For an action the mouse and keyboard alone cannot do, or a modifier that does not exist.
    pub(crate) fn of(action: &UiAction, pointer: Point) -> Result<Vec<Self>, CaptureError> {
        match action {
            UiAction::ClickAt { x, y } => Ok(vec![Self::Click {
                at: [*x, *y],
                button: Button::Left,
                repeats: 1,
            }]),
            UiAction::Drag { from, to, steps } => Ok(vec![Self::Drag {
                path: line(*from, *to, steps.unwrap_or(DEFAULT_DRAG_STEPS)),
            }]),
            UiAction::Swipe { from, to, .. } => Ok(vec![Self::Drag {
                path: line(*from, *to, DEFAULT_DRAG_STEPS),
            }]),
            UiAction::PressKey { key, modifiers } => Ok(vec![Self::Press {
                key: key.clone(),
                held: keys::modifiers(modifiers)?,
            }]),
            UiAction::TypeText { target_id, text } if target_id.is_empty() => {
                Ok(vec![Self::Write { text: text.clone() }])
            }
            UiAction::Scroll {
                target_id: None,
                dx,
                dy,
            } => Ok([
                (*dy, Button::WheelUp, Button::WheelDown),
                (*dx, Button::WheelLeft, Button::WheelRight),
            ]
            .into_iter()
            .map(|(delta, negative, positive)| Self::Click {
                at: pointer,
                button: if delta < 0.0 { negative } else { positive },
                repeats: notches(delta),
            })
            .filter(|input| !matches!(input, Self::Click { repeats: 0, .. }))
            .collect()),
            UiAction::WaitMs { ms } => Ok(vec![Self::Pause { ms: *ms }]),
            _ => Err(CaptureError::environment(UNSUPPORTED_ACTION)),
        }
    }
}

/// The places on a straight way from `from` to `to` in `steps` moves, both ends included.
fn line(from: Point, to: Point, steps: u32) -> Vec<Point> {
    let steps = steps.max(1);
    (0..=steps)
        .map(|step| {
            let done = f64::from(step) / f64::from(steps);
            [0, 1].map(|axis: usize| from[axis] + (to[axis] - from[axis]) * done)
        })
        .collect()
}

/// How many notches of the wheel scroll by `delta` pixels.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is a small whole number that is not negative"
)]
fn notches(delta: f64) -> u32 {
    (delta.abs() / SCROLL_NOTCH_PX).ceil().min(MAX_NOTCHES) as u32
}

/// The part of a screen a session captures, as `ffmpeg` reads it.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    /// The `ffmpeg` input device.
    pub(crate) device: &'static str,
    /// What the device calls the screen.
    pub(crate) screen: String,
    /// Pixels captured, from the top left corner.
    pub(crate) size: [u32; 2],
}

impl Source {
    /// The command that writes one frame to `png`.
    pub(crate) fn screenshot(&self, png: &Path) -> Command {
        let mut command = self.grab(&["-nostdin"], &[]);
        command.args(["-frames:v", "1"]).arg(png);
        command
    }

    /// The command that records into `mp4` until it reads a `q`.
    pub(crate) fn record(&self, mp4: &Path) -> Command {
        let mut command = self.grab(&[], &["-framerate", RECORDING_FRAMERATE]);
        command
            .args(["-vf", EVEN_SIZE])
            .args(H264)
            .args(["-movflags", "+faststart"])
            .arg(mp4)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        command
    }

    /// `ffmpeg` with its `global` options and the screen as its input, read with `options`.
    fn grab(&self, global: &[&str], options: &[&str]) -> Command {
        let [width, height] = self.size;
        let mut command = crate::ffmpeg::command();
        command
            .args(global)
            .args(["-loglevel", "error", "-y", "-f", self.device])
            .args(["-video_size", &format!("{width}x{height}")])
            .args(options)
            .args(["-draw_mouse", "0", "-i", &self.screen]);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_and_swipe_hold_the_button_along_a_line() {
        let drag = UiAction::Drag {
            from: [10.0, 20.0],
            to: [110.0, 220.0],
            steps: Some(4),
        };
        let path = [[10, 20], [35, 70], [60, 120], [85, 170], [110, 220]];
        assert_eq!(
            Input::of(&drag, [0.0, 0.0]).unwrap(),
            vec![Input::Drag {
                path: path.map(|at| at.map(f64::from)).to_vec(),
            }]
        );

        let swipe = UiAction::Swipe {
            from: [50.0, 300.0],
            to: [50.0, 80.0],
            duration_ms: Some(200),
        };
        let swipe = Input::of(&swipe, [0.0, 0.0]).unwrap();
        let [Input::Drag { path }] = &swipe[..] else {
            panic!("{swipe:?}");
        };
        assert_eq!(
            (path.first(), path.last()),
            (Some(&[50.0, 300.0]), Some(&[50.0, 80.0]))
        );
    }

    #[test]
    fn a_scroll_turns_the_wheel_where_the_pointer_is() {
        let scroll = |dx, dy| {
            let action = UiAction::Scroll {
                target_id: None,
                dx,
                dy,
            };
            Input::of(&action, [7.0, 8.0]).unwrap()
        };
        let turn = |button, repeats| Input::Click {
            at: [7.0, 8.0],
            button,
            repeats,
        };
        assert_eq!(scroll(0.0, 0.0), []);
        assert_eq!(scroll(0.0, 41.0), [turn(Button::WheelDown, 2)]);
        assert_eq!(
            scroll(-40.0, -1.0),
            [turn(Button::WheelUp, 1), turn(Button::WheelLeft, 1)]
        );
    }
}

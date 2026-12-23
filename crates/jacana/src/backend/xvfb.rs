//! The virtual X display that the X11 and Wayland session backends run on.

use crate::backend::desktop::Source;
use crate::session::CaptureError;
use std::ops::RangeInclusive;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};

/// Milliseconds between looks at a starting Xvfb, and how many looks it gets.
pub(crate) const XVFB_POLL_MS: u64 = 20;
pub(crate) const XVFB_POLLS: u32 = 500;
/// Displays tried when the backend names none: above those desktops and nested servers take.
const FREE_DISPLAYS: RangeInclusive<u16> = 100..=999;
/// Colour depth of the virtual screen, in bits.
const SCREEN_DEPTH: u32 = 24;
/// A virtual screen: how to start it.
#[derive(Clone, Debug)]
pub(crate) struct Screen {
    display: String,
    size: [u32; 2],
}

impl Screen {
    /// A screen of `viewport` pixels on display `:display_num`.
    pub(crate) fn new(display_num: u16, viewport: [u32; 2]) -> Self {
        Self {
            display: format!(":{display_num}"),
            size: viewport,
        }
    }

    /// The display name, such as `:93`.
    pub(crate) fn display(&self) -> &str {
        &self.display
    }

    /// What `ffmpeg` captures of the screen.
    pub(crate) fn source(&self) -> Source {
        Source {
            device: "x11grab",
            screen: self.display.clone(),
            size: self.size,
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_display_is_the_only_one_tried() {
        assert_eq!(Screen::candidates(Some(72)), 72..=72);
        assert_eq!(Screen::candidates(None), FREE_DISPLAYS);
    }
}

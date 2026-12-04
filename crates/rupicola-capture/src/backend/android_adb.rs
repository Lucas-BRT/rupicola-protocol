use std::path::Path;
use std::process::{Command, Stdio};

pub(crate) const ADB: &str = "adb";
/// Where the device keeps a recording until it is pulled.
const REMOTE_RECORDING: &str = "/sdcard/rupicola-walkthrough.mp4";
/// Longest clip `screenrecord` allows, in seconds.
const MAX_RECORDING_SECONDS: &str = "180";
/// Signal that makes `screenrecord` finish and close its file.
const INTERRUPT_SIGNAL: &str = "-2";
/// Program on the device that is asked to stop.
const SCREENRECORD: &str = "screenrecord";
/// Milliseconds the device gets to write the end of a recording after the interrupt.
pub(crate) const RECORDING_FLUSH_MS: u64 = 500;
/// `uiautomator dump` fails while the screen is still animating, so it is tried again.
pub(crate) const DUMP_ATTEMPTS: u32 = 3;
/// Milliseconds between two tries of the dump.
pub(crate) const DUMP_RETRY_MS: u64 = 400;
/// Where `uiautomator dump` writes when it is asked to use the terminal: the XML comes back
/// on stdout and nothing is left on the device.
const DUMP_TO_TERMINAL: &str = "/dev/tty";

/// Mobile Android capture backend over `adb` (`screencap` + `screenrecord`).
///
/// It captures whatever the device shows; the session's target is not launched.
#[derive(Clone, Debug, Default)]
pub struct AndroidAdbBackend {
    /// Optional device serial (`adb -s <serial>`).
    pub serial: Option<String>,
}

impl AndroidAdbBackend {
    /// `adb`, aimed at the configured device, with its output discarded.
    fn adb(&self) -> Command {
        let mut command = Command::new(ADB);
        if let Some(ref serial) = self.serial {
            command.args(["-s", serial]);
        }
        command.stdout(Stdio::null()).stderr(Stdio::null());
        command
    }

    /// Asks whether a device is attached; stdout and stderr are left to the caller.
    pub(crate) fn get_state(&self) -> Command {
        let mut command = self.adb();
        command
            .arg("get-state")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Takes a screenshot; the PNG comes on stdout.
    pub(crate) fn screencap(&self) -> Command {
        let mut command = self.adb();
        command
            .args(["exec-out", "screencap", "-p"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Dumps the view hierarchy; the XML comes on stdout, after whatever the device prints.
    pub(crate) fn ui_dump(&self) -> Command {
        let mut command = self.adb();
        command
            .args(["exec-out", "uiautomator", "dump", DUMP_TO_TERMINAL])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Asks the screen's density.
    pub(crate) fn density(&self) -> Command {
        let mut command = self.adb();
        command
            .args(["shell", "wm", "density"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Taps at physical pixel coordinates `(x, y)` on the device.
    pub(crate) fn tap(&self, x: i32, y: i32) -> Command {
        let mut command = self.adb();
        command.args(["shell", "input", "tap", &x.to_string(), &y.to_string()]);
        command
    }

    /// Swipes from `from` to `to` in physical pixel coordinates over `duration_ms`.
    pub(crate) fn swipe(&self, from: [i32; 2], to: [i32; 2], duration_ms: u64) -> Command {
        let mut command = self.adb();
        command.args([
            "shell",
            "input",
            "swipe",
            &from[0].to_string(),
            &from[1].to_string(),
            &to[0].to_string(),
            &to[1].to_string(),
            &duration_ms.to_string(),
        ]);
        command
    }

    /// Records the screen until interrupted.
    pub(crate) fn record(&self) -> Command {
        let mut command = self.adb();
        command.args([
            "shell",
            SCREENRECORD,
            "--time-limit",
            MAX_RECORDING_SECONDS,
            REMOTE_RECORDING,
        ]);
        command
    }

    /// Interrupts the recording so the device closes its file.
    pub(crate) fn stop_record(&self) -> Command {
        let mut command = self.adb();
        command.args(["shell", "pkill", INTERRUPT_SIGNAL, SCREENRECORD]);
        command
    }

    /// Copies the recording to `local`.
    pub(crate) fn pull(&self, local: &Path) -> Command {
        let mut command = self.adb();
        command.args(["pull", REMOTE_RECORDING]).arg(local);
        command
    }

    /// Deletes the recording from the device.
    pub(crate) fn remove(&self) -> Command {
        let mut command = self.adb();
        command.args(["shell", "rm", "-f", REMOTE_RECORDING]);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_and_swipe_commands_format_adb_input_arguments() {
        let backend = AndroidAdbBackend {
            serial: Some("emulator-5554".to_owned()),
        };
        let tap_args: Vec<_> = backend
            .tap(120, 340)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            tap_args,
            ["-s", "emulator-5554", "shell", "input", "tap", "120", "340"]
        );

        let swipe_args: Vec<_> = backend
            .swipe([100, 800], [100, 200], 300)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            swipe_args,
            [
                "-s",
                "emulator-5554",
                "shell",
                "input",
                "swipe",
                "100",
                "800",
                "100",
                "200",
                "300"
            ]
        );
    }
}

use crate::session::{CaptureError, Target};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(crate) const ADB: &str = "adb";
/// What an app started from the home screen answers to.
const LAUNCHER_CATEGORY: &str = "android.intent.category.LAUNCHER";
/// Where the device keeps a recording until it is pulled.
const REMOTE_RECORDING: &str = "/sdcard/jacana-walkthrough.mp4";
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
/// The target's command is a package, such as `org.example.app`, or one of its activities,
/// such as `org.example.app/.MainActivity`. The session launches it and stops it at the end. An
/// empty command captures whatever the device shows.
///
/// Coordinates are logical (density-independent) units, like the bounds of the UI tree.
#[derive(Clone, Debug)]
pub struct AndroidAdbBackend {
    /// The `adb` program.
    pub adb: PathBuf,
    /// Optional device serial (`adb -s <serial>`).
    pub serial: Option<String>,
}

impl Default for AndroidAdbBackend {
    fn default() -> Self {
        Self {
            adb: PathBuf::from(ADB),
            serial: None,
        }
    }
}

/// The app a session launches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct App {
    package: String,
    activity: Option<String>,
}

impl App {
    /// The app `target` names; none for what the screen already shows.
    ///
    /// # Errors
    ///
    /// A target error for a name Android would not accept. The name reaches a shell on the
    /// device, so nothing else may pass.
    pub(crate) fn of(target: &Target) -> Result<Option<Self>, CaptureError> {
        let name = match target {
            Target::App(name) => name,
            Target::Screen => return Ok(None),
            other => return Err(other.refused("an app or the screen of a device")),
        };
        let valid = |name: &str| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_'))
        };
        let (package, activity) = match name.split_once('/') {
            Some((package, activity)) => (package, Some(activity)),
            None => (name.as_str(), None),
        };
        if !valid(package) || !activity.is_none_or(valid) {
            return Err(CaptureError::target(format!(
                "'{name}' is not an Android package or package/activity"
            )));
        }
        Ok(Some(Self {
            package: package.to_owned(),
            activity: activity.map(str::to_owned),
        }))
    }
}

impl AndroidAdbBackend {
    /// Starts `app` and brings it to the front; what went wrong comes on stdout or stderr.
    pub(crate) fn launch(&self, app: &App) -> Command {
        let mut command = self.adb();
        if let Some(activity) = &app.activity {
            let component = format!("{}/{activity}", app.package);
            command.args(["shell", "am", "start", "-W", "-n", &component]);
        } else {
            command.args(["shell", "monkey", "-p", &app.package]);
            command.args(["-c", LAUNCHER_CATEGORY, "1"]);
        }
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }

    /// Stops every process of `app`.
    pub(crate) fn stop(&self, app: &App) -> Command {
        let mut command = self.adb();
        command.args(["shell", "am", "force-stop", &app.package]);
        command
    }

    /// `adb`, aimed at the configured device, with its output discarded.
    fn adb(&self) -> Command {
        let mut command = Command::new(&self.adb);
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

    /// Presses the keys `codes` name, together when there are several (Android 13 or later).
    pub(crate) fn press(&self, codes: &[String]) -> Command {
        let mut command = self.adb();
        let input = if codes.len() > 1 {
            "keycombination"
        } else {
            "keyevent"
        };
        command.args(["shell", "input", input]).args(codes);
        command
    }

    /// Types `text`, printable ASCII, into what has the focus.
    pub(crate) fn text(&self, text: &str) -> Command {
        // What follows `shell` goes through a shell on the device, and `input` reads `%s` as a
        // space.
        let quoted = text.replace('\'', r"'\''").replace(' ', "%s");
        let mut command = self.adb();
        command.args(["shell", "input", "text", &format!("'{quoted}'")]);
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
            ..AndroidAdbBackend::default()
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

    #[test]
    fn text_is_quoted_for_the_shell_of_the_device() {
        let command = AndroidAdbBackend::default().text("it's; $HOME");
        assert_eq!(
            command.get_args().last().and_then(|text| text.to_str()),
            Some(r"'it'\''s;%s$HOME'")
        );
    }

    #[test]
    fn only_android_names_reach_the_device_shell() {
        let app = |command: &str| App::of(&Target::App(command.to_owned()));
        assert_eq!(App::of(&Target::Screen).unwrap(), None);
        assert!(App::of(&Target::url("https://example.com")).is_err());
        assert_eq!(
            app("org.example.app/.Main_2").unwrap(),
            Some(App {
                package: "org.example.app".to_owned(),
                activity: Some(".Main_2".to_owned()),
            })
        );
        for refused in [
            "",
            "a b",
            "app;reboot",
            "$(reboot)",
            "app/",
            "/x",
            "a/b/c",
            "-p",
        ] {
            assert!(app(refused).is_err(), "{refused}");
        }
    }
}

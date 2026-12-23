use crate::session::Environment;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Opens the URL the plan names. Chrome (seen in 159) otherwise asks for a public `http://` page
/// over HTTPS, and refuses it when the site has none.
const KEEP_HTTP: &str = "--disable-features=HttpsUpgrades,HttpsFirstBalancedModeAutoEnable";
/// Sends what is for the machine's own addresses through the proxy too.
const PROXY_EVERYTHING: &str = "--proxy-bypass-list=<-loopback>";
/// The file of a profile that sets its preferences.
pub(crate) const PREFERENCES_FILE: &str = "Default/Preferences";
/// Keep `WebRTC` from going around the proxy. There is an option for it too, with another name in
/// each version, and Edge 86 ignores it.
pub(crate) const PROXIED_PREFERENCES: &str =
    r#"{"webrtc":{"ip_handling_policy":"disable_non_proxied_udp"}}"#;
/// The shell that gives the browser its pipes.
#[cfg(unix)]
const SHELL: &str = "sh";
/// `--remote-debugging-pipe` reads commands from descriptor 3 and writes replies to
/// descriptor 4, and a plain pipe has only stdin and stdout. The shell moves the session's two
/// pipes onto 3 and 4 and gives the browser nothing on 0 and 1.
#[cfg(unix)]
const PIPE_SCRIPT: &str = r#"exec "$0" "$@" 3<&0 4>&1 0</dev/null 1>/dev/null"#;

/// Environment variables checked before scanning `PATH` for a Chromium-family browser.
pub(crate) const CHROMIUM_ENV_VARS: [&str; 2] = ["JACANA_CHROMIUM_BIN", "CHROME_BIN"];

/// Chromium-family programs tried, in order, when looking for a browser.
pub(crate) const BROWSER_CANDIDATES: [&str; 10] = [
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "chrome",
    "brave",
    "brave-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
    "vivaldi",
];
/// Where browsers are installed on macOS, which leaves them out of `PATH`.
const MACOS_PATHS: [&str; 4] = [
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
];
/// Folders programs are installed in on Windows, by the variable that names each.
const WINDOWS_FOLDERS: [&str; 3] = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"];
/// Where browsers are inside those folders. Windows comes with the last one.
const WINDOWS_PATHS: [&str; 4] = [
    r"Google\Chrome\Application\chrome.exe",
    r"Chromium\Application\chrome.exe",
    r"BraveSoftware\Brave-Browser\Application\brave.exe",
    r"Microsoft\Edge\Application\msedge.exe",
];

/// Where installers leave Chromium-family browsers on systems that keep them out of `PATH`, the
/// preferred ones first.
pub(crate) fn browser_paths() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        return MACOS_PATHS.map(PathBuf::from).to_vec();
    }
    if !cfg!(windows) {
        return Vec::new();
    }
    let folders = WINDOWS_FOLDERS.map(std::env::var_os);
    WINDOWS_PATHS
        .iter()
        .flat_map(|path| {
            let folders = folders.iter().flatten();
            folders.map(move |folder| Path::new(folder).join(path))
        })
        .collect()
}

/// Web capture backend that drives an installed Chromium-family browser directly.
///
/// On Unix it talks to the headless browser over `--remote-debugging-pipe`. Elsewhere it launches
/// the browser with `--remote-debugging-port=0` and drives the Chrome `DevTools` Protocol over a
/// local `WebSocket` connection.
#[derive(Clone, Debug)]
pub struct CdpBackend {
    pub browser_bin: PathBuf,
    pub no_sandbox: bool,
}

impl CdpBackend {
    /// Returns the first non-empty browser path configured via `JACANA_CHROMIUM_BIN` or `CHROME_BIN`.
    #[must_use]
    pub(crate) fn env_browser_bin() -> Option<PathBuf> {
        CHROMIUM_ENV_VARS
            .into_iter()
            .filter_map(std::env::var_os)
            .find(|value| !value.is_empty())
            .map(PathBuf::from)
    }

    /// Creates a CDP backend targeting `browser_bin` with Chromium's sandbox enabled.
    #[must_use]
    pub fn new(browser_bin: impl Into<PathBuf>) -> Self {
        Self {
            browser_bin: browser_bin.into(),
            no_sandbox: false,
        }
    }

    /// Configures whether `--no-sandbox` is passed to the browser process.
    #[must_use]
    pub const fn with_no_sandbox(mut self, no_sandbox: bool) -> Self {
        self.no_sandbox = no_sandbox;
        self
    }

    /// The command that starts the browser with its `DevTools` protocol transport, a fresh
    /// profile in `profile`, and a blank page. With a `proxy`, nothing leaves the browser any
    /// other way.
    pub(crate) fn launch(
        &self,
        environment: &Environment,
        profile: &Path,
        proxy: Option<SocketAddr>,
    ) -> Command {
        let [width, height] = environment.viewport;
        #[cfg(unix)]
        let mut command = {
            let mut cmd = Command::new(SHELL);
            cmd.arg("-c").arg(PIPE_SCRIPT).arg(&self.browser_bin);
            cmd
        };
        #[cfg(not(unix))]
        let mut command = Command::new(&self.browser_bin);

        command.args([
            "--headless=new",
            KEEP_HTTP,
            "--disable-gpu",
            "--hide-scrollbars",
            "--no-first-run",
            "--no-default-browser-check",
            "--force-color-profile=srgb",
        ]);
        #[cfg(unix)]
        command.arg("--remote-debugging-pipe");
        #[cfg(not(unix))]
        command.arg("--remote-debugging-port=0");

        if self.no_sandbox {
            command.arg("--no-sandbox");
        }
        if let Some(proxy) = proxy {
            command
                .arg(PROXY_EVERYTHING)
                .arg(format!("--proxy-server={proxy}"));
        }
        command
            .arg(format!("--window-size={width},{height}"))
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank");

        #[cfg(unix)]
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(not(unix))]
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        command
    }
}

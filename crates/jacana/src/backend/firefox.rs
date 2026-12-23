use crate::session::{ColorScheme, Environment};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Names the Firefox to run, before `PATH` is searched.
const FIREFOX_ENV_VAR: &str = "JACANA_FIREFOX_BIN";
/// Firefox programs tried, in order, when looking for one.
pub(crate) const FIREFOX_CANDIDATES: [&str; 5] = [
    "firefox",
    "firefox-esr",
    "firefox-developer-edition",
    "firefox-nightly",
    "librewolf",
];
/// Where Firefox is installed on systems that leave it out of `PATH`.
pub(crate) const FIREFOX_PATHS: [&str; 2] = [
    "/Applications/Firefox.app/Contents/MacOS/firefox",
    r"C:\Program Files\Mozilla Firefox\firefox.exe",
];
/// The file of a profile that sets its preferences.
pub(crate) const PREFERENCES_FILE: &str = "user.js";
/// The file of a profile with the styles it adds to every page.
pub(crate) const STYLES_FILE: &str = "chrome/userContent.css";
/// Scrollbars fade in and out on their own time; the Chromium backend has none either.
pub(crate) const STYLES: &str = "* { scrollbar-width: none !important; }";

/// Preferences of every session, on top of the ones Firefox sets itself while it is automated.
const PREFERENCES: &[(&str, &str)] = &[
    // Opens the URL the plan names: `http://` pages stay on HTTP, as in the Chromium backend.
    ("dom.security.https_first", "false"),
    ("dom.security.https_first_schemeless", "false"),
    ("dom.security.https_only_mode", "false"),
    // No requests of the browser's own.
    ("browser.chrome.site_icons", "false"),
    ("network.captive-portal-service.enabled", "false"),
    ("network.connectivity-service.enabled", "false"),
    ("app.normandy.enabled", "false"),
    ("app.update.auto", "false"),
    ("datareporting.policy.dataSubmissionEnabled", "false"),
    // Nothing on screen but the page, with the same colors on every machine.
    ("browser.aboutwelcome.enabled", "false"),
    ("browser.shell.checkDefaultBrowser", "false"),
    ("gfx.color_management.force_srgb", "true"),
    // A key that scrolls has scrolled when the next step looks, as in the Chromium backend.
    ("general.smoothScroll", "false"),
    (
        "toolkit.legacyUserProfileCustomizations.stylesheets",
        "true",
    ),
];

/// Preferences that leave the proxy as the only way out.
const PROXIED: &[(&str, &str)] = &[
    ("network.proxy.type", "1"),
    ("network.proxy.no_proxies_on", "\"\""),
    ("network.proxy.allow_hijacking_localhost", "true"),
    ("network.proxy.allow_bypass", "false"),
    ("network.proxy.failover_direct", "false"),
    // These talk over UDP, which the proxy does not carry.
    ("media.peerconnection.enabled", "false"),
    ("network.webtransport.enabled", "false"),
    ("network.http.http3.enable", "false"),
];

/// Web capture backend that drives an installed Firefox over `WebDriver` `BiDi`, with no driver
/// program in between.
#[derive(Clone, Debug)]
pub struct FirefoxBackend {
    pub browser_bin: PathBuf,
}

impl FirefoxBackend {
    /// Creates a backend that runs `browser_bin`.
    #[must_use]
    pub fn new(browser_bin: impl Into<PathBuf>) -> Self {
        Self {
            browser_bin: browser_bin.into(),
        }
    }

    /// The Firefox `JACANA_FIREFOX_BIN` names, if any.
    pub(crate) fn env_browser_bin() -> Option<PathBuf> {
        std::env::var_os(FIREFOX_ENV_VAR)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }

    /// The command that starts the browser headless with the protocol on a free port and the
    /// profile in `profile`.
    pub(crate) fn launch(&self, profile: &Path) -> Command {
        let mut command = Command::new(&self.browser_bin);
        command
            .args(["--headless", "--no-remote", "--profile"])
            .arg(profile)
            .args(["--remote-debugging-port", "0", "about:blank"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// The preferences that make pages look as `environment` says. With a `proxy`, nothing
    /// leaves the browser any other way.
    pub(crate) fn preferences(environment: &Environment, proxy: Option<SocketAddr>) -> String {
        let mut script = String::new();
        let mut set = |name: &str, value: &str| {
            let _ = writeln!(script, "user_pref(\"{name}\", {value});");
        };
        for (name, value) in PREFERENCES {
            set(name, value);
        }
        // Without a scheme, Firefox would follow the desktop it runs on.
        let dark = environment.color_scheme == Some(ColorScheme::Dark);
        let scheme = if dark { "0" } else { "1" };
        set("layout.css.prefers-color-scheme.content-override", scheme);
        let reduced = if environment.reduced_motion { "1" } else { "0" };
        set("ui.prefersReducedMotion", reduced);
        if let Some(locale) = &environment.locale {
            let locale = serde_json::Value::from(locale.as_str()).to_string();
            set("intl.accept_languages", &locale);
        }
        if let Some(proxy) = proxy {
            for (name, value) in PROXIED {
                set(name, value);
            }
            for protocol in ["http", "ssl"] {
                let name = format!("network.proxy.{protocol}");
                set(&name, &format!("\"{}\"", proxy.ip()));
                set(&format!("{name}_port"), &proxy.port().to_string());
            }
        }
        script
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_follow_the_environment() {
        let mut environment = Environment::new([320, 240]);
        let plain = FirefoxBackend::preferences(&environment, None);
        assert!(plain.contains("content-override\", 1);"));
        environment.color_scheme = Some(ColorScheme::Dark);
        environment.reduced_motion = true;
        environment.locale = Some("pt\"-BR".to_owned());
        let set = FirefoxBackend::preferences(&environment, None);
        assert!(set.contains("content-override\", 0);"));
        assert!(set.contains("prefersReducedMotion\", 1);"));
        assert!(set.contains(r#""intl.accept_languages", "pt\"-BR");"#));
    }
}

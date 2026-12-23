//! Where a test keeps what it captured.
//!
//! By default a test captures into a temporary directory and removes it. With
//! `JACANA_KEEP_CAPTURES` set to a directory, each test keeps its files in a folder of its
//! own there, so a person can look at what was captured.

#![allow(
    dead_code,
    reason = "every test binary compiles this module and uses only part of it"
)]

use serde::Serialize;
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

/// Pause between accepts while the test server waits for a connection.
const ACCEPT_POLL: Duration = Duration::from_millis(10);

/// The environment variable that turns keeping on.
const KEEP_ENV: &str = "JACANA_KEEP_CAPTURES";

/// The directory captures are kept in, when keeping is on.
fn keep_root() -> Option<PathBuf> {
    std::env::var_os(KEEP_ENV)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// An empty directory for the test called `name` to capture into.
pub fn out_dir(name: &str) -> PathBuf {
    let dir = keep_root().map_or_else(
        || std::env::temp_dir().join(format!("jacana-{name}")),
        |root| root.join(name),
    );
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// Writes `value` as pretty JSON next to the captures when they are kept; otherwise nothing.
pub fn keep_json(dir: &Path, file: &str, value: &impl Serialize) {
    if keep_root().is_some() {
        let _ = fs::create_dir_all(dir);
        if let Ok(text) = serde_json::to_string_pretty(value) {
            let _ = fs::write(dir.join(file), text);
        }
    }
}

/// Removes `dir` unless captures are being kept.
pub fn finish(dir: &Path) {
    if keep_root().is_none() {
        let _ = fs::remove_dir_all(dir);
    }
}

/// Serves the CRUD example until the returned flag is set.
pub fn serve_example() -> (String, Arc<AtomicBool>) {
    serve_app("tasks")
}

/// Serves the page of one of `examples/apps/medium` until the returned flag is set.
pub fn serve_app(name: &str) -> (String, Arc<AtomicBool>) {
    let page = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../examples/apps/medium/{name}/html/index.html"));
    let (url, stop) = serve(move |_| fs::read_to_string(&page).ok());
    (format!("{url}index.html"), stop)
}

/// Serves what `page` gives for a path until the returned flag is set.
///
/// Each connection has a thread of its own: a browser opens some that it may never use, and one
/// of those would keep the others waiting.
pub fn serve(
    page: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
) -> (String, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let page = Arc::new(page);
    thread::spawn(move || {
        while !flag.load(Ordering::Relaxed) {
            if let Ok((stream, _)) = listener.accept() {
                let page = Arc::clone(&page);
                thread::spawn(move || answer(stream, page.as_ref()));
            } else {
                thread::sleep(ACCEPT_POLL);
            }
        }
    });
    (url, stop)
}

/// Answers the request on `stream`, if one comes.
fn answer(mut stream: TcpStream, page: &dyn Fn(&str) -> Option<String>) {
    // On Windows it does not wait for data otherwise, as the listener it came from.
    let _ = stream.set_nonblocking(false);
    let mut buffer = [0_u8; 1024];
    let read = stream.read(&mut buffer).unwrap_or_default();
    if read == 0 {
        return;
    }
    let request = String::from_utf8_lossy(&buffer[..read]);
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let (status, body) = match page(path) {
        Some(body) => ("200 OK", body),
        None => ("404 Not Found", String::new()),
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

/// Names the backends whose tests must run, separated by commas: a missing program fails them
/// instead of skipping them.
const REQUIRE_ENV: &str = "JACANA_REQUIRE_BACKENDS";

/// Says that a test of `backend` does not run because of `why`.
///
/// # Panics
///
/// When `JACANA_REQUIRE_BACKENDS` lists `backend`.
pub fn skip(backend: &str, why: &str) {
    let required = std::env::var(REQUIRE_ENV).unwrap_or_default();
    assert!(
        !required.split(',').any(|name| name.trim() == backend),
        "{why}, and {REQUIRE_ENV} lists {backend}"
    );
    eprintln!("SKIPPED ({backend}): {why}");
}

/// Whether `tool` is on `PATH`.
pub fn available(tool: &str) -> bool {
    std::process::Command::new("which")
        .arg(tool)
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Whether every one of `tools` is on `PATH`; says what is missing otherwise.
pub fn has_tools(backend: &str, tools: &[&str]) -> bool {
    let missing: Vec<_> = tools.iter().filter(|tool| !available(tool)).collect();
    if missing.is_empty() {
        return true;
    }
    skip(backend, &format!("missing {missing:?}"));
    false
}

/// Whether a GTK 4 application written in Python can run here and show its tree.
pub fn has_desktop(backend: &str, tools: &[&str]) -> bool {
    if !has_tools(backend, tools) || !has_tools(backend, &["dbus-daemon", "python3"]) {
        return false;
    }
    let ready = std::process::Command::new("/usr/bin/python3")
        .args(["-c", "import gi; gi.require_version('Gtk', '4.0'); gi.require_version('Atspi', '2.0'); from gi.repository import Gtk, Atspi"])
        .output()
        .is_ok_and(|output| output.status.success());
    if !ready {
        skip(backend, "missing GTK 4 or AT-SPI for Python");
    }
    ready
}

/// Whether an application can be captured on this Windows desktop.
#[cfg(windows)]
pub fn has_windows_desktop() -> bool {
    let reports = jacana::probe_environment();
    let ready = reports
        .iter()
        .any(|report| report.id == "windows-desktop" && report.available);
    if !ready {
        skip("windows", "no ffmpeg");
    }
    ready
}

/// The Chromium-family browser to test with, unless none is installed.
pub fn chromium() -> Option<jacana::CdpBackend> {
    let found = jacana::CdpBackend::discover();
    if found.is_none() {
        skip("cdp", "no Chromium-family browser");
    }
    found
}

/// The Firefox to test with, unless none is installed.
pub fn firefox() -> Option<jacana::FirefoxBackend> {
    let found = jacana::FirefoxBackend::discover();
    if found.is_none() {
        skip("firefox", "no Firefox");
    }
    found
}

/// Makes a test per browser of each function that takes a backend.
#[macro_export]
macro_rules! in_every_browser {
    ($($scenario:ident),+ $(,)?) => {
        mod chromium {
            $(#[test]
            fn $scenario() {
                if let Some(backend) = $crate::support::chromium() {
                    super::$scenario(&backend);
                }
            })+
        }

        mod firefox {
            $(#[test]
            fn $scenario() {
                if let Some(backend) = $crate::support::firefox() {
                    super::$scenario(&backend);
                }
            })+
        }
    };
}

//! What a page sees and shows in a session, in every browser.

#[macro_use]
mod support;

use jacana::{
    CaptureBackend, run_plan,
    session::{Environment, NetworkPolicy, Plan, Step, Target, UiTreeMode, WaitCondition},
};
use jacana_protocol::{CoordinateSpace, UiAction};
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::process::Command;

in_every_browser!(
    gestures_reach_the_page_as_a_person_makes_them,
    a_dropped_session_leaves_nothing_behind,
    click_activates_delegated_and_normal_navigation_links,
    settles_cross_document_view_transition_before_next_click,
    supports_actions_wait_and_full_page,
    keeps_recording_compositor_frames_while_waiting_for_text,
    key_presses_type_move_focus_and_submit,
    clip_keeps_the_static_tail_until_the_recording_stops,
    records_video_clip,
    reports_effective_environment_and_hidpi_snapshot_scale,
    text_selector_skips_hidden_and_script_elements_and_matches_case_insensitively,
    applies_environment_zoom_timezone_and_locale,
    clicks_navigate_the_authenticated_local_panel_when_configured,
);

/// Chromium sends each frame its compositor shows, and none while nothing moves.
mod chromium_frames {
    #[test]
    fn records_compositor_frames_at_the_requested_interval_during_actions() {
        if let Some(backend) = crate::support::chromium() {
            super::records_compositor_frames_at_the_requested_interval_during_actions(&backend);
        }
    }

    #[test]
    fn warns_when_idle_page_falls_below_requested_fps() {
        if let Some(backend) = crate::support::chromium() {
            super::warns_when_idle_page_falls_below_requested_fps(&backend);
        }
    }
}

const VIEWPORT_HEIGHT: u32 = 600;
const PNG_IHDR_HEIGHT_OFFSET: usize = 20;
/// How long the static-tail test records a page that never changes.
const STATIC_TAIL_MS: u64 = 800;

const HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Test</title></head>
<body style="margin:0;height:1800px;">
  <button id="toggle" onclick="document.getElementById('status').textContent='clicked'">Toggle</button>
  <input id="name" type="text" />
  <div id="status">idle</div>
</body>
</html>"#;

const ANIMATED_HTML: &str = r#"<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    #box { width: 40px; height: 40px; background: red; transition: transform 800ms linear; }
    #box.moved { transform: translateX(400px); }
  </style>
</head>
<body>
  <button id="move" onclick="document.getElementById('box').classList.add('moved')">Move</button>
  <div id="box"></div>
</body>
</html>"#;

const NAVIGATION_HTML: &str = r##"<!doctype html>
<html>
<head><meta charset="utf-8"><title>navigation</title></head>
<body>
  <style>
    @view-transition { navigation: auto; }
    .button { display: inline-flex; min-height: 32px; padding: 4px 11px; transition: transform 100ms, border-color 140ms; }
    .button:active { transform: translateY(1px); }
  </style>
  <a id="spa" data-spa href="/spa">Client route</a>
  <a id="normal" class="button primary" href="/next">Document route</a>
  <p id="status">waiting</p>
  <script>
    document.addEventListener("click", (event) => {
      if (event.defaultPrevented || event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
      const link = event.target.closest("a[data-spa]");
      if (!link) return;
      event.preventDefault();
      document.querySelector("#status").textContent = `trusted:${event.isTrusted}:button:${event.button}`;
      history.pushState({}, "", link.href);
    });
  </script>
</body>
</html>"##;

const NAVIGATION_RESULT_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>navigation result</title></head>
<body><main id="next-page">Document navigation completed</main></body>
</html>"#;

const TRANSITION_SOURCE_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>transition source</title>
<style>
  @view-transition { navigation: auto; }
  ::view-transition-old(root), ::view-transition-new(root) { animation-duration: 500ms; }
</style></head>
<body><a id="dashboard-link" href="/dashboard">Dashboard</a></body>
</html>"#;

const TRANSITION_DASHBOARD_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>transition dashboard</title>
<style>
  @view-transition { navigation: auto; }
  ::view-transition-old(root), ::view-transition-new(root) { animation-duration: 500ms; }
</style></head>
<body><main><a id="projects-link" href="/projects">Projects</a></main></body>
</html>"#;

const TRANSITION_PROJECTS_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>transition projects</title></head>
<body><main id="projects-done">Projects route completed</main></body>
</html>"#;

/// Whether missing tools (like `ffmpeg` / `ffprobe`) are a failure instead of a skip.
fn deps_required() -> bool {
    std::env::var_os("JACANA_REQUIRE_DEPS").is_some_and(|value| !value.is_empty())
}

fn require_tool(tool: &str) -> bool {
    if Command::new(tool).arg("-version").output().is_ok() {
        return true;
    }
    assert!(
        !deps_required(),
        "required tool `{tool}` is missing, and JACANA_REQUIRE_DEPS is set"
    );
    eprintln!("SKIP: `{tool}` is not installed");
    false
}

fn png_height(path: &std::path::Path) -> u32 {
    let bytes = std::fs::read(path).unwrap();
    let slice = &bytes[PNG_IHDR_HEIGHT_OFFSET..PNG_IHDR_HEIGHT_OFFSET + 4];
    u32::from_be_bytes(slice.try_into().unwrap())
}

fn serve_html() -> (String, std::thread::JoinHandle<()>) {
    serve_page(HTML)
}

fn serve_page(html: &'static str) -> (String, std::thread::JoinHandle<()>) {
    serve_pages(vec![("/", html)])
}

/// Asks for something while the plan waits, and says whether it came during the wait.
#[cfg(unix)]
const FETCH_DURING_DELAY_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Fetch during a delay</title></head>
<body>
  <p id="data">none</p><p id="private">none</p>
  <script>
    const report = (id, text) => { document.getElementById(id).textContent = text; };
    setTimeout(() => {
      const asked = performance.now();
      const speed = () => (performance.now() - asked < 1000 ? "at once" : "late");
      fetch("/data").then(() => report("data", `data ${speed()}`));
      fetch("http://127.0.0.1:9/").catch(() => report("private", `refused ${speed()}`));
    }, 100);
  </script>
</body>
</html>"#;

/// The network policy decides on each request of the page, also while the plan only waits.
/// `through` is the backend that runs the program it gets, `fixtures/<script>` in front of
/// `browser`.
#[cfg(unix)]
fn answers_requests_of_the_page_during_a_delay<B: CaptureBackend>(
    script: &str,
    browser: &std::path::Path,
    through: impl Fn(std::path::PathBuf) -> B,
) {
    /// Public, so the policy lets it through; the proxy keeps it on this machine.
    const PUBLIC_URL: &str = "http://1.1.1.1/";
    /// Longer than the second the page calls late.
    const DELAY_MS: u64 = 2_000;

    let (url, _srv) = serve_pages(vec![("/", FETCH_DURING_DELAY_HTML), ("/data", "data")]);
    let out = support::out_dir(&format!("delay-test-{script}"));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    // Copied, not written: running a file this process has open for writing fails.
    let wrapper = out.join("browser");
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    std::fs::copy(fixtures.join(script), &wrapper).unwrap();
    std::fs::set_permissions(
        &wrapper,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    std::fs::write(
        out.join("browser.conf"),
        format!(
            "browser='{}'\nproxy='{}'\n",
            browser.display(),
            url.trim_end_matches('/')
        ),
    )
    .unwrap();
    let backend = through(wrapper);

    let mut environment = Environment::new([800, VIEWPORT_HEIGHT]);
    environment.warmup_ms = 0;
    environment.network_policy = NetworkPolicy::PublicOnly;
    let shows = |text: &str| Step::Wait {
        condition: WaitCondition::Text {
            text: text.to_owned(),
        },
    };
    let plan = Plan {
        target: Target::url(PUBLIC_URL),
        environment,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Delay { ms: DELAY_MS },
            },
            shows("data at once"),
            shows("refused at once"),
        ],
        allow_degraded: false,
    };
    run_plan(&backend, &plan, &out.join("capture")).unwrap();
    let _ = std::fs::remove_dir_all(&out);
}

#[cfg(unix)]
#[test]
fn chromium_answers_requests_of_the_page_during_a_delay() {
    if let Some(found) = support::chromium() {
        answers_requests_of_the_page_during_a_delay(
            "proxied_chromium.sh",
            &found.browser_bin,
            jacana::CdpBackend::new,
        );
    }
}

#[cfg(unix)]
#[test]
fn firefox_answers_requests_of_the_page_during_a_delay() {
    if let Some(found) = support::firefox() {
        answers_requests_of_the_page_during_a_delay(
            "proxied_firefox.sh",
            &found.browser_bin,
            jacana::FirefoxBackend::new,
        );
    }
}

fn serve_pages(pages: Vec<(&'static str, &'static str)>) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut s = stream;
            let mut buf = [0u8; 1024];
            let read = s.read(&mut buf).unwrap_or_default();
            let request = String::from_utf8_lossy(&buf[..read]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            // A proxy is asked for the whole URL.
            let path = path
                .strip_prefix("http://")
                .and_then(|rest| rest.find('/').map(|at| &rest[at..]))
                .unwrap_or(path);
            let html = pages
                .iter()
                .find_map(|(route, body)| (*route == path).then_some(*body))
                .unwrap_or("<!doctype html><title>Not found</title>");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            let _ = s.write_all(resp.as_bytes());
        }
    });
    (format!("http://127.0.0.1:{port}/"), handle)
}

fn click_activates_delegated_and_normal_navigation_links(backend: &dyn CaptureBackend) {
    let (url, _srv) = serve_pages(vec![
        ("/", NAVIGATION_HTML),
        ("/next", NAVIGATION_RESULT_HTML),
    ]);
    let out = support::out_dir(&format!("{}-navigation-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=#spa".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Text {
                    text: "trusted:true:button:0".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=#normal".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=#next-page".to_owned(),
                },
            },
            Step::Checkpoint {
                id: "after-navigation".to_owned(),
                full_page: false,
            },
        ],
        allow_degraded: false,
    };

    let bundle = run_plan(backend, &plan, &out).unwrap();
    assert_eq!(bundle.checkpoints.len(), 1);
    let _ = std::fs::remove_dir_all(&out);
}

fn settles_cross_document_view_transition_before_next_click(backend: &dyn CaptureBackend) {
    let (url, _srv) = serve_pages(vec![
        ("/", TRANSITION_SOURCE_HTML),
        ("/dashboard", TRANSITION_DASHBOARD_HTML),
        ("/projects", TRANSITION_PROJECTS_HTML),
    ]);
    let out = support::out_dir(&format!("{}-view-transition-settle-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;
    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=#dashboard-link".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=#projects-link".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=#projects-done".to_owned(),
                },
            },
        ],
        allow_degraded: false,
    };
    run_plan(backend, &plan, &out).unwrap();
    let _ = std::fs::remove_dir_all(&out);
}

fn clicks_navigate_the_authenticated_local_panel_when_configured(backend: &dyn CaptureBackend) {
    let (Ok(panel_url), Ok(handle), Ok(password)) = (
        std::env::var("RUPICOLA_PANEL_URL"),
        std::env::var("RUPICOLA_DEMO_HANDLE"),
        std::env::var("RUPICOLA_DEMO_PASSWORD"),
    ) else {
        return;
    };
    let out = support::out_dir(&format!("{}-panel-navigation-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let mut env = Environment::new([1280, 800]);
    env.warmup_ms = 1200;
    env.network_policy = NetworkPolicy::Unrestricted;
    let plan = Plan {
        target: Target::url(format!("{panel_url}/login")),
        environment: env,
        steps: vec![
            Step::Action {
                action: UiAction::TypeText {
                    target_id: "css=#handle".to_owned(),
                    text: handle,
                },
            },
            Step::Action {
                action: UiAction::TypeText {
                    target_id: "css=#password".to_owned(),
                    text: password,
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=button[type=\"submit\"]".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=a.button.primary[href=\"/projects\"]".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=a.button.primary[href=\"/projects\"]".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=main#main .project-index".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=a.project-card".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=a[aria-label=\"Fixes\"]".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=a[aria-label=\"Fixes\"]".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=a[aria-label=\"Fixes\"][aria-current=\"page\"]".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=a[aria-label=\"Problems\"]".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=a[aria-label=\"Problems\"][aria-current=\"page\"]".to_owned(),
                },
            },
        ],
        allow_degraded: false,
    };

    run_plan(backend, &plan, &out).unwrap();
    let _ = std::fs::remove_dir_all(&out);
}

fn supports_actions_wait_and_full_page(backend: &dyn CaptureBackend) {
    let (url, _srv) = serve_html();
    let out = support::out_dir(&format!("{}-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.ui_tree = UiTreeMode::Full;
    env.network_policy = NetworkPolicy::Unrestricted;

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=#toggle".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=#toggle".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::TypeText {
                    target_id: "css=#name".to_owned(),
                    text: "alice".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::ScrollToEnd { target_id: None },
            },
            Step::Checkpoint {
                id: "full".to_owned(),
                full_page: true,
            },
        ],
        allow_degraded: false,
    };

    let bundle = run_plan(backend, &plan, &out).unwrap();
    assert_eq!(bundle.checkpoints.len(), 1);
    let cp = &bundle.checkpoints[0];
    assert!(
        png_height(&cp.png) > VIEWPORT_HEIGHT,
        "expected full_page screenshot height > {VIEWPORT_HEIGHT}, got {}",
        png_height(&cp.png)
    );
    let snap = cp.snapshot.as_ref().unwrap();
    let status = snap.find_by_id("status").unwrap();
    assert_eq!(status.label.as_deref(), Some("clicked"));
    let input = snap.find_by_id("name").unwrap();
    assert_eq!(input.value.as_deref(), Some("alice"));
    let _ = std::fs::remove_dir_all(&out);
}

/// At most one in this many raw frames may be dropped by the recording throttle.
const MAX_JITTER_DROP_DIVISOR: usize = 10;

fn records_compositor_frames_at_the_requested_interval_during_actions(
    backend: &dyn CaptureBackend,
) {
    if !require_tool("ffprobe") {
        return;
    }

    let (url, _srv) = serve_page(ANIMATED_HTML);
    let out = support::out_dir(&format!("{}-screencast-interval-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;
    env.frame_interval_ms = Some(16);

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=#move".to_owned(),
                },
            },
            Step::StartRecording,
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=#move".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Delay { ms: 1_000 },
            },
            Step::StopRecording {
                id: "animated-transition".to_owned(),
            },
        ],
        allow_degraded: false,
    };

    let bundle = run_plan(backend, &plan, &out).unwrap();
    let clip = &bundle.clips[0];
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(&clip.mp4)
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "ffprobe failed: {}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let frames = String::from_utf8(probe.stdout)
        .unwrap()
        .trim()
        .parse::<usize>()
        .unwrap();
    let telemetry = clip
        .telemetry
        .as_ref()
        .expect("a clip should include frame telemetry");
    assert!(
        (telemetry.encoded_frames..=telemetry.encoded_frames + 1).contains(&frames),
        "expected ffprobe frame count ({frames}) to match encoded_frames ({})",
        telemetry.encoded_frames
    );
    // Compositor timestamp jitter can put two frames closer than the interval, so a few
    // drops are expected. A broken throttle drops about every other frame.
    assert!(
        telemetry.dropped_frames * MAX_JITTER_DROP_DIVISOR <= telemetry.raw_frames,
        "too many 60 Hz compositor frames dropped at interval_ms=16, telemetry: {telemetry:?}"
    );
    assert_eq!(
        telemetry.raw_frames,
        telemetry.dropped_frames + telemetry.encoded_frames,
        "every raw frame should be either encoded or dropped, telemetry: {telemetry:?}"
    );
    assert!(
        telemetry.raw_frames >= 45 && frames >= 45,
        "expected >= 45 compositor frames during 800ms animation at interval_ms=16, got raw={}, encoded={frames}, telemetry={telemetry:?}",
        telemetry.raw_frames
    );
    assert!(
        telemetry.max_raw_gap_ms.is_some_and(|gap| gap <= 80.0),
        "expected dense compositor cadence without large stalls (max_raw_gap_ms <= 80.0), got {telemetry:?}"
    );
    assert!(
        telemetry.effective_fps > 0.0,
        "expected positive effective_fps, got {telemetry:?}"
    );
    let _ = std::fs::remove_dir_all(&out);
}

/// A page that animates all the time and shows `ready` after 1.2 s.
const ANIMATED_THEN_READY_HTML: &str = r#"<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    #box { width: 40px; height: 40px; background: red; animation: slide 1s linear infinite alternate; }
    @keyframes slide { to { transform: translateX(400px); } }
  </style>
</head>
<body>
  <div id="box"></div>
  <div id="status">loading</div>
  <script>setTimeout(() => { document.getElementById('status').textContent = 'ready'; }, 1200);</script>
</body>
</html>"#;

fn keeps_recording_compositor_frames_while_waiting_for_text(backend: &dyn CaptureBackend) {
    if !require_tool("ffmpeg") {
        return;
    }

    let (url, _srv) = serve_page(ANIMATED_THEN_READY_HTML);
    let out = support::out_dir(&format!("{}-wait-for-frames-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;
    env.frame_interval_ms = Some(16);

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::StartRecording,
            Step::Wait {
                condition: WaitCondition::Text {
                    text: "ready".to_owned(),
                },
            },
            Step::StopRecording {
                id: "wait-for-text".to_owned(),
            },
        ],
        allow_degraded: false,
    };

    let bundle = run_plan(backend, &plan, &out).unwrap();
    let telemetry = bundle.clips[0]
        .telemetry
        .as_ref()
        .expect("a clip should include frame telemetry");
    // Polling for the text takes about a second. Frames must keep being read and
    // acknowledged meanwhile, so the animation is sampled at its own rate, not at the
    // polling rate (about 10 per second).
    // Firefox has no stream of frames, and takes longer to make each.
    let (least_frames, longest_gap) = if backend.id() == "web-firefox" {
        (25, 150.0)
    } else {
        (40, 80.0)
    };
    assert!(
        telemetry.raw_frames >= least_frames,
        "expected >= {least_frames} frames while waiting for text, got {telemetry:?}"
    );
    assert!(
        telemetry
            .max_raw_gap_ms
            .is_some_and(|gap| gap <= longest_gap),
        "expected no stall over {longest_gap} ms while waiting for text, got {telemetry:?}"
    );
    let _ = std::fs::remove_dir_all(&out);
}

/// A form that reports what the keyboard did to it in `#status`.
const KEYBOARD_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>keyboard</title></head>
<body>
  <form id="form">
    <input id="first" onfocus="say('focus:first')" oninput="say('typed:' + this.value)">
    <input id="second" onfocus="say('focus:second')">
    <button type="submit">Go</button>
  </form>
  <div id="status">idle</div>
  <script>
    function say(text) { document.getElementById('status').textContent = text; }
    document.getElementById('form').addEventListener('submit', (event) => {
      event.preventDefault();
      say('submitted');
    });
  </script>
</body>
</html>"#;

fn press(key: &str) -> Step {
    Step::Action {
        action: UiAction::PressKey {
            key: key.to_owned(),
            modifiers: Vec::new(),
        },
    }
}

fn expect_text(text: &str) -> Step {
    Step::Wait {
        condition: WaitCondition::Text {
            text: text.to_owned(),
        },
    }
}

fn key_presses_type_move_focus_and_submit(backend: &dyn CaptureBackend) {
    let (url, _srv) = serve_page(KEYBOARD_HTML);
    let out = support::out_dir(&format!("{}-keyboard-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=#first".to_owned(),
                },
            },
            expect_text("focus:first"),
            // A printable key must type its character.
            press("x"),
            expect_text("typed:x"),
            // Tab must move the focus on.
            press("Tab"),
            expect_text("focus:second"),
            // Enter must submit the form.
            press("Enter"),
            expect_text("submitted"),
        ],
        allow_degraded: false,
    };

    run_plan(backend, &plan, &out).expect("typing, Tab and Enter should each have their effect");
    let _ = std::fs::remove_dir_all(&out);
}

fn warns_when_idle_page_falls_below_requested_fps(backend: &dyn CaptureBackend) {
    if !require_tool("ffprobe") {
        return;
    }

    let (url, _srv) = serve_html();
    let out = support::out_dir(&format!("{}-low-fps-warning-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;
    env.frame_interval_ms = Some(16);

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=#toggle".to_owned(),
                },
            },
            Step::StartRecording,
            Step::Wait {
                condition: WaitCondition::Delay { ms: 600 },
            },
            Step::StopRecording {
                id: "idle-clip".to_owned(),
            },
        ],
        allow_degraded: false,
    };

    let bundle = run_plan(backend, &plan, &out).unwrap();
    let clip = &bundle.clips[0];
    let telemetry = clip
        .telemetry
        .as_ref()
        .expect("a clip should include frame telemetry");
    assert!(
        telemetry.effective_fps < 30.0,
        "expected idle page effective_fps < 30.0, got {telemetry:?}"
    );
    assert!(
        bundle
            .warnings
            .iter()
            .any(|warning| warning.contains("idle-clip") && warning.contains("below requested")),
        "expected low-FPS warning in bundle.warnings, got {:?}",
        bundle.warnings
    );
    let _ = std::fs::remove_dir_all(&out);
}

fn clip_keeps_the_static_tail_until_the_recording_stops(backend: &dyn CaptureBackend) {
    if !require_tool("ffprobe") {
        return;
    }

    let (url, _srv) = serve_html();
    let out = support::out_dir(&format!("{}-static-tail-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=#toggle".to_owned(),
                },
            },
            Step::StartRecording,
            Step::Wait {
                condition: WaitCondition::Delay { ms: STATIC_TAIL_MS },
            },
            Step::StopRecording {
                id: "static-tail".to_owned(),
            },
        ],
        allow_degraded: false,
    };

    let bundle = run_plan(backend, &plan, &out).unwrap();
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(&bundle.clips[0].mp4)
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "ffprobe failed: {}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let seconds: f64 = String::from_utf8(probe.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // The page is static, so the browser sends a first frame and then nothing. The clip
    // must still last about as long as the recording, not just one default hold.
    #[allow(clippy::cast_precision_loss)]
    let wanted = STATIC_TAIL_MS as f64 / 1000.0 * 0.8;
    assert!(
        seconds >= wanted,
        "expected a clip of at least {wanted:.2} s for a {STATIC_TAIL_MS} ms recording, got {seconds:.2} s"
    );
    let _ = std::fs::remove_dir_all(&out);
}

fn records_video_clip(backend: &dyn CaptureBackend) {
    let (url, _srv) = serve_html();
    let out = support::out_dir(&format!("{}-video-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=#toggle".to_owned(),
                },
            },
            Step::StartRecording,
            Step::Action {
                action: UiAction::Click {
                    target_id: "css=#toggle".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::WaitMs { ms: 160 },
            },
            Step::StopRecording {
                id: "toggle-transition".to_owned(),
            },
        ],
        allow_degraded: false,
    };

    let bundle = run_plan(backend, &plan, &out).unwrap();
    assert_eq!(bundle.clips.len(), 1);
    let clip = &bundle.clips[0];
    assert_eq!(clip.id, "toggle-transition");
    assert!(
        std::fs::metadata(&clip.mp4).unwrap().len() > 0,
        "expected non-empty MP4 clip at {}",
        clip.mp4.display()
    );
    let _ = std::fs::remove_dir_all(&out);
}

fn reports_effective_environment_and_hidpi_snapshot_scale(backend: &dyn CaptureBackend) {
    let (url, _srv) = serve_html();
    let out = support::out_dir(&format!("{}-effective-env-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.scale = 2.0;
    env.warmup_ms = 0;
    env.ui_tree = UiTreeMode::Full;
    env.network_policy = NetworkPolicy::Unrestricted;

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "css=#toggle".to_owned(),
                },
            },
            Step::Checkpoint {
                id: "hidpi".to_owned(),
                full_page: false,
            },
        ],
        allow_degraded: false,
    };

    let bundle = run_plan(backend, &plan, &out).unwrap();
    let effective = bundle
        .effective_environment
        .as_ref()
        .expect("a web backend must report EffectiveEnvironment");
    assert_eq!(effective.backend, backend.id());
    assert!(effective.renderer.is_some());
    assert!(effective.renderer_version.is_some());
    assert!((effective.scale - 2.0).abs() < f64::EPSILON);
    assert_eq!(effective.viewport, [800, VIEWPORT_HEIGHT]);

    let snap = bundle.checkpoints[0]
        .snapshot
        .as_ref()
        .expect("checkpoint must include UiSnapshot");
    assert_eq!(snap.coordinate_space, CoordinateSpace::Viewport);
    assert_eq!(snap.effective_scale_factor, Some(2.0));
    assert!((snap.effective_scale() - 2.0).abs() < f64::EPSILON);

    let _ = std::fs::remove_dir_all(&out);
}

fn text_selector_skips_hidden_and_script_elements_and_matches_case_insensitively(
    backend: &dyn CaptureBackend,
) {
    let html = r#"<!doctype html>
<html>
<body>
  <div style="display:none">Save</div>
  <div style="visibility:hidden">Save</div>
  <div><button id="real-save" onclick="document.getElementById('out').textContent='Saved!'">Save</button></div>
  <p id="out">Idle</p>
  <script>const decoy = "Save";</script>
</body>
</html>"#;

    let (url, _srv) = serve_page(html);
    let out = support::out_dir(&format!("{}-text-visibility-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([640, 480]);
    env.warmup_ms = 0;
    env.network_policy = NetworkPolicy::Unrestricted;

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Visible {
                    target_id: "text=save".to_owned(),
                },
            },
            Step::Action {
                action: UiAction::Click {
                    target_id: "text=save".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Text {
                    text: "saved!".to_owned(),
                },
            },
        ],
        allow_degraded: false,
    };

    run_plan(backend, &plan, &out).unwrap();
    let _ = std::fs::remove_dir_all(&out);
}

fn applies_environment_zoom_timezone_and_locale(backend: &dyn CaptureBackend) {
    let html = r#"<!doctype html>
<html>
<body>
  <div id="tz"></div>
  <script>
    const shown = Intl.DateTimeFormat().resolvedOptions();
    document.getElementById('tz').textContent = `${shown.timeZone} ${shown.locale}`;
  </script>
</body>
</html>"#;

    let (url, _srv) = serve_page(html);
    let out = support::out_dir(&format!("{}-zoom-timezone-test", backend.id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();

    let mut env = Environment::new([800, VIEWPORT_HEIGHT]);
    env.warmup_ms = 0;
    env.zoom = Some(1.25);
    env.timezone = Some("UTC".to_owned());
    env.locale = Some("pt-BR".to_owned());
    env.network_policy = NetworkPolicy::Unrestricted;

    let plan = Plan {
        target: Target::url(url),
        environment: env,
        steps: vec![
            Step::Wait {
                condition: WaitCondition::Text {
                    text: "UTC pt-BR".to_owned(),
                },
            },
            Step::Checkpoint {
                id: "zoom-tz".to_owned(),
                full_page: false,
            },
        ],
        allow_degraded: false,
    };

    run_plan(backend, &plan, &out).unwrap();
    let _ = std::fs::remove_dir_all(&out);
}

/// Tells what the pointer and the fingers did, in `#log`.
const GESTURES_HTML: &str = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Gestures</title></head>
<body style="margin:0">
  <div id="pad" style="width:400px;height:300px;touch-action:none"></div>
  <p id="log"></p>
  <script>
    const pad = document.getElementById('pad');
    const log = (text) => { document.getElementById('log').textContent = text; };
    // Letting go of a drag is a click too.
    pad.addEventListener('click', (event) => moves || log(`click ${event.detail} at ${event.clientX},${event.clientY}`));
    let from, moves = 0;
    pad.addEventListener('mousedown', (event) => { from = event.clientX; moves = 0; });
    pad.addEventListener('mousemove', (event) => { if (event.buttons === 1) moves += 1; });
    pad.addEventListener('mouseup', (event) => { if (moves) log(`dragged ${event.clientX - from}`); });
    const fingers = new Map();
    let most = 0;
    const spread = () => {
      const [a, b] = [...fingers.values()];
      return b === undefined ? a : Math.abs(a - b);
    };
    pad.addEventListener('pointerdown', (event) => {
      if (event.pointerType !== 'touch') return;
      fingers.set(event.pointerId, event.clientX);
      most = Math.max(most, fingers.size);
    });
    pad.addEventListener('pointermove', (event) => {
      if (fingers.has(event.pointerId)) fingers.set(event.pointerId, event.clientX);
    });
    pad.addEventListener('pointerup', (event) => {
      if (!fingers.has(event.pointerId)) return;
      if (fingers.size === most) log(`${most} finger, ${Math.round(spread())}`);
      fingers.delete(event.pointerId);
      if (!fingers.size) most = 0;
    });
  </script>
</body>
</html>"#;

fn gestures_reach_the_page_as_a_person_makes_them(backend: &dyn CaptureBackend) {
    let (url, _srv) = serve_page(GESTURES_HTML);
    let out = support::out_dir(&format!("{}-gestures", backend.id()));
    let mut environment = Environment::new([800, VIEWPORT_HEIGHT]);
    environment.warmup_ms = 0;
    environment.timeout_ms = Some(5000);
    let act = |action| Step::Action { action };
    let click = || act(UiAction::ClickAt { x: 20.0, y: 30.0 });
    let steps = vec![
        // Two actions are two clicks, however soon one follows the other.
        click(),
        expect_text("click 1 at 20,30"),
        click(),
        expect_text("click 1 at 20,30"),
        act(UiAction::DoubleClick {
            target_id: "pad".to_owned(),
        }),
        expect_text("click 2 at 200,150"),
        act(UiAction::Drag {
            from: [50.0, 50.0],
            to: [150.0, 60.0],
            steps: Some(5),
        }),
        expect_text("dragged 100"),
        act(UiAction::Swipe {
            from: [50.0, 50.0],
            to: [250.0, 50.0],
            duration_ms: Some(100),
        }),
        expect_text("1 finger, 250"),
        act(UiAction::Pinch {
            center: [200.0, 100.0],
            scale: 2.0,
            duration_ms: Some(100),
        }),
        expect_text("2 finger, 200"),
    ];
    let plan = Plan {
        target: Target::url(url),
        environment,
        steps,
        allow_degraded: false,
    };
    run_plan(backend, &plan, &out).unwrap();
    support::finish(&out);
}

fn a_dropped_session_leaves_nothing_behind(backend: &dyn CaptureBackend) {
    let (url, _srv) = serve_html();
    let out = support::out_dir(&format!("{}-dropped", backend.id()));
    let mut environment = Environment::new([800, VIEWPORT_HEIGHT]);
    environment.warmup_ms = 0;
    let session = backend
        .start(&Target::url(url), &environment, &out)
        .unwrap();
    assert!(std::fs::read_dir(&out).unwrap().count() > 0);
    drop(session);
    let left: Vec<_> = std::fs::read_dir(&out).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
    support::finish(&out);
}

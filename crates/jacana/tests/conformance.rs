//! What every backend owes its users: an action or wait it declares works and is seen by the
//! application, and one it does not declare is refused.

mod support;
#[cfg(windows)]
#[path = "fixtures/win32_app.rs"]
mod win32_app;

use jacana::session::{Capabilities, Capability, Environment, Plan, Step, Target, WaitCondition};
use jacana::{CaptureBackend, run_plan};
use jacana_protocol::{UiAction, WidgetKind};
use std::path::Path;

const VIEWPORT: [u32; 2] = [400, 300];
/// Longest a wait may take, in milliseconds. It also bounds the start of the target, and a cold
/// browser on a CI runner takes a while.
const TIMEOUT_MS: u64 = 30_000;
/// The page the web backends show; it behaves like `fixtures/gtk4_app.py`.
const PAGE: &str = "data:text/html,<body style='margin:0;height:2000px'>\
    <button id=go onmouseenter=\"s.textContent='hovered'\" onclick=\"s.textContent='clicked'\" \
    ondblclick=\"s.textContent='double-clicked'\" \
    oncontextmenu=\"s.textContent='right-clicked';return false\">Go</button>\
    <p id=s>idle</p><input id=field oninput=\"s.textContent=this.value\">";

/// The application a backend shows, and what its widgets are called there.
struct Fixture {
    target: Target,
    button: &'static str,
    field: &'static str,
}

impl Fixture {
    fn page() -> Self {
        Self {
            target: Target::url(PAGE),
            button: "go",
            field: "field",
        }
    }

    #[cfg(unix)]
    fn gtk4() -> Self {
        Self {
            target: Target::program(
                "/usr/bin/python3",
                &[&format!(
                    "{}/tests/fixtures/gtk4_app.py",
                    env!("CARGO_MANIFEST_DIR")
                )],
            ),
            button: "Go",
            field: "field",
        }
    }

    #[cfg(windows)]
    fn win32() -> Self {
        Self {
            target: win32_app::target(),
            button: "Go",
            field: "field",
        }
    }

    /// Built in `out` by the compiler that comes with the .NET Framework, as every Windows does.
    #[cfg(windows)]
    fn wpf(out: &Path) -> Self {
        const FRAMEWORK: &str = r"Microsoft.NET\Framework64\v4.0.30319";
        std::fs::create_dir_all(out).unwrap();
        let source = out.join("wpf_app.cs");
        std::fs::write(&source, include_str!("fixtures/wpf_app.cs")).unwrap();
        let app = out.join("wpf_app.exe");
        let folder = Path::new(&std::env::var_os("windir").unwrap()).join(FRAMEWORK);
        let built = std::process::Command::new(folder.join("csc.exe"))
            .args(["/nologo", "/target:winexe"])
            .arg(format!("/lib:{}", folder.join("WPF").display()))
            .args(
                ["WindowsBase", "PresentationCore", "PresentationFramework"]
                    .map(|name| format!("/reference:{name}.dll")),
            )
            .arg("/reference:System.Xaml.dll")
            .arg(format!("/out:{}", app.display()))
            .arg(&source)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&built.stdout);
        assert!(built.status.success(), "{said}");
        Self {
            target: Target::program(app.to_str().unwrap(), &[]),
            button: "Go",
            field: "field",
        }
    }

    /// One step of every kind but checkpoints and recordings.
    fn every_step(&self) -> Vec<Step> {
        let button = || self.button.to_owned();
        let field = || self.field.to_owned();
        let actions = [
            UiAction::WaitMs { ms: 1 },
            UiAction::ClickAt { x: 5.0, y: 5.0 },
            UiAction::Drag {
                from: [5.0, 200.0],
                to: [50.0, 210.0],
                steps: Some(2),
            },
            UiAction::Swipe {
                from: [5.0, 200.0],
                to: [50.0, 210.0],
                duration_ms: Some(50),
            },
            UiAction::Scroll {
                target_id: None,
                dx: 0.0,
                dy: 40.0,
            },
            UiAction::ScrollTo {
                target_id: None,
                x: 0.0,
                y: 0.0,
            },
            UiAction::Hover {
                target_id: button(),
            },
            UiAction::Click {
                target_id: button(),
            },
            UiAction::DoubleClick {
                target_id: button(),
            },
            UiAction::RightClick {
                target_id: button(),
            },
            UiAction::Focus { target_id: field() },
            UiAction::TypeText {
                target_id: field(),
                text: "a".to_owned(),
            },
            UiAction::TypeText {
                target_id: String::new(),
                text: "b".to_owned(),
            },
            UiAction::PressKey {
                key: "Tab".to_owned(),
                modifiers: Vec::new(),
            },
            UiAction::Scroll {
                target_id: Some(button()),
                dx: 0.0,
                dy: 1.0,
            },
            UiAction::ScrollIntoView {
                target_id: button(),
            },
            UiAction::ScrollToEnd { target_id: None },
            UiAction::Pinch {
                center: [100.0, 100.0],
                scale: 1.1,
                duration_ms: Some(50),
            },
        ];
        let waits = [
            WaitCondition::Delay { ms: 1 },
            WaitCondition::Visible {
                target_id: button(),
            },
            WaitCondition::Text {
                text: "Go".to_owned(),
            },
        ];
        actions
            .into_iter()
            .map(|action| Step::Action { action })
            .chain(waits.map(|condition| Step::Wait { condition }))
            .collect()
    }

    fn environment() -> Environment {
        let mut environment = Environment::new(VIEWPORT);
        environment.timeout_ms = Some(TIMEOUT_MS);
        environment
    }

    /// Tries every step in one session, whatever the backend declares.
    fn declares_what_it_does(&self, backend: &dyn CaptureBackend, out: &Path) {
        let mut session = backend
            .start(&self.target, &Self::environment(), out)
            .unwrap();
        // The application may still be opening its window.
        session
            .wait_for(&WaitCondition::Visible {
                target_id: self.button.to_owned(),
            })
            .unwrap();
        for step in self.every_step() {
            let declared = backend.capabilities().missing(step.needs()).is_empty();
            let outcome = match &step {
                Step::Action { action } => session.perform(action),
                Step::Wait { condition } => session.wait_for(condition),
                other => unreachable!("{other:?} is not tried here"),
            };
            assert_eq!(
                declared,
                outcome.is_ok(),
                "{} declares {declared} for {step:?}, which ended with {outcome:?}",
                backend.id()
            );
        }
        let observed = session.observe();
        assert_eq!(
            backend.capabilities().contains(Capability::UiTree),
            observed.is_ok(),
            "{} ended with {observed:?}",
            backend.id()
        );
        if let Ok(tree) = observed {
            assert!(
                tree.flatten_boxes()
                    .iter()
                    .any(|widget| widget.kind == WidgetKind::Button)
            );
        }
        session.finish().unwrap();
    }

    /// Checks that the application sees what is done to its button.
    fn sees_the_pointer(&self, backend: &dyn CaptureBackend, out: &Path) {
        let capabilities = backend.capabilities();
        let target_id = || self.button.to_owned();
        let saw = |text: &str| Step::Wait {
            condition: WaitCondition::Text {
                text: text.to_owned(),
            },
        };
        let steps = [
            (
                UiAction::Hover {
                    target_id: target_id(),
                },
                "hovered",
            ),
            (
                UiAction::Click {
                    target_id: "kind=button[name=\"Go\"]".to_owned(),
                },
                "clicked",
            ),
            (
                UiAction::DoubleClick {
                    target_id: "text=Go".to_owned(),
                },
                "double-clicked",
            ),
            (
                UiAction::RightClick {
                    target_id: target_id(),
                },
                "right-clicked",
            ),
        ];
        let plan = Plan {
            target: self.target.clone(),
            environment: Self::environment(),
            steps: std::iter::once(saw("idle"))
                .chain(
                    steps
                        .map(|(action, text)| (Step::Action { action }, text))
                        .into_iter()
                        .filter(|(step, _)| capabilities.missing(step.needs()).is_empty())
                        .flat_map(|(step, text)| [step, saw(text)]),
                )
                .collect(),
            allow_degraded: false,
        };
        let bundle = run_plan(backend, &plan, out).unwrap();
        assert_eq!(bundle.warnings, Vec::<String>::new());
    }

    /// Checks that what is typed reaches the field after the button, and that keys and modifiers
    /// do what they do on a real keyboard.
    fn sees_the_keyboard(&self, backend: &dyn CaptureBackend, out: &Path) {
        let can = |capability| {
            let missing = backend
                .capabilities()
                .missing(Capabilities::of(&[capability]));
            missing.is_empty()
        };
        if !can(Capability::Keyboard) {
            return;
        }
        let mut session = backend
            .start(&self.target, &Self::environment(), out)
            .unwrap();
        let mut act = |action: UiAction, shown: Option<&str>| {
            session
                .perform(&action)
                .unwrap_or_else(|error| panic!("{action:?}: {error}"));
            if let Some(text) = shown {
                let target_id = format!("kind=text[name=\"{text}\"]");
                session
                    .wait_for(&WaitCondition::Visible { target_id })
                    .unwrap_or_else(|error| panic!("after {action:?}: {error}"));
            }
        };
        let press = |key: &str, modifiers: &[&str]| UiAction::PressKey {
            key: key.to_owned(),
            modifiers: modifiers.iter().map(|&name| name.to_owned()).collect(),
        };
        let write = |text: &str| UiAction::TypeText {
            target_id: String::new(),
            text: text.to_owned(),
        };
        // The button has the focus once clicked, or from the start in a GTK window; Tab moves it on.
        if can(Capability::Widgets) {
            let click = UiAction::Click {
                target_id: self.button.to_owned(),
            };
            act(click, Some("clicked"));
        } else {
            act(UiAction::WaitMs { ms: 1 }, Some("idle"));
        }
        act(press("Tab", &[]), None);
        act(write("Hi, World_1"), Some("Hi, World_1"));
        act(press("Backspace", &[]), Some("Hi, World_"));
        act(press("ctrl", &[]), None);
        // A Mac edits with other shortcuts, which the web backends do not give yet.
        if !cfg!(target_os = "macos") {
            act(press("a", &["ctrl"]), None);
            act(write("new"), Some("new"));
            // The keyboard layout of a Wayland compositor has no other characters.
            if !backend.id().contains("wayland") {
                act(
                    write(" \u{e7}\u{20ac}\u{4f60}"),
                    Some("new \u{e7}\u{20ac}\u{4f60}"),
                );
            }
        }
        session.finish().unwrap();
    }

    /// `name` tells apart the files of runs at the same time.
    fn check(&self, backend: &dyn CaptureBackend, name: &str) {
        let out = support::out_dir(&format!("conformance-{}-{name}", backend.id()));
        self.declares_what_it_does(backend, &out);
        self.sees_the_pointer(backend, &out);
        self.sees_the_keyboard(backend, &out);
        support::finish(&out);
    }
}

#[test]
fn chromium_over_cdp() {
    let Some(backend) = jacana::CdpBackend::discover() else {
        support::skip("cdp", "no Chromium-family browser");
        return;
    };
    Fixture::page().check(&backend, "page");
}

#[test]
fn firefox_over_bidi() {
    let Some(backend) = jacana::FirefoxBackend::discover() else {
        support::skip("firefox", "no Firefox");
        return;
    };
    Fixture::page().check(&backend, "page");
}

/// The agent on this machine, reached without a network in between.
fn agent(backend: &str) -> jacana::RemoteBackend {
    jacana::RemoteBackend::connect(env!("CARGO_BIN_EXE_jacana-agent"), &[backend]).unwrap()
}

#[test]
fn chromium_through_an_agent() {
    if support::chromium().is_some() {
        Fixture::page().check(&agent("web-chromium-cdp"), "chromium");
    }
}

#[cfg(unix)]
#[test]
fn linux_x11_through_an_agent() {
    if support::has_desktop("x11", &["Xvfb"]) {
        Fixture::gtk4().check(&agent("linux-x11-xvfb"), "x11");
    }
}

#[cfg(unix)]
#[test]
fn linux_x11() {
    if support::has_desktop("x11", &["Xvfb"]) {
        Fixture::gtk4().check(&jacana::LinuxX11Backend::default(), "gtk4");
    }
}

#[cfg(unix)]
#[test]
fn linux_wayland() {
    if support::has_desktop("wayland", &["Xvfb", "weston"]) {
        Fixture::gtk4().check(&jacana::LinuxWaylandBackend::default(), "gtk4");
    }
}

#[cfg(windows)]
#[test]
fn windows_desktop() {
    if support::has_windows_desktop() {
        Fixture::win32().check(&jacana::WindowsDesktopBackend, "win32");
    }
}

#[cfg(windows)]
#[test]
fn windows_desktop_shows_a_wpf_application() {
    if support::has_windows_desktop() {
        let out = support::out_dir("wpf-app");
        Fixture::wpf(&out).check(&jacana::WindowsDesktopBackend, "wpf");
        support::finish(&out);
    }
}

/// A compositor that decides where the window goes.
#[cfg(unix)]
#[test]
fn linux_wayland_floating() {
    if support::has_desktop("cosmic", &["Xvfb", "cosmic-comp"]) {
        let backend = jacana::LinuxWaylandBackend {
            compositor: "cosmic-comp".to_owned(),
            ..jacana::LinuxWaylandBackend::default()
        };
        Fixture::gtk4().check(&backend, "gtk4-floating");
    }
}

/// The probe describes the backends that exist, so it may not promise anything else.
#[test]
fn the_probe_and_the_backends_agree() {
    let mut backends: Vec<Box<dyn CaptureBackend>> = vec![
        Box::new(jacana::CdpBackend::new("chromium")),
        Box::new(jacana::FirefoxBackend::new("firefox")),
        Box::new(jacana::AndroidAdbBackend::default()),
    ];
    #[cfg(unix)]
    {
        backends.push(Box::new(jacana::LinuxX11Backend::default()));
        backends.push(Box::new(jacana::LinuxWaylandBackend::default()));
    }
    #[cfg(windows)]
    backends.push(Box::new(jacana::WindowsDesktopBackend));
    let reports = jacana::probe_environment();
    for backend in backends {
        let report = reports
            .iter()
            .find(|report| report.id == backend.id())
            .unwrap_or_else(|| panic!("{} is not probed", backend.id()));
        assert_eq!(
            report.capabilities,
            backend.capabilities(),
            "{}",
            backend.id()
        );
    }
}

#[cfg(unix)]
mod android {
    use super::*;
    use jacana::AndroidAdbBackend;
    use jacana::session::{ErrorClass, UiTreeMode};
    use std::fs;
    use std::path::PathBuf;

    /// A PNG header that states 640 x 1280 pixels: 320 x 640 logical units at 320 dpi.
    const SCREEN: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x02\x80\0\0\x05\0";
    const TREE: &str = "<?xml version='1.0'?><hierarchy rotation=\"0\">\
        <node index=\"0\" text=\"Go\" resource-id=\"org.example:id/go\" \
        class=\"android.widget.Button\" package=\"org.example\" content-desc=\"\" \
        checkable=\"false\" checked=\"false\" clickable=\"true\" enabled=\"true\" \
        focusable=\"true\" focused=\"false\" scrollable=\"false\" long-clickable=\"false\" \
        password=\"false\" selected=\"false\" bounds=\"[100,200][300,400]\" />\
        </hierarchy>UI hierchary dumped to: /dev/tty";

    /// A device that is a script; see `fixtures/fake_adb.sh`.
    struct Device {
        out: PathBuf,
        backend: AndroidAdbBackend,
    }

    impl Device {
        fn new(name: &str) -> Self {
            let out = support::out_dir(&format!("conformance-android-{name}"));
            fs::create_dir_all(&out).unwrap();
            let adb = out.join("adb");
            // Copied, not written: running a file this process has open for writing fails.
            fs::copy(
                concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake_adb.sh"),
                &adb,
            )
            .unwrap();
            fs::set_permissions(&adb, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            fs::write(out.join("adb.png"), SCREEN).unwrap();
            fs::write(out.join("adb.xml"), TREE).unwrap();
            Self {
                out,
                backend: AndroidAdbBackend { adb, serial: None },
            }
        }

        fn log(&self) -> String {
            fs::read_to_string(self.out.join("adb.log")).unwrap()
        }

        fn plan(command: &str, steps: Vec<Step>) -> Plan {
            let mut environment = Fixture::environment();
            environment.warmup_ms = 0;
            Plan {
                target: if command.is_empty() {
                    Target::Screen
                } else {
                    Target::App(command.to_owned())
                },
                environment,
                steps,
                allow_degraded: false,
            }
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            support::finish(&self.out);
        }
    }

    #[test]
    fn the_keyboard_uses_the_input_tool_of_the_device() {
        let device = Device::new("keyboard");
        let write = |text: &str| Step::Action {
            action: UiAction::TypeText {
                target_id: String::new(),
                text: text.to_owned(),
            },
        };
        let press = |key: &str, modifiers: &[&str]| Step::Action {
            action: UiAction::PressKey {
                key: key.to_owned(),
                modifiers: modifiers.iter().map(|&name| name.to_owned()).collect(),
            },
        };
        let steps = vec![
            write("50%s off\n"),
            press("GoBack", &[]),
            press("a", &["ctrl"]),
        ];
        run_plan(&device.backend, &Device::plan("", steps), &device.out).unwrap();
        let log = device.log();
        let typed: Vec<_> = log
            .lines()
            .filter_map(|line| line.strip_prefix("shell input "))
            .collect();
        assert_eq!(
            typed,
            [
                "text '50%'",
                "text 's%soff'",
                "keyevent KEYCODE_ENTER",
                "keyevent KEYCODE_BACK",
                "keycombination KEYCODE_CTRL_LEFT KEYCODE_A",
            ]
        );
        let refused = Device::plan("", vec![write("\u{e9}")]);
        assert!(run_plan(&device.backend, &refused, &device.out).is_err());
        support::finish(&device.out);
    }

    #[test]
    fn it_declares_what_it_does() {
        let device = Device::new("declares");
        let fixture = Fixture {
            target: Target::Screen,
            button: "Go",
            field: "field",
        };
        fixture.declares_what_it_does(&device.backend, &device.out);
    }

    #[test]
    fn coordinates_are_logical_before_and_after_the_tree_is_read() {
        let device = Device::new("coordinates");
        let click = || Step::Action {
            action: UiAction::ClickAt { x: 100.0, y: 150.0 },
        };
        let mut plan = Device::plan(
            "",
            vec![
                click(),
                Step::Checkpoint {
                    id: "tree".to_owned(),
                    full_page: false,
                },
                click(),
            ],
        );
        plan.environment.ui_tree = UiTreeMode::Full;
        let bundle = run_plan(&device.backend, &plan, &device.out).unwrap();
        assert_eq!(device.log().matches("shell input tap 200 300").count(), 2);
        let effective = bundle.effective_environment.unwrap();
        assert_eq!(effective.viewport, [320, 640]);
        assert!((effective.scale - 2.0).abs() < f64::EPSILON);
    }

    #[test]
    fn the_target_is_launched_and_stopped_even_after_a_failed_step() {
        let device = Device::new("launch");
        let missing = Step::Action {
            action: UiAction::Click {
                target_id: "missing".to_owned(),
            },
        };
        let plan = Device::plan("org.example", vec![Step::StartRecording, missing]);
        let error = run_plan(&device.backend, &plan, &device.out).unwrap_err();
        assert_eq!(error.class, ErrorClass::Target);
        let log = device.log();
        let at = |command: &str| {
            log.find(command)
                .unwrap_or_else(|| panic!("no `{command}` in {log}"))
        };
        assert!(at("shell monkey -p org.example ") < at("shell am force-stop org.example"));
        assert!(at("shell pkill -2 screenrecord") < at("shell rm -f"));
    }

    #[test]
    fn a_session_that_is_only_dropped_cleans_the_device_too() {
        let device = Device::new("dropped");
        let plan = Device::plan("org.example/.Main", Vec::new());
        let mut session = device
            .backend
            .start(&plan.target, &plan.environment, &device.out)
            .unwrap();
        session.start_recording().unwrap();
        drop(session);
        let log = device.log();
        assert!(log.contains("shell am start -W -n org.example/.Main"));
        assert!(log.contains("shell pkill -2 screenrecord"));
        assert!(log.contains("shell am force-stop org.example"));
    }

    #[test]
    fn an_app_that_is_not_installed_is_a_target_error() {
        let device = Device::new("missing");
        let plan = Device::plan("org.missing", Vec::new());
        let error = run_plan(&device.backend, &plan, &device.out).unwrap_err();
        assert_eq!(error.class, ErrorClass::Target);
        assert!(error.message.contains("No activities found"), "{error}");
    }
}

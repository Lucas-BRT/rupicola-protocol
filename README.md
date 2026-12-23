<img src="assets/banner.svg" alt="A jacana, a long-toed bird, walking on a lily pad" width="100%">

# jacana

One Rust library to observe, drive and capture graphical interfaces: web pages, Linux and Windows desktop applications and Android devices, behind a single session contract.

> Formerly `rupicola-protocol`. See [Upgrading from 0.3.0](#upgrading-from-030-unreleased) for the new names.

## Getting Started

This walks through capturing a small page with `jacana`: describe the capture as a plan, run it on a backend, and read what it produced. The finished program is [`crates/jacana/examples/capture_a_page.rs`](crates/jacana/examples/capture_a_page.rs).

### 1. Add the crate and choose how captures run

```toml
[dependencies]
jacana-protocol = { git = "https://github.com/Lucas-BRT/rupicola-protocol.git", branch = "develop" }
jacana = { git = "https://github.com/Lucas-BRT/rupicola-protocol.git", branch = "develop", features = ["ffmpeg"] }
```

Calls block until they are done. From an async runtime, run them on a thread that may block:

```rust
let bundle = tokio::task::spawn_blocking(move || run_plan(&backend, &plan, &out)).await??;
```

Clips, annotations, GIFs and the desktop backends need `ffmpeg`. Pick where it comes from:

| Feature | `ffmpeg` that runs |
| :--- | :--- |
| `ffmpeg` | The one installed on the machine, found on `PATH`. |
| `ffmpeg-vendored` | One the build downloads (Linux and Windows, x86_64 and arm64), so nobody has to install it. Turns `ffmpeg` on. |
| neither | None: those functions and backends are not compiled, and the web backends do not offer video. Screenshots, UI trees and Android are unaffected. |

With `ffmpeg-vendored`:

- The build needs a network, `curl` and `tar` (`unzip` to build for Windows from Linux). It downloads a pinned build of 120 to 190 MB, checks its SHA-256 and keeps only the program (about 170 MB) in Cargo's build directory.
- To distribute your program, copy the file `jacana::ffmpeg::path()` names next to your executable, where it is looked for first.
- That `ffmpeg` is under the GPL because it includes x264. jacana stays MIT and only starts it as a separate program, but whoever distributes the binary must follow the GPL for it. Its `LICENSE.txt` is one folder above the binary's.

With either feature, the environment variable `JACANA_FFMPEG_BIN` names another `ffmpeg` to run.

> No release ships these names yet: depend on the branch as above, and pin a `rev` for reproducible builds. See [Usage as an External Dependency](#usage-as-an-external-dependency).

### 2. Install what the backend needs

The web backends drive a browser that is already installed: any of the Chromium family (`CdpBackend`) or Firefox (`FirefoxBackend`). They find it on `PATH`; `JACANA_CHROMIUM_BIN` and `JACANA_FIREFOX_BIN` name another one. Clips also need an installed `ffmpeg`, unless you chose `ffmpeg-vendored`.

Every backend lists its own requirements in [Capture Backends](#capture-backends-jacana).

### 3. Describe the capture as a plan

A `Plan` says *what* to capture (`target`), *how it is shown* (`environment`) and *what to do* (`steps`). It does not name a backend, so the same plan can run on any backend that can honour it.

```rust
use jacana::session::{Environment, Plan, Step, Target, UiTreeMode, WaitCondition};
use jacana_protocol::UiAction;

let mut environment = Environment::new([480, 240]);
environment.ui_tree = UiTreeMode::Structure;
let plan = Plan {
    target: Target::url(PAGE),
    environment,
    steps: vec![
        Step::Checkpoint { id: "before".to_owned(), full_page: false },
        Step::StartRecording,
        Step::Action { action: UiAction::Click { target_id: "go".to_owned() } },
        Step::Wait { condition: WaitCondition::Text { text: "Done".to_owned() } },
        Step::Wait { condition: WaitCondition::Delay { ms: 500 } },
        Step::Checkpoint { id: "after".to_owned(), full_page: false },
        Step::StopRecording { id: "click".to_owned() },
    ],
    allow_degraded: false,
};
```

- A `Checkpoint` is a screenshot; a clip is everything between `StartRecording` and `StopRecording`. Ids become file names, so they may only hold letters, digits, `-` and `_`.
- A `target_id` names a widget the same way on every backend that has a UI tree: by id (`"go"`), by the text it shows (`"text=Save"`), or by its kind and exact label (`"kind=button[name=\"Save\"]"`, or just `"kind=button"` when there is only one). An action needs a selector that names a single widget; a wait is content with any.
- Web backends also take `"css=button.primary"` and `"xpath=//li[2]"`. Desktop and Android backends also take a widget's label (`"Save"`).
- On the web backends an action returns once its effect is on screen: the session waits for the page to paint a few frames without scrolling, so a `Checkpoint` right after `PressKey`, `Scroll` or `Click` shows the result. `environment.settle_ms` adds a fixed pause after every action for pages that animate for longer.
- `UiAction::Scroll` scrolls by a delta: with the mouse wheel where the pointer is, or, with a `target_id`, the element (or its closest scrollable ancestor) without moving the pointer. `ScrollIntoView` brings an element on screen without moving the pointer, `ScrollTo` goes to an offset and `ScrollToEnd` to the end, of the page or, with a `target_id`, of an element.
- `Checkpoint { full_page: true }` shoots the whole scrollable page instead of the viewport. It needs the `full-page` capability, which only the web backends have.
- `Environment` also sets `scale`, `color_scheme`, `reduced_motion`, `locale`, a per-step `timeout_ms` and the `frame_interval_ms` of recordings; backends ignore what they have no notion of. On the web backends `timeout_ms` (10 s when unset, 60 s for opening the first page while the browser starts) also bounds every command sent to the browser, so a browser that stops answering fails the capture with a target error instead of hanging it.

A plan is plain data, so it can also be written as JSON and read with `serde_json::from_str::<Plan>`. Anything left out takes its default:

```json
{
  "target": { "url": "https://example.com" },
  "environment": { "viewport": [480, 240], "warmup_ms": 0 },
  "steps": [
    { "step": "checkpoint", "id": "before" },
    { "step": "start-recording" },
    { "step": "action", "action": { "action": "click", "target_id": "go" } },
    { "step": "wait", "condition": { "wait": "text", "text": "Done" } },
    { "step": "checkpoint", "id": "after" },
    { "step": "stop-recording", "id": "click" }
  ]
}
```

### 4. Run it

```rust
use jacana::{installed_browser, run_plan};
use std::path::Path;

fn main() -> Result<(), jacana::session::CaptureError> {
    // A Chromium-family browser, or else Firefox. `CdpBackend::discover()` and
    // `FirefoxBackend::discover()` look for one of them.
    let Some(backend) = installed_browser() else {
        eprintln!("no Chromium-family browser and no Firefox found");
        return Ok(());
    };

    let bundle = run_plan(backend.as_ref(), &plan, Path::new("target/capture-a-page"))?;
    for checkpoint in &bundle.checkpoints {
        println!("checkpoint {}: {}", checkpoint.id, checkpoint.png.display());
    }
    for clip in &bundle.clips {
        println!("clip {}: {}", clip.id, clip.mp4.display());
    }
    Ok(())
}
```

```console
$ cargo run -p jacana --example capture_a_page
web-chromium-cdp can do ["actions","touch","waits","ui-tree","marks","video","color-scheme","scale","full-page"]
checkpoint before: target/capture-a-page/before.png
checkpoint after: target/capture-a-page/after.png
clip click: target/capture-a-page/click.mp4
annotated: target/capture-a-page/before-annotated.png
gif: target/capture-a-page/click.gif
```

`run_plan` opens one session for the whole plan, so the target launches once however many checkpoints are taken. It returns a `Bundle` with the `checkpoints` (each with its PNG and, on backends that have one, a UI tree snapshot), the `clips` and any `warnings`.

A checkpoint keeps a UI tree only when the plan asks: `environment.ui_tree` is `off` (the default: no tree, and a backend does not collect one), `structure` (kinds, bounds and states, with no titles, labels or values) or `full`. A tree lists the text on screen, which can be personal, so `structure` is the mode for an application that shows user data. Every node has a `kind` from one small vocabulary (`button`, `text-box`, `list`, ...) next to the platform's own `role`, and each tree says where it came from (`source`). Bounds are logical: multiply by `scale_factor` to get the pixels of the screenshot taken with the tree.

Before anything starts, `run_plan` compares what the plan asks for with what the backend can do (`backend.capabilities()`). A plan the backend cannot honour is refused with an `Environment` error naming what is missing, unless `allow_degraded` is `true`: then it runs without those steps and records a warning for each. Errors carry a class: `Environment` means the machine could not run the backend (a missing tool, no display); `Target` means the application failed to start or answer.

### 5. Drive a session step by step

A plan says everything up front. To decide each step from what is on screen, start the session yourself:

```rust
let mut session = backend.start(&target, &Environment::new([480, 240]), Path::new("out"))?;
let tree = session.observe()?;
println!("{}", tree.to_compact_text());
session.perform(&UiAction::Click { target_id: "kind=button[name=\"Go\"]".to_owned() })?;
session.wait_for(&WaitCondition::Text { text: "Done".to_owned() })?;
session.screenshot("after")?;
session.finish()?;
```

`observe` returns the whole tree, with the text on screen, whatever `ui_tree` keeps in checkpoints.

### 6. Use another backend

Swap the backend and keep the plan's shape. A desktop backend takes an executable as the target:

```rust
use jacana::LinuxX11Backend;
use jacana::session::{Environment, Plan, Step, Target};
use jacana_protocol::UiAction;

let backend = LinuxX11Backend::default();
let plan = Plan {
    target: Target::program("./my-gtk-app", &[]),
    environment: Environment::new([640, 480]),
    steps: vec![
        Step::Checkpoint { id: "closed".to_owned(), full_page: false },
        Step::Action { action: UiAction::ClickAt { x: 120.0, y: 40.0 } },
        Step::Checkpoint { id: "open".to_owned(), full_page: false },
    ],
    allow_degraded: false,
};
```

Each backend's `capabilities()` says what it can do; the [table below](#capture-backends-jacana) lists them.

### 7. Capture on another machine

`RemoteBackend` captures wherever a command leads, usually `ssh`: on a virtual machine, or on a computer with another operating system. The other side needs `jacana-agent`, of the same version:

```sh
cargo install --git https://github.com/Lucas-BRT/rupicola-protocol.git --rev <commit> jacana --features ffmpeg
jacana-agent list   # the backends that machine can use
```

```rust
use jacana::RemoteBackend;

let backend = RemoteBackend::connect("ssh", &["my-vm", "jacana-agent", "web-firefox"])?;
let bundle = run_plan(&backend, &plan, Path::new("target/from-the-vm"))?;
```

It can do what the backend over there can, and its files come back to this machine. Targets are opened over there. The SSH keys and permissions are the ones `ssh` already uses: whoever can reach the agent can start programs as its user.

On Windows and macOS a program started through SSH does not see the desktop. There, leave `jacana-agent listen <backend>` running in the desktop session, and connect with `jacana-agent join` instead. The one that listens accepts only programs of the same user on the same machine.

### 8. Annotate and make a GIF

What a bundle holds can be annotated and turned into a GIF afterwards (both need the `ffmpeg` or `ffmpeg-vendored` feature, and return their error as a `String`, which the snippet wraps in a `CaptureError`):

```rust
use jacana::{annotate_png, mp4_to_gif};
use jacana::session::CaptureError;
use jacana_protocol::{AnnotationBox, AnnotationShape, AnnotationStyle};

let before = &bundle.checkpoints[0];
let tree = before.snapshot.as_ref().expect("the plan asked for the tree");
let button = AnnotationBox {
    bounds: tree.find_by_id("go").expect("the page has the button").bounds,
    label: "go".to_owned(),
    shape: AnnotationShape::Rect,
    style: AnnotationStyle::default(),
    time_range: None,
    keyframes: Vec::new(),
};
annotate_png(&before.png, Path::new("before-annotated.png"), &[button], 1.0)
    .map_err(CaptureError::environment)?;
mp4_to_gif(&bundle.clips[0].mp4, Path::new("click.gif"), 320)
    .map_err(CaptureError::environment)?;
```

`annotate_video` does the same for a clip, and an annotation can carry a `time_range` and `keyframes` to appear and move over time.

## Workspace Crates

| Crate | Path | Purpose |
| :--- | :--- | :--- |
| **`jacana-protocol`** | [`crates/jacana-protocol`](crates/jacana-protocol) | Zero-bloat wire types (`UiSnapshot`, `WidgetNode`, `UiAction`, `AnnotationBox` with `AnnotationStyle`, `AnnotationShape`, `TimeRange` & `keyframes`), NDJSON codec, and Unix domain socket client/server. |
| **`jacana`** | [`crates/jacana`](crates/jacana) | The capture plan and session contract, headless capture backends, PNG/MP4 visual annotation engine (`ffmpeg drawbox`), and inline GIF generator. |

## Capture Backends (`jacana`)

macOS applications, Safari and iOS are planned: see the [roadmap](docs/roadmap.md).

| Backend | Target | Requirements | Capabilities |
| :--- | :--- | :--- | :--- |
| `CdpBackend` | Web, in Chromium, Chrome, Edge, Brave or Vivaldi | the browser, `ffmpeg` for clips | `actions`, `touch`, `waits`, `ui-tree`, `marks`, `video`, `color-scheme`, `scale`, `full-page` |
| `FirefoxBackend` | Web, in Firefox (tested with 162) | the browser, `ffmpeg` for clips | the same; clips are made of screenshots, so they have fewer frames |
| `LinuxX11Backend` | Linux Desktop (GTK4, Iced, egui, Qt) | `Xvfb`, `ffmpeg`; for the tree and for widgets by name, `dbus-daemon`, `at-spi2-core` and `python3-gi` | `pointer`, `widgets`, `hover`, `keyboard`, `waits`, `ui-tree`, `marks`, `video` |
| `LinuxWaylandBackend` | Linux Wayland (nested `weston`) | those of `LinuxX11Backend`, and `weston` | the same; it types what a US keyboard has. With `compositor: "cosmic-comp"` the window goes where the compositor puts it, so there are no `widgets`, `hover` and `marks`. |
| `WindowsDesktopBackend` (experimental) | Windows desktop, through UI Automation | `ffmpeg` and the unlocked desktop of a logged-in user | those of `LinuxX11Backend`. Windows has one mouse and one keyboard, and a session takes both: use a virtual machine, or another machine through `RemoteBackend` |
| `RemoteBackend` | whatever the backend on the other machine captures | a command that leads to a `jacana-agent` | those of that backend |
| `AndroidAdbBackend` | Android Emulator / Device; the target is an app (`org.example.app` or `package/activity`), or the screen as it is | `adb` | `pointer`, `keyboard` (printable ASCII; `GoBack`, `GoHome` and `AppSwitch` are its buttons), `widgets` (a right-click is a long press), `waits`, `ui-tree`, `marks`, `video` |

Every backend takes screenshots, and pauses for a fixed time. The capabilities:

| Capability | What it allows |
| :--- | :--- |
| `pointer` | `click-at`, `drag`, `swipe`, and `scroll` without a target |
| `widgets` | `click`, `double-click` and `right-click` on a widget by name |
| `hover` | `hover` over a widget by name |
| `keyboard` | `press-key`, and `type-text` with an empty target, into what has the focus |
| `actions` | the four above, and `focus`, `type-text`, `scroll`, `scroll-into-view`, `scroll-to` and `scroll-to-end` on a widget |
| `touch` | `pinch` |
| `waits` | waiting until a widget or a text shows |
| `ui-tree`, `marks` | a UI tree with each checkpoint, and its widgets numbered on the screenshot (`som`) |
| `video` | clips |
| `color-scheme`, `scale`, `full-page` | the environment's color scheme and scale, and checkpoints of a whole page |

`tests/conformance.rs` checks each backend against this table. A capability a plan needs and a backend lacks is checked before anything starts (see [Getting Started](#4-run-it)).

## Usage as an External Dependency

Until the next release, pin a commit of `develop` in your `Cargo.toml`:

```toml
[dependencies]
jacana-protocol = { git = "https://github.com/Lucas-BRT/rupicola-protocol.git", rev = "<commit>" }
# Optional: include the capture engine
jacana = { git = "https://github.com/Lucas-BRT/rupicola-protocol.git", rev = "<commit>", features = ["ffmpeg"] }
```

The `v0.3.0` tag and older ones hold the crates under their former names, `rupicola-protocol` and `rupicola-capture`.

## Upgrading from 0.3.0 (unreleased)

- The project is now called jacana:

  | Before | Now |
  | :--- | :--- |
  | `rupicola-capture` / `rupicola_capture` | `jacana` |
  | `rupicola-protocol` / `rupicola_protocol` | `jacana-protocol` / `jacana_protocol` |
  | `RUPICOLA_CHROMIUM_BIN` | `JACANA_CHROMIUM_BIN` |

  The old environment variables are no longer read. The wire format is unchanged by the rename.
- Clips, annotations, GIFs, `LinuxX11Backend` and `LinuxWaylandBackend` now need the `ffmpeg` feature, which runs the installed `ffmpeg` as before, or `ffmpeg-vendored`, which brings one.
- What runs a capture is at the root of the crate: `jacana::{run_plan, CaptureBackend, CaptureSession, CdpBackend, LinuxX11Backend, annotate_png, ...}`. The shared types are in `jacana::session` (`Plan`, `Step`, `Environment`, `Target`, `Bundle`, `CaptureError`, ...).
- Coming from an unreleased commit with the `sync` and `async` features: both are gone, with the `jacana::sync` and `jacana::asynchronous` modules and the `WebDiscovery` and `CdpDiscovery` traits. Import from the root, drop every `.await`, and call `run_plan` and `probe_environment` inside `tokio::task::spawn_blocking` in async code. A blocking call is not cancelled by dropping its task.
- The one-shot `CaptureBackend::capture(request)` API, `CaptureRequest` and `CaptureOutput` are gone. Describe the capture as a `Plan` and call `run_plan`.
- `WebBackend` is gone, and with it Node.js, Playwright and `RUPICOLA_PLAYWRIGHT_DIR`. Use `CdpBackend` for its `chromium` engine and `FirefoxBackend` for `firefox`; both drive a browser that is already installed. Selectors only Playwright has, such as `role=`, are now `kind=button[name="Save"]`. There is no replacement for `webkit` yet: a Safari backend is planned.
- `GtkBroadwayBackend` is gone too. `LinuxX11Backend` and `LinuxWaylandBackend` capture the same applications, and can do more.
- `display_num` of `LinuxX11Backend` and `LinuxWaylandBackend` is an `Option<u16>`: unset, the default, takes the first free display. A display already in use is now an error; before, the session silently captured and clicked on whatever was running there.
- Capabilities are finer: `Capability` gained `Widgets`, `Hover`, `Keyboard`, `Touch`, `Waits` and `Marks`, and the X11, Wayland and Android backends no longer declare `Actions`, most of which they refused halfway through a plan. Such a plan is now refused before it starts.
- `AndroidAdbBackend` launches its target and stops it at the end; it used to ignore it. `Target::Screen` keeps the old behaviour. Coordinates are always logical units; they used to be pixels until a tree had been read. Build it with `..AndroidAdbBackend::default()`: it has a new `adb` field.
- `Environment` has three new optional fields (`locale`, `timeout_ms`, `frame_interval_ms`). Build it with `Environment::new(viewport)` instead of a struct literal.
- `LinuxX11Backend` no longer shares the user's session bus, runtime directory and Wayland display with the application, as `LinuxWaylandBackend` already did not. An application that is already open is captured too; one that needs a service of the desktop session does not find it.
- `Target` says what kind of thing it is: `Target::url("https://example.com")` for web backends, `Target::program("./app", &[])` for desktop ones, `Target::App("org.example.app".to_owned())` or `Target::Screen` for Android. In JSON: `{"url": "..."}`, `{"program": {"command": "...", "args": []}}`, `{"app": "..."}` and `"screen"`. A backend refuses the kinds it cannot open.
- `LinuxWaylandBackend` runs `weston` by default, which shows the application alone and over the whole screen. For the former result, build it with `compositor: "cosmic-comp"`.
- The X11 and Wayland backends no longer need libX11 and libXtst, and need `python3` only for the UI tree.
- An external program that hangs ends the capture with an error: after a minute for small tools, after 15 minutes for encoding a clip or running a vision model.

## Upgrading from 0.2.0

- Rust APIs for coordinates, scale, and annotation interpolation now use `f64`. Update typed arguments and bindings that used `f32`.
- The NDJSON message tags and field names are unchanged. Numeric values encoded by 0.2.0 remain readable, and `PROTOCOL_VERSION` stays at 1.
- Use `rupicola_capture::session::run_plan` to perform actions, take checkpoints, and record clips in one session. The one-shot capture API remains available.

## Repository layout

- `crates/jacana-protocol/` contains UI messages, geometry, and transport.
- `crates/jacana/` contains capture plans, sessions, backends, and media processing.
- `tools/example-capture/` generates media for the demo apps in `examples/apps/`.

## Real Example Applications

The functional apps below contain **zero Jacana code inside them**; some basic protocol examples simulate snapshots. Media is generated directly by `jacana`:

- [Tasks CRUD (`examples/apps/medium/tasks/html`)](examples/apps/medium/tasks/html/README.md) — Web form, filters, checkboxes, live DOM snapshot
- [Pomodoro Timer (`examples/apps/medium/pomodoro/html`)](examples/apps/medium/pomodoro/html/README.md) — Animated SVG ring, presets, theme toggle
- [Unit Calculator (`examples/apps/medium/unit-calculator/html`)](examples/apps/medium/unit-calculator/html/README.md) — Keypad grid, expression evaluation, unit converter
- [GTK4 Notes (`examples/apps/medium/notes/gtk4`)](examples/apps/medium/notes/gtk4/README.md) — Native Linux GTK4 app in pure Rust (captured headless via `Xvfb`)
- [Basic examples and protocol fixtures (`examples/apps`)](examples/apps/README.md) — `linux_iced`, `linux_gtk4`, `linux_libcosmic`, `web_html`, `web_react`

## Development & Verification

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
```

Regenerate all example screenshots, annotated videos, and inline GIFs:

```sh
cargo run -p example-capture -- refresh-medium
```

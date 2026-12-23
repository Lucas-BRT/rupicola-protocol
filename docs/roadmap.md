# Roadmap

What is planned and not built yet. The README describes what exists.

## Windows desktop: leave "experimental"

`WindowsDesktopBackend` passes `conformance` and `session_windows` on Windows Server 2022 in a
virtual machine, at 100%, 125% and 200% scaling, with Win32 and WPF applications. An Electron
application passed the same checks once the plan waited for its content, which appears after its
window does. Before the label goes:

- The same tests pass on the Windows runner, where CI requires them.
- Tried with WinUI and Qt applications.

## macOS desktop

A `Desktop` implementation, as X11 and Windows have; the session around it is shared.

| Part | How |
| :--- | :--- |
| Mouse and keyboard | `CGEvent` |
| UI tree, placing the window | `AXUIElement` (Accessibility API) |
| Screenshots | `screencapture`, which comes with the system |
| Clips | to decide: `screencapture -v`, or `ffmpeg` with `avfoundation` |

- A person has to allow Accessibility and Screen Recording for the program that runs the session.
  The backend must say which one is missing instead of giving a black image.
- There is one desktop, as on Windows, so the same advice applies: another machine, through
  `RemoteBackend` and `jacana-agent listen`.
- There is no Mac to develop on. The hosted `macos-15` runner
  [is reported](https://github.com/stofu5678/matsu_editor/pull/211) to allow both to programs
  started by `bash`; checking that is the first step.
- `ffmpeg-vendored` has no build for macOS.

Keyboard shortcuts that edit text, such as select all, do not work yet in the web backends on
macOS: conformance skips them there.

## Safari

A `Browser` implementation, as Chromium and Firefox have. Only on macOS: Apple ships no other.

- Uses `safaridriver`, which comes with the system. Someone has to run `safaridriver --enable` once.
- Speaks WebDriver Classic, over HTTP. WebDriver BiDi, which the Firefox backend uses, is
  [not supported](https://web-platform-dx.github.io/web-features-explorer/features/webdriver-bidi/)
  by Safari. Look again before starting: with BiDi, most of `bidi.rs` would serve.
- `NetworkPolicy::PublicOnly` needs a browser that takes a proxy for one session. Unless Safari
  turns out to, the policy must be refused.
  Clips would be made of screenshots, as in Firefox.
- Safari has no headless mode, so it needs the desktop too.

## iOS

Simulator first; it needs a Mac with Xcode.

- `xcrun simctl` starts the simulator and the app, and takes screenshots and clips.
- It is not known to give touch input or the UI tree. Those need an XCUITest runner on the device,
  such as WebDriverAgent, which is a heavy dependency. Decide then whether to ship screenshots and
  clips alone first.
- Real devices also need the runner signed with a developer account. Not planned.

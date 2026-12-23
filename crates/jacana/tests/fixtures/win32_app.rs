//! What `gtk4_app.py` shows, for Windows: a window with a button that says what the pointer last
//! did to it, and a text field. The test that uses it runs its own program again to show it.

use jacana::session::Target;
use std::ffi::c_void;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

/// The class of the window, which tells it from any other.
pub const CLASS: &str = "JacanaConformance";

const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_VISIBLE_CHILD: u32 = 0x5000_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_BORDER: u32 = 0x0080_0000;
/// Makes a button tell when it is clicked twice.
const BS_NOTIFY: u32 = 0x4000;
const ES_AUTOHSCROLL: u32 = 0x0080;
const CW_USEDEFAULT: i32 = i32::MIN;
const COLOR_BUTTON_FACE: isize = 15;
const IDC_ARROW: usize = 32512;

const SW_SHOW: i32 = 5;

const WM_DESTROY: u32 = 0x0002;
const WM_SETCURSOR: u32 = 0x0020;
const WM_CONTEXTMENU: u32 = 0x007b;
const WM_KEYDOWN: u32 = 0x0100;
const WM_COMMAND: u32 = 0x0111;
const EM_SETSEL: u32 = 0x00b1;
const BN_CLICKED: usize = 0;
const BN_DOUBLE_CLICKED: usize = 5;
const EN_CHANGE: usize = 0x0300;
const VK_CONTROL: i32 = 0x11;

/// The numbers of the widgets, which UI Automation gives as their ids.
const STATUS: isize = 100;
const BUTTON: isize = 101;
const FIELD: isize = 102;

static BUTTON_WINDOW: AtomicIsize = AtomicIsize::new(0);
static FIELD_WINDOW: AtomicIsize = AtomicIsize::new(0);
static STATUS_WINDOW: AtomicIsize = AtomicIsize::new(0);
static OVER_BUTTON: AtomicBool = AtomicBool::new(false);
static WAS_DOUBLE: AtomicBool = AtomicBool::new(false);

type Procedure = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

#[repr(C)]
struct Class {
    style: u32,
    procedure: Procedure,
    extra: [i32; 2],
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu: *const u16,
    name: *const u16,
}

#[repr(C)]
#[derive(Default)]
struct Message {
    window: isize,
    kind: u32,
    wide: usize,
    long: isize,
    time: u32,
    at: [i32; 2],
    private: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const Class) -> u16;
    fn CreateWindowExW(
        extended: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: isize,
        menu: isize,
        instance: isize,
        context: *const c_void,
    ) -> isize;
    fn ShowWindow(window: isize, how: i32) -> i32;
    fn DefWindowProcW(window: isize, message: u32, wide: usize, long: isize) -> isize;
    fn GetMessageW(message: *mut Message, window: isize, first: u32, last: u32) -> i32;
    fn IsDialogMessageW(window: isize, message: *const Message) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn PostQuitMessage(code: i32);
    fn SetWindowTextW(window: isize, text: *const u16) -> i32;
    fn GetWindowTextW(window: isize, text: *mut u16, size: i32) -> i32;
    fn SendMessageW(window: isize, message: u32, wide: usize, long: isize) -> isize;
    fn GetKeyState(key: i32) -> i16;
    fn LoadCursorW(instance: isize, name: usize) -> isize;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn say(text: &str) {
    let text = wide(text);
    // SAFETY: the text ends in a zero.
    unsafe { SetWindowTextW(STATUS_WINDOW.load(Ordering::Relaxed), text.as_ptr()) };
}

unsafe extern "system" fn on_message(
    window: isize,
    message: u32,
    wide: usize,
    long: isize,
) -> isize {
    let button = BUTTON_WINDOW.load(Ordering::Relaxed);
    match message {
        WM_SETCURSOR => {
            let is_over = wide.cast_signed() == button;
            if is_over && !OVER_BUTTON.swap(is_over, Ordering::Relaxed) {
                say("hovered");
            }
            OVER_BUTTON.store(is_over, Ordering::Relaxed);
        }
        WM_CONTEXTMENU if wide.cast_signed() == button => say("right-clicked"),
        WM_COMMAND if long == button && long != 0 => match wide >> 16 {
            BN_DOUBLE_CLICKED => {
                WAS_DOUBLE.store(true, Ordering::Relaxed);
                say("double-clicked");
            }
            // The second release of a double click is a click too.
            BN_CLICKED if !WAS_DOUBLE.swap(false, Ordering::Relaxed) => say("clicked"),
            _ => {}
        },
        WM_COMMAND if long == FIELD_WINDOW.load(Ordering::Relaxed) && wide >> 16 == EN_CHANGE => {
            let mut text = [0; 256];
            // SAFETY: the size leaves room for the zero at the end.
            let length = unsafe { GetWindowTextW(long, text.as_mut_ptr(), 255) };
            let length = usize::try_from(length).unwrap_or(0);
            say(&String::from_utf16_lossy(&text[..length]));
        }
        // SAFETY: ends the loop in `show`.
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => {}
    }
    // SAFETY: passes on what Windows gave.
    unsafe { DefWindowProcW(window, message, wide, long) }
}

/// The window, shown by the test program that calls this.
pub fn target() -> Target {
    let this = std::env::current_exe().unwrap();
    let args = ["win32_app::show", "--exact", "--ignored"];
    Target::program(this.to_string_lossy(), &args)
}

/// Shows the window until it is closed.
#[test]
#[ignore = "not a test: the application that others capture"]
fn show() {
    let class = wide(CLASS);
    let create =
        |name: &str, title: &str, style: u32, [x, y, width, height]: [i32; 4], parent, id| {
            let (name, title) = (wide(name), wide(title));
            // SAFETY: both texts end in a zero and outlive the call.
            let window = unsafe {
                CreateWindowExW(
                    0,
                    name.as_ptr(),
                    title.as_ptr(),
                    style,
                    x,
                    y,
                    width,
                    height,
                    parent,
                    id,
                    0,
                    null(),
                )
            };
            assert_ne!(window, 0, "{}", std::io::Error::last_os_error());
            window
        };
    // SAFETY: the class and the messages outlive the calls that read them.
    unsafe {
        RegisterClassW(&Class {
            style: 0,
            procedure: on_message,
            extra: [0; 2],
            instance: 0,
            icon: 0,
            cursor: LoadCursorW(0, IDC_ARROW),
            background: COLOR_BUTTON_FACE + 1,
            menu: null(),
            name: class.as_ptr(),
        });
        let place = [CW_USEDEFAULT, CW_USEDEFAULT, 320, 240];
        let window = create(
            "JacanaConformance",
            "Conformance",
            WS_OVERLAPPEDWINDOW,
            place,
            0,
            0,
        );
        let child = |class, title, style, place, id| {
            create(class, title, WS_VISIBLE_CHILD | style, place, window, id)
        };
        let button = child(
            "BUTTON",
            "Go",
            WS_TABSTOP | BS_NOTIFY,
            [10, 10, 200, 30],
            BUTTON,
        );
        BUTTON_WINDOW.store(button, Ordering::Relaxed);
        STATUS_WINDOW.store(
            child("STATIC", "idle", 0, [10, 60, 200, 20], STATUS),
            Ordering::Relaxed,
        );
        let style = WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL;
        let field = child("EDIT", "", style, [10, 100, 200, 24], FIELD);
        FIELD_WINDOW.store(field, Ordering::Relaxed);
        ShowWindow(window, SW_SHOW);
        let mut message = Message::default();
        while GetMessageW(&raw mut message, 0, 0, 0) > 0 {
            let selects_all = message.kind == WM_KEYDOWN
                && message.window == field
                && message.wide == usize::from(b'A')
                && GetKeyState(VK_CONTROL) < 0;
            if selects_all {
                // Old versions of the field do not know this shortcut.
                SendMessageW(field, EM_SETSEL, 0, -1);
            } else if IsDialogMessageW(window, &raw const message) == 0 {
                TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
    }
}

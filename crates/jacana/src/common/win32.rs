//! The parts of the Windows API that the desktop backend needs, in safe wrappers: windows, jobs,
//! and the mouse and keyboard.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};

/// Marks a call that failed with an `HRESULT`.
pub(crate) type HResult = i32;
type Bool = i32;

const WS_THICKFRAME: i32 = 0x0004_0000;
const WS_EX_TOOLWINDOW: i32 = 0x0000_0080;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;
const GW_OWNER: u32 = 4;
const GA_ROOTOWNER: u32 = 3;
const SW_RESTORE: i32 = 9;
const HWND_TOPMOST: isize = -1;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOACTIVATE: u32 = 0x0010;
const WM_CLOSE: u32 = 0x0010;
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;
const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
const DWMWA_CLOAKED: u32 = 14;
const MONITOR_DEFAULTTOPRIMARY: u32 = 1;
const MDT_EFFECTIVE_DPI: i32 = 0;
/// The dots per inch at which a logical unit is one pixel.
const UNSCALED_DPI: f64 = 96.0;
const DPI_PER_MONITOR_AWARE_V2: isize = -4;
const JOB_EXTENDED_LIMITS: i32 = 9;
const JOB_KILL_ON_CLOSE: u32 = 0x2000;
const JOB_PROCESS_IDS: i32 = 3;
/// Most processes of a job looked at.
const MAX_JOB_PROCESSES: usize = 1024;

const INPUT_MOUSE: u32 = 0;
const INPUT_KEYBOARD: u32 = 1;
pub(crate) const MOUSE_MOVE: u32 = 0x0001;
pub(crate) const MOUSE_LEFT_DOWN: u32 = 0x0002;
pub(crate) const MOUSE_LEFT_UP: u32 = 0x0004;
pub(crate) const MOUSE_RIGHT_DOWN: u32 = 0x0008;
pub(crate) const MOUSE_RIGHT_UP: u32 = 0x0010;
pub(crate) const MOUSE_WHEEL: u32 = 0x0800;
pub(crate) const MOUSE_HWHEEL: u32 = 0x1000;
const MOUSE_ABSOLUTE: u32 = 0x8000;
/// Steps that an absolute mouse position divides each side of the screen in.
const MOUSE_RANGE: i64 = 65_536;
const KEY_EXTENDED: u32 = 0x0001;
const KEY_UP: u32 = 0x0002;
const KEY_UNICODE: u32 = 0x0004;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ScreenPoint {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MouseInput {
    dx: i32,
    dy: i32,
    data: i32,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct KeyInput {
    key: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
union InputData {
    mouse: MouseInput,
    key: KeyInput,
}

/// One event of the mouse or the keyboard, for [`send`].
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Event {
    kind: u32,
    data: InputData,
}

/// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`.
#[repr(C)]
#[derive(Default)]
struct JobLimits {
    process_time: i64,
    job_time: i64,
    flags: u32,
    working_set: [usize; 2],
    active_processes: u32,
    affinity: usize,
    priority: [u32; 2],
    io_counters: [u64; 6],
    memory: [usize; 4],
}

/// `JOBOBJECT_BASIC_PROCESS_ID_LIST`.
#[repr(C)]
struct JobProcesses {
    assigned: u32,
    listed: u32,
    ids: [usize; MAX_JOB_PROCESSES],
}

type OnWindow = unsafe extern "system" fn(isize, isize) -> Bool;

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(each: OnWindow, context: isize) -> Bool;
    fn IsWindowVisible(window: isize) -> Bool;
    fn GetWindowThreadProcessId(window: isize, process: *mut u32) -> u32;
    fn GetWindowLongW(window: isize, index: i32) -> i32;
    fn GetWindow(window: isize, relation: u32) -> isize;
    fn GetAncestor(window: isize, relation: u32) -> isize;
    fn GetWindowRect(window: isize, rect: *mut Rect) -> Bool;
    fn SetWindowPos(
        window: isize,
        after: isize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> Bool;
    fn ShowWindow(window: isize, how: i32) -> Bool;
    fn IsIconic(window: isize) -> Bool;
    fn IsZoomed(window: isize) -> Bool;
    fn SetForegroundWindow(window: isize) -> Bool;
    fn GetForegroundWindow() -> isize;
    fn PostMessageW(window: isize, message: u32, wide: usize, long: isize) -> Bool;
    fn GetSystemMetrics(index: i32) -> i32;
    fn MonitorFromPoint(at: ScreenPoint, otherwise: u32) -> isize;
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    fn SendInput(count: u32, events: *const Event, size: i32) -> u32;
    fn VkKeyScanW(character: u16) -> i16;
    fn MapVirtualKeyW(code: u32, kind: u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(security: *const c_void, name: *const u16) -> RawHandle;
    fn SetInformationJobObject(
        job: RawHandle,
        class: i32,
        information: *const c_void,
        size: u32,
    ) -> Bool;
    fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> Bool;
    fn QueryInformationJobObject(
        job: RawHandle,
        class: i32,
        information: *mut c_void,
        size: u32,
        written: *mut u32,
    ) -> Bool;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(
        window: isize,
        attribute: u32,
        value: *mut c_void,
        size: u32,
    ) -> HResult;
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: isize, kind: i32, x: *mut u32, y: *mut u32) -> HResult;
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the structures of this module are a few bytes long"
)]
const fn size_of<T>() -> u32 {
    std::mem::size_of::<T>() as u32
}

fn check(done: Bool) -> io::Result<()> {
    if done == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// While it lives, this thread measures the screen in real pixels, whatever its scale.
pub(crate) struct RealPixels {
    before: isize,
}

impl RealPixels {
    pub(crate) fn measure() -> Self {
        // SAFETY: takes a constant and touches only this thread.
        let before = unsafe { SetThreadDpiAwarenessContext(DPI_PER_MONITOR_AWARE_V2) };
        Self { before }
    }
}

impl Drop for RealPixels {
    fn drop(&mut self) {
        if self.before != 0 {
            // SAFETY: gives back the value the same function returned.
            unsafe { SetThreadDpiAwarenessContext(self.before) };
        }
    }
}

/// Pixels of the primary screen, in [`RealPixels`].
pub(crate) fn screen_size() -> [i32; 2] {
    // SAFETY: only reads.
    [SM_CXSCREEN, SM_CYSCREEN].map(|side| unsafe { GetSystemMetrics(side) })
}

/// How many pixels a logical unit has on the primary screen.
pub(crate) fn screen_scale() -> f64 {
    let [mut x, mut y] = [0; 2];
    // SAFETY: both pointers are to live integers.
    let status = unsafe {
        let origin = ScreenPoint { x: 0, y: 0 };
        let monitor = MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y)
    };
    if status < 0 || x == 0 {
        return 1.0;
    }
    f64::from(x) / UNSCALED_DPI
}

/// A window at the top level. It may be gone by the time it is used, which every method takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window(isize);

impl Window {
    /// Every window that a person can see, the front ones first.
    pub(crate) fn visible() -> Vec<Self> {
        unsafe extern "system" fn add(window: isize, found: isize) -> Bool {
            // SAFETY: `found` is the vector that `visible` lends for the time of the call.
            unsafe { (*(found as *mut Vec<Window>)).push(Window(window)) };
            1
        }
        let mut found: Vec<Self> = Vec::new();
        // SAFETY: `add` only runs inside this call, while `found` is alive.
        unsafe { EnumWindows(add, &raw mut found as isize) };
        found.retain(|window| window.is_seen());
        found
    }

    /// The handle, as other parts of the API take it.
    pub(crate) const fn handle(self) -> isize {
        self.0
    }

    /// Whether the window is on screen: shown, not hidden by the system, and not empty.
    pub(crate) fn is_seen(self) -> bool {
        // SAFETY: only reads, and a handle of no window is an accepted value.
        if unsafe { IsWindowVisible(self.0) } == 0 {
            return false;
        }
        let hidden: u32 = self.attribute(DWMWA_CLOAKED).unwrap_or(0);
        let rect = self.rect();
        hidden == 0 && rect.right > rect.left && rect.bottom > rect.top
    }

    /// Whether the window is one an application starts with, and not a menu, a tooltip or a
    /// dialog of another window.
    pub(crate) fn is_main(self) -> bool {
        // SAFETY: only reads, and a handle of no window is an accepted value.
        unsafe {
            GetWindow(self.0, GW_OWNER) == 0
                && GetWindowLongW(self.0, GWL_EXSTYLE) & WS_EX_TOOLWINDOW == 0
        }
    }

    /// The window at the end of the chain of owners, which is itself for a main window.
    pub(crate) fn root_owner(self) -> Self {
        // SAFETY: only reads, and a handle of no window is an accepted value.
        Self(unsafe { GetAncestor(self.0, GA_ROOTOWNER) })
    }

    /// The id of the process the window belongs to; 0 when it is gone.
    pub(crate) fn process(self) -> u32 {
        let mut process = 0;
        // SAFETY: the pointer is to a live integer.
        unsafe { GetWindowThreadProcessId(self.0, &raw mut process) };
        process
    }

    fn attribute<T: Copy + Default>(self, attribute: u32) -> Option<T> {
        let mut value = T::default();
        let to = (&raw mut value).cast();
        // SAFETY: `value` has room for the size given, and any bytes make one of the integers
        // this module asks for.
        let status = unsafe { DwmGetWindowAttribute(self.0, attribute, to, size_of::<T>()) };
        (status >= 0).then_some(value)
    }

    fn rect(self) -> Rect {
        let mut rect = Rect::default();
        // SAFETY: the pointer is to a live structure.
        unsafe { GetWindowRect(self.0, &raw mut rect) };
        rect
    }

    /// The part a person sees. The rest is a border to grab that Windows leaves empty.
    fn seen_rect(self) -> Rect {
        self.attribute(DWMWA_EXTENDED_FRAME_BOUNDS)
            .unwrap_or_else(|| self.rect())
    }

    /// The left, top, width and height of the part a person sees, in pixels.
    pub(crate) fn bounds(self) -> [f64; 4] {
        let Rect {
            left,
            top,
            right,
            bottom,
        } = self.seen_rect();
        [left, top, right - left, bottom - top].map(f64::from)
    }

    /// Puts the window in the top left corner of the screen, over every other, and makes it
    /// `size` pixels when it is one that can be resized.
    ///
    /// What is placed is the frame that can be seen: Windows adds a border around it that cannot.
    pub(crate) fn place(self, size: [i32; 2]) -> io::Result<()> {
        // SAFETY: these take plain values, and a handle of no window is an accepted one.
        unsafe {
            if IsIconic(self.0) != 0 || IsZoomed(self.0) != 0 {
                ShowWindow(self.0, SW_RESTORE);
            }
            let outer = self.rect();
            let seen = self.seen_rect();
            let [left, top] = [seen.left - outer.left, seen.top - outer.top];
            let [right, bottom] = [outer.right - seen.right, outer.bottom - seen.bottom];
            let resizable = GetWindowLongW(self.0, GWL_STYLE) & WS_THICKFRAME != 0;
            check(SetWindowPos(
                self.0,
                HWND_TOPMOST,
                -left,
                -top,
                size[0] + left + right,
                size[1] + top + bottom,
                SWP_NOACTIVATE | if resizable { 0 } else { SWP_NOSIZE },
            ))
        }
    }

    /// Gives the window the keyboard; false when the system does not allow it.
    pub(crate) fn focus(self) -> bool {
        // SAFETY: these take plain values, and a handle of no window is an accepted one.
        unsafe {
            if GetForegroundWindow() == self.0 {
                return true;
            }
            // Windows only lets the program that made the last input change the window in front.
            let _ = send(&[Event::mouse(0, 0)]);
            SetForegroundWindow(self.0);
            GetForegroundWindow() == self.0
        }
    }

    /// The window that has the keyboard, if any.
    pub(crate) fn in_front() -> Self {
        // SAFETY: only reads.
        Self(unsafe { GetForegroundWindow() })
    }

    /// Asks the window to close, as its close button does.
    pub(crate) fn close(self) {
        // SAFETY: takes plain values, and a handle of no window is an accepted one.
        unsafe { PostMessageW(self.0, WM_CLOSE, 0, 0) };
    }
}

/// A process with everything it starts. All of it is stopped when dropped.
#[derive(Debug)]
pub(crate) struct Job(OwnedHandle);

impl Job {
    /// A job with `process` in it.
    pub(crate) fn of(process: RawHandle) -> io::Result<Self> {
        let limits = JobLimits {
            flags: JOB_KILL_ON_CLOSE,
            ..JobLimits::default()
        };
        // SAFETY: the handle is new, and the pointer is to a structure of the size given.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            check(Bool::from(!handle.is_null()))?;
            let job = Self(OwnedHandle::from_raw_handle(handle));
            check(SetInformationJobObject(
                handle,
                JOB_EXTENDED_LIMITS,
                (&raw const limits).cast(),
                size_of::<JobLimits>(),
            ))?;
            check(AssignProcessToJobObject(handle, process))?;
            Ok(job)
        }
    }

    /// Whether the process with the id `process` is in the job.
    pub(crate) fn has(&self, process: u32) -> bool {
        let mut list = JobProcesses {
            assigned: 0,
            listed: 0,
            ids: [0; MAX_JOB_PROCESSES],
        };
        // A list that is too long is cut, which is a failure that still fills it.
        // SAFETY: the pointer is to a structure of the size given.
        unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JOB_PROCESS_IDS,
                (&raw mut list).cast(),
                size_of::<JobProcesses>(),
                std::ptr::null_mut(),
            );
        }
        let ids = list.ids.iter().take(list.listed as usize);
        ids.copied().any(|id| id == process as usize)
    }
}

impl Event {
    /// `flags` of the mouse, which a wheel turns by `data`.
    pub(crate) const fn mouse(flags: u32, data: i32) -> Self {
        Self::mouse_at(flags, data, [0, 0])
    }

    const fn mouse_at(flags: u32, data: i32, [dx, dy]: [i32; 2]) -> Self {
        Self {
            kind: INPUT_MOUSE,
            data: InputData {
                mouse: MouseInput {
                    dx,
                    dy,
                    data,
                    flags,
                    time: 0,
                    extra: 0,
                },
            },
        }
    }

    /// The pointer moves to the pixel `at` of a primary screen of `screen` pixels.
    pub(crate) fn move_to(at: [i32; 2], screen: [i32; 2]) -> Self {
        let place = [0, 1].map(|axis: usize| {
            let side = i64::from(screen[axis].max(1));
            // Rounded up, because Windows rounds down on the way back to pixels.
            let step = (i64::from(at[axis].clamp(0, screen[axis] - 1)) * MOUSE_RANGE + side - 1)
                .div_euclid(side);
            i32::try_from(step).unwrap_or(i32::MAX)
        });
        Self::mouse_at(MOUSE_MOVE | MOUSE_ABSOLUTE, 0, place)
    }

    const fn keyboard(key: u16, scan: u16, flags: u32) -> Self {
        Self {
            kind: INPUT_KEYBOARD,
            data: InputData {
                key: KeyInput {
                    key,
                    scan,
                    flags,
                    time: 0,
                    extra: 0,
                },
            },
        }
    }

    /// The key with the virtual key code `key` goes down or `up`.
    pub(crate) fn key(key: u16, up: bool) -> Self {
        // SAFETY: only reads the keyboard layout.
        let scan = unsafe { MapVirtualKeyW(key.into(), 0) };
        let mut flags = if up { KEY_UP } else { 0 };
        // Page Up to Delete, and the Windows key: without this they are the numeric keypad's.
        if matches!(key, 0x21..=0x28 | 0x2d | 0x2e | 0x5b) {
            flags |= KEY_EXTENDED;
        }
        Self::keyboard(key, u16::try_from(scan).unwrap_or(0), flags)
    }

    /// Writes one UTF-16 unit, whatever the keyboard's layout.
    pub(crate) fn unit(unit: u16) -> [Self; 2] {
        [0, KEY_UP].map(|flags| Self::keyboard(0, unit, KEY_UNICODE | flags))
    }
}

/// The virtual key code of the key that writes `character` on this keyboard's layout, alone or
/// with modifiers.
pub(crate) fn key_of(character: char) -> Option<u16> {
    let mut units = [0; 2];
    let [unit] = character.encode_utf16(&mut units) else {
        return None;
    };
    // SAFETY: only reads the keyboard layout.
    let found = unsafe { VkKeyScanW(*unit) };
    (found != -1).then_some(found.cast_unsigned() & 0xff)
}

/// Makes `events` happen, one right after the other.
pub(crate) fn send(events: &[Event]) -> io::Result<()> {
    let count = u32::try_from(events.len()).unwrap_or(u32::MAX);
    let size = size_of::<Event>().cast_signed();
    // SAFETY: the pointer and the count are of the same slice.
    let sent = unsafe { SendInput(count, events.as_ptr(), size) };
    if sent == count {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes Windows checks calls against.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn structures_are_as_large_as_windows_expects() {
        assert_eq!(size_of::<Event>(), 40);
        assert_eq!(size_of::<JobLimits>(), 144);
    }

    #[test]
    fn a_position_comes_back_to_the_same_pixel() {
        for side in [800, 1366, 1920, 3840] {
            for pixel in [0, 1, 7, side / 3, side - 1] {
                let event = Event::move_to([pixel, pixel], [side, side]);
                // SAFETY: `move_to` makes a mouse event.
                let steps = i64::from(unsafe { event.data.mouse }.dx);
                assert_eq!(steps * i64::from(side) / MOUSE_RANGE, i64::from(pixel));
            }
        }
    }
}

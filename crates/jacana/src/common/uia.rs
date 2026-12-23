//! Reads the tree of a window through UI Automation, the accessibility API of Windows.
//!
//! It is a COM API, called here through its interfaces' tables of functions, which never change:
//! a number is the place of a function in the table of its interface.

use crate::common::win32::{HResult, RealPixels, Window};
use crate::session::CaptureError;
use jacana_protocol::{Rect, WidgetKind, WidgetNode, WidgetState};
use std::collections::HashSet;
use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Longest a target may take to describe itself. One that hangs never answers.
const TREE_LIMIT: Duration = Duration::from_secs(30);
/// Longest label and value kept of a widget, in characters.
const MAX_LABEL: usize = 120;
const MAX_VALUE: usize = 256;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const CLSID_UI_AUTOMATION: Guid = Guid(
    0xff48_dba4,
    0x60ef,
    0x4201,
    [0xaa, 0x87, 0x54, 0x10, 0x3e, 0xef, 0x59, 0x4e],
);
const IID_UI_AUTOMATION: Guid = Guid(
    0x30cb_e57d,
    0xd9d0,
    0x452a,
    [0xab, 0x13, 0x7a, 0xc5, 0xac, 0x48, 0x25, 0xee],
);
const COINIT_MULTITHREADED: u32 = 0;
const CLSCTX_INPROC_SERVER: u32 = 1;

/// Places of functions in the tables of the interfaces named.
const UNKNOWN_RELEASE: usize = 2;
const AUTOMATION_ELEMENT_FROM_HANDLE: usize = 6;
const AUTOMATION_CREATE_WALKER: usize = 13;
const AUTOMATION_CREATE_CACHE_REQUEST: usize = 20;
const AUTOMATION_CREATE_TRUE_CONDITION: usize = 21;
const CACHE_ADD_PROPERTY: usize = 3;
const WALKER_FIRST_CHILD: usize = 10;
const WALKER_NEXT_SIBLING: usize = 12;
const ELEMENT_UPDATED_CACHE: usize = 9;
const ELEMENT_CACHED_PROPERTY: usize = 13;

const PROPERTY_BOUNDS: i32 = 30001;
const PROPERTY_CONTROL_TYPE: i32 = 30003;
const PROPERTY_NAME: i32 = 30005;
const PROPERTY_HAS_FOCUS: i32 = 30008;
const PROPERTY_IS_ENABLED: i32 = 30010;
const PROPERTY_AUTOMATION_ID: i32 = 30011;
/// Whether a person using the application would call it a widget.
const PROPERTY_IS_CONTROL: i32 = 30016;
const PROPERTY_IS_PASSWORD: i32 = 30019;
const PROPERTY_IS_OFFSCREEN: i32 = 30022;
const PROPERTY_FRAMEWORK: i32 = 30024;
const PROPERTY_VALUE: i32 = 30045;
const PROPERTY_IS_SELECTED: i32 = 30079;
const PROPERTY_TOGGLE: i32 = 30086;
/// Everything read of a widget, asked for together: each question is a trip to the target.
const PROPERTIES: [i32; 13] = [
    PROPERTY_IS_CONTROL,
    PROPERTY_BOUNDS,
    PROPERTY_CONTROL_TYPE,
    PROPERTY_NAME,
    PROPERTY_HAS_FOCUS,
    PROPERTY_IS_ENABLED,
    PROPERTY_AUTOMATION_ID,
    PROPERTY_IS_PASSWORD,
    PROPERTY_IS_OFFSCREEN,
    PROPERTY_FRAMEWORK,
    PROPERTY_VALUE,
    PROPERTY_IS_SELECTED,
    PROPERTY_TOGGLE,
];

/// The control types, in the order of their numbers from the first.
const FIRST_CONTROL_TYPE: i32 = 50000;
const CONTROL_TYPES: [&str; 41] = [
    "Button",
    "Calendar",
    "CheckBox",
    "ComboBox",
    "Edit",
    "Hyperlink",
    "Image",
    "ListItem",
    "List",
    "Menu",
    "MenuBar",
    "MenuItem",
    "ProgressBar",
    "RadioButton",
    "ScrollBar",
    "Slider",
    "Spinner",
    "StatusBar",
    "Tab",
    "TabItem",
    "Text",
    "ToolBar",
    "ToolTip",
    "Tree",
    "TreeItem",
    "Custom",
    "Group",
    "Thumb",
    "DataGrid",
    "DataItem",
    "Document",
    "SplitButton",
    "Window",
    "Pane",
    "Header",
    "HeaderItem",
    "Table",
    "TitleBar",
    "Separator",
    "SemanticZoom",
    "AppBar",
];

/// Says when a widget does not have a property, instead of giving its default: a button that
/// cannot be toggled would be neither on nor off.
const IGNORE_DEFAULTS: i32 = 1;

const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_BOOL: u16 = 11;
const VT_ARRAY_OF_R8: u16 = 0x2005;
/// Left, top, width and height.
const BOUNDS_LEN: i32 = 4;

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, how: u32) -> HResult;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: *mut c_void,
        context: u32,
        interface: *const Guid,
        object: *mut *mut c_void,
    ) -> HResult;
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    fn VariantClear(variant: *mut Variant) -> HResult;
    fn SysStringLen(string: *const u16) -> u32;
    fn SafeArrayGetElement(
        array: *const c_void,
        index: *const i32,
        element: *mut c_void,
    ) -> HResult;
}

/// A value of any type, as COM hands it over.
#[repr(C)]
struct Variant {
    kind: u16,
    reserved: [u16; 3],
    data: [usize; 2],
}

impl Variant {
    const EMPTY: Self = Self {
        kind: 0,
        reserved: [0; 3],
        data: [0; 2],
    };

    #[expect(
        clippy::cast_possible_truncation,
        reason = "a number takes the low half of the data"
    )]
    fn number(&self) -> Option<i32> {
        (self.kind == VT_I4).then_some((self.data[0] as u32).cast_signed())
    }

    fn flag(&self) -> Option<bool> {
        (self.kind == VT_BOOL).then_some(self.data[0] & 0xffff != 0)
    }

    fn text(&self) -> Option<String> {
        let string = self.data[0] as *const u16;
        if self.kind != VT_BSTR || string.is_null() {
            return None;
        }
        // SAFETY: the kind says that this is a string of that length, which lives as long as
        // the variant.
        let units = unsafe { std::slice::from_raw_parts(string, SysStringLen(string) as usize) };
        let text = String::from_utf16_lossy(units).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    fn rect(&self) -> Option<[f64; 4]> {
        if self.kind != VT_ARRAY_OF_R8 || self.data[0] == 0 {
            return None;
        }
        let mut sides = [0.0_f64; 4];
        for (index, side) in (0..BOUNDS_LEN).zip(&mut sides) {
            let to = (&raw mut *side).cast();
            // SAFETY: the kind says that this is an array of `f64`, and `side` has room for one.
            let status =
                unsafe { SafeArrayGetElement(self.data[0] as *const c_void, &raw const index, to) };
            if status < 0 {
                return None;
            }
        }
        sides.iter().all(|side| side.is_finite()).then_some(sides)
    }
}

impl Drop for Variant {
    fn drop(&mut self) {
        // SAFETY: the variant is whole, and what it owns is not used again.
        unsafe { VariantClear(&raw mut *self) };
    }
}

/// An object of a COM interface, which is released when dropped.
struct Object(NonNull<c_void>);

impl Object {
    /// The function at `place` in the table of the object's interface.
    ///
    /// # Safety
    ///
    /// `F` must be the type of that function.
    unsafe fn function<F: Copy>(&self, place: usize) -> F {
        const { assert!(size_of::<F>() == size_of::<usize>()) }
        // SAFETY: an object starts with a pointer to its table, and the caller vouches for `F`.
        unsafe {
            let table = self.0.cast::<*const F>().read();
            table.add(place).read()
        }
    }

    fn pointer(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    /// The object a call wrote to `to`, or `None` for null, which means that there is none.
    fn made(call: impl FnOnce(*mut *mut c_void) -> HResult) -> Result<Option<Self>, HResult> {
        let mut object = null_mut();
        let status = call(&raw mut object);
        if status < 0 {
            return Err(status);
        }
        Ok(NonNull::new(object).map(Self))
    }

    /// Calls a function that only takes where to put the object it makes.
    ///
    /// # Safety
    ///
    /// The function at `place` must be one of those.
    unsafe fn make(&self, place: usize) -> Result<Option<Self>, HResult> {
        type Make = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult;
        // SAFETY: the caller vouches for the type, and the object is alive.
        Self::made(|to| unsafe { self.function::<Make>(place)(self.pointer(), to) })
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        type Release = unsafe extern "system" fn(*mut c_void) -> u32;
        // SAFETY: every interface has this function there, and the object is not used again.
        unsafe { self.function::<Release>(UNKNOWN_RELEASE)(self.pointer()) };
    }
}

/// COM on this thread, for as long as it lives.
struct Com;

impl Com {
    fn start() -> Result<Self, HResult> {
        // SAFETY: a new thread has nothing that this could change.
        let status = unsafe { CoInitializeEx(null_mut(), COINIT_MULTITHREADED) };
        if status < 0 { Err(status) } else { Ok(Self) }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs with the call in `start`; every object is declared after it.
        unsafe { CoUninitialize() };
    }
}

/// What a tree says about the window it was read from.
pub(crate) struct Reading {
    pub(crate) root: WidgetNode,
    /// The toolkit that drew the window, by the name UI Automation gives it.
    pub(crate) framework: Option<String>,
}

struct Reader {
    automation: Object,
    walker: Object,
    cache: Object,
    /// Pixels a logical unit has.
    scale: f64,
    /// Ids given to widgets so far.
    ids: HashSet<String>,
}

const E_POINTER: HResult = 0x8000_4003_u32.cast_signed();

impl Reader {
    fn new(scale: f64) -> Result<Self, HResult> {
        type AddProperty = unsafe extern "system" fn(*mut c_void, i32) -> HResult;
        type CreateWalker =
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HResult;
        // SAFETY: the pointers are to constants, and the interface asked for is the one used.
        let automation = Object::made(|to| unsafe {
            CoCreateInstance(
                &CLSID_UI_AUTOMATION,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_UI_AUTOMATION,
                to,
            )
        })?
        .ok_or(E_POINTER)?;
        // SAFETY: both functions only take where to put what they make.
        let (cache, everything) = unsafe {
            (
                automation.make(AUTOMATION_CREATE_CACHE_REQUEST)?,
                automation.make(AUTOMATION_CREATE_TRUE_CONDITION)?,
            )
        };
        let cache = cache.ok_or(E_POINTER)?;
        let everything = everything.ok_or(E_POINTER)?;
        // SAFETY: this is `IUIAutomation::CreateTreeWalker`.
        let walker = Object::made(|to| unsafe {
            automation.function::<CreateWalker>(AUTOMATION_CREATE_WALKER)(
                automation.pointer(),
                everything.pointer(),
                to,
            )
        })?;
        for property in PROPERTIES {
            // SAFETY: this is `IUIAutomationCacheRequest::AddProperty`.
            let status = unsafe {
                cache.function::<AddProperty>(CACHE_ADD_PROPERTY)(cache.pointer(), property)
            };
            if status < 0 {
                return Err(status);
            }
        }
        Ok(Self {
            automation,
            walker: walker.ok_or(E_POINTER)?,
            cache,
            scale,
            ids: HashSet::new(),
        })
    }

    fn window(&self, window: Window) -> Result<Object, HResult> {
        type FromHandle =
            unsafe extern "system" fn(*mut c_void, isize, *mut *mut c_void) -> HResult;
        type UpdatedCache =
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HResult;
        // SAFETY: this is `IUIAutomation::ElementFromHandle`.
        let element = Object::made(|to| unsafe {
            self.automation
                .function::<FromHandle>(AUTOMATION_ELEMENT_FROM_HANDLE)(
                self.automation.pointer(),
                window.handle(),
                to,
            )
        })?
        .ok_or(E_POINTER)?;
        // SAFETY: this is `IUIAutomationElement::BuildUpdatedCache`.
        Object::made(|to| unsafe {
            element.function::<UpdatedCache>(ELEMENT_UPDATED_CACHE)(
                element.pointer(),
                self.cache.pointer(),
                to,
            )
        })?
        .ok_or(E_POINTER)
    }

    /// The element that the walker's function at `place` finds from `element`. One that went
    /// away meanwhile is none.
    fn step(&self, place: usize, element: &Object) -> Option<Object> {
        type Step = unsafe extern "system" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut *mut c_void,
        ) -> HResult;
        // SAFETY: this is one of the walker's `Get...ElementBuildCache` functions.
        Object::made(|to| unsafe {
            self.walker.function::<Step>(place)(
                self.walker.pointer(),
                element.pointer(),
                self.cache.pointer(),
                to,
            )
        })
        .ok()
        .flatten()
    }

    fn property(element: &Object, property: i32) -> Variant {
        type Property = unsafe extern "system" fn(*mut c_void, i32, i32, *mut Variant) -> HResult;
        let mut value = Variant::EMPTY;
        // SAFETY: this is `IUIAutomationElement::GetCachedPropertyValueEx`. A failure leaves the
        // variant empty.
        unsafe {
            element.function::<Property>(ELEMENT_CACHED_PROPERTY)(
                element.pointer(),
                property,
                IGNORE_DEFAULTS,
                &raw mut value,
            )
        };
        value
    }

    /// `sides`, in pixels, as a rectangle in logical units.
    fn logical(&self, sides: [f64; 4]) -> Rect {
        let [x, y, width, height] = sides.map(|side| side / self.scale);
        Rect {
            x,
            y,
            width: width.max(0.0),
            height: height.max(0.0),
        }
    }

    /// `element` and everything in it. `path` is where it sits in the tree, which names it when
    /// its application does not.
    fn widget(&mut self, element: &Object, path: &str) -> WidgetNode {
        let get = |property| Self::property(element, property);
        let flag = |property| get(property).flag().unwrap_or(false);
        let number = get(PROPERTY_CONTROL_TYPE).number().unwrap_or_default();
        let role = usize::try_from(number - FIRST_CONTROL_TYPE)
            .ok()
            .and_then(|index| CONTROL_TYPES.get(index))
            .map_or("Unknown", |name| *name);
        let bounds = self.logical(get(PROPERTY_BOUNDS).rect().unwrap_or_default());
        let own_id = get(PROPERTY_AUTOMATION_ID).text();
        let id = own_id
            .filter(|id| !self.ids.contains(id))
            .unwrap_or_else(|| format!("{}-{path}", role.to_lowercase()));
        self.ids.insert(id.clone());
        let toggle = get(PROPERTY_TOGGLE).number();
        // A button that stays pressed.
        let kind = if role == "Button" && toggle.is_some() {
            WidgetKind::Switch
        } else {
            WidgetKind::from_uia_control_type(role)
        };
        let value = if flag(PROPERTY_IS_PASSWORD) {
            None
        } else {
            get(PROPERTY_VALUE).text()
        };
        let mut node = WidgetNode {
            id,
            role: role.to_owned(),
            kind,
            label: get(PROPERTY_NAME)
                .text()
                .map(|text| first(&text, MAX_LABEL)),
            value: value.map(|text| first(&text, MAX_VALUE)),
            bounds,
            state: WidgetState {
                visible: !flag(PROPERTY_IS_OFFSCREEN) && bounds.width > 0.0 && bounds.height > 0.0,
                enabled: get(PROPERTY_IS_ENABLED).flag().unwrap_or(true),
                focused: flag(PROPERTY_HAS_FOCUS),
                hovered: false,
                pressed: false,
                checked: toggle.map(|state| state == 1),
                selected: get(PROPERTY_IS_SELECTED).flag(),
            },
            style_hint: None,
            style: None,
            confidence: None,
            interactable: None,
            children: Vec::new(),
        };
        self.add_widgets(element, path, &mut node.children);
        node
    }

    /// Adds the widgets right inside `element` to `widgets`. Something in between that is not a
    /// widget, such as what an application only uses for its layout, gives its own instead.
    fn add_widgets(&mut self, element: &Object, path: &str, widgets: &mut Vec<WidgetNode>) {
        let mut next = self.step(WALKER_FIRST_CHILD, element);
        while let Some(child) = next {
            let is_widget = Self::property(&child, PROPERTY_IS_CONTROL).flag();
            if is_widget.unwrap_or(true) {
                let path = format!("{path}-{}", widgets.len());
                let widget = self.widget(&child, &path);
                widgets.push(widget);
            } else {
                self.add_widgets(&child, path, widgets);
            }
            next = self.step(WALKER_NEXT_SIBLING, &child);
        }
    }
}

fn first(text: &str, characters: usize) -> String {
    text.chars().take(characters).collect()
}

fn read_here(windows: &[Window], scale: f64) -> Result<Option<Reading>, HResult> {
    let _pixels = RealPixels::measure();
    let _com = Com::start()?;
    let mut reader = Reader::new(scale)?;
    let mut reading: Option<Reading> = None;
    for (index, window) in windows.iter().enumerate() {
        let element = match reader.window(*window) {
            Ok(element) => element,
            // A menu may have closed meanwhile, but there is no tree without the first window.
            Err(status) if index == 0 => return Err(status),
            Err(_) => continue,
        };
        let path = if index == 0 {
            "0".to_owned()
        } else {
            format!("w{index}")
        };
        let mut widget = reader.widget(&element, &path);
        // UI Automation counts the empty border around a window as part of it.
        widget.bounds = reader.logical(window.bounds());
        if let Some(reading) = &mut reading {
            reading.root.children.push(widget);
        } else {
            reading = Some(Reading {
                root: widget,
                framework: Reader::property(&element, PROPERTY_FRAMEWORK).text(),
            });
        }
    }
    Ok(reading)
}

/// The tree of the first of `windows`, with the others as the last things in it, in logical units
/// of `scale` pixels.
///
/// # Errors
///
/// A target error when it cannot be read, or takes too long.
pub(crate) fn read(windows: Vec<Window>, scale: f64) -> Result<Reading, CaptureError> {
    let (deliver, delivery) = mpsc::channel();
    // On a thread of its own: COM is set up per thread, and a call to a target that hangs has no
    // time limit, so it is left behind.
    thread::spawn(move || {
        let _ = deliver.send(read_here(&windows, scale));
    });
    match delivery.recv_timeout(TREE_LIMIT) {
        Ok(Ok(Some(reading))) => Ok(reading),
        Ok(Ok(None)) => Err(CaptureError::target("the target has no window")),
        Ok(Err(status)) => Err(CaptureError::target(format!(
            "UI Automation cannot read the target's window: {}",
            std::io::Error::from_raw_os_error(status)
        ))),
        Err(_) => Err(CaptureError::target(format!(
            "the target did not describe its window within {TREE_LIMIT:?}"
        ))),
    }
}

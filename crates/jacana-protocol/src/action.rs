use serde::{Deserialize, Serialize};

/// Action dispatched to the target application through the middleware adapter.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum UiAction {
    Click {
        target_id: String,
    },
    ClickAt {
        x: f64,
        y: f64,
    },
    Hover {
        target_id: String,
    },
    Focus {
        target_id: String,
    },
    /// Types `text` into the widget identified by `target_id`, replacing what it holds, or, when
    /// that is empty, into whatever has the focus.
    TypeText {
        target_id: String,
        text: String,
    },
    PressKey {
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    /// Scrolls by `dx` and `dy` pixels: the page by turning the mouse wheel where the pointer is, or,
    /// with a `target_id`, that element (or the closest ancestor that scrolls) without moving the
    /// pointer, on backends that act on elements.
    Scroll {
        target_id: Option<String>,
        dx: f64,
        dy: f64,
    },
    /// Brings the element on screen, without moving the pointer.
    ScrollIntoView {
        target_id: String,
    },
    /// Scrolls the element, or the page when `target_id` is `None`, to an absolute offset in
    /// pixels.
    ScrollTo {
        target_id: Option<String>,
        x: f64,
        y: f64,
    },
    /// Scrolls the element, or the page when `target_id` is `None`, down to its end.
    ScrollToEnd {
        target_id: Option<String>,
    },
    /// Double-clicks the element identified by `target_id`.
    DoubleClick {
        target_id: String,
    },
    /// Right-clicks (context click) the element identified by `target_id`.
    RightClick {
        target_id: String,
    },
    /// Drags the pointer from `from` to `to` in logical coordinates, optionally interpolating
    /// across `steps` intermediate moves.
    Drag {
        from: [f64; 2],
        to: [f64; 2],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<u32>,
    },
    /// Touch swipe gesture from `from` to `to` in logical coordinates.
    Swipe {
        from: [f64; 2],
        to: [f64; 2],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    /// Two-finger pinch gesture around `center` by `scale` (`> 1.0` zoom in, `< 1.0` zoom out).
    Pinch {
        center: [f64; 2],
        scale: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    WaitMs {
        ms: u64,
    },
}

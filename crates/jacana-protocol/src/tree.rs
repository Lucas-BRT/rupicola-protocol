use crate::geometry::{CoordinateSpace, Rect};
use serde::{Deserialize, Serialize};

/// UI toolkit or rendering middleware running inside the target application.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolkitKind {
    WebDom,
    Iced,
    Cosmic,
    Egui,
    Gtk4,
    Tauri,
    Qt,
    /// The Android view system.
    Android,
    Other(String),
}

/// Where a snapshot came from, so a reader knows how much to trust its shape.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SnapshotSource {
    /// A web page's DOM.
    Dom,
    /// The desktop accessibility bus (AT-SPI).
    Atspi,
    /// Android's UI Automator.
    Uiautomator,
    /// UI Automation, the accessibility API of Windows.
    Uia,
    /// A vision or OCR detector operating on the captured frame.
    Vision,
    /// Native accessibility/DOM tree fused with vision detections.
    Hybrid,
    /// An adapter inside the application, speaking this protocol.
    #[default]
    Adapter,
}

/// What a widget is, in one small vocabulary that every platform maps onto, so "all the
/// buttons" means the same on the web, on Android and on a desktop. The platform's own name
/// for the widget stays in [`WidgetNode::role`].
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WidgetKind {
    Button,
    Link,
    Text,
    Heading,
    Image,
    TextBox,
    Checkbox,
    Radio,
    Switch,
    Slider,
    ComboBox,
    List,
    ListItem,
    Tab,
    Menu,
    MenuItem,
    Dialog,
    Window,
    /// A container that only holds other widgets.
    Group,
    /// Anything the vocabulary has no word for, and any word a newer sender adds.
    #[default]
    #[serde(other)]
    Other,
}

impl WidgetKind {
    /// Returns `true` when this widget kind accepts direct user interaction.
    #[must_use]
    pub const fn is_interactive(self) -> bool {
        matches!(
            self,
            Self::Button
                | Self::Link
                | Self::TextBox
                | Self::Checkbox
                | Self::Radio
                | Self::Switch
                | Self::Slider
                | Self::ComboBox
                | Self::Tab
                | Self::MenuItem
        )
    }

    /// The kind of a DOM element, from its ARIA role or, failing that, its tag name.
    #[must_use]
    pub fn from_dom(role: &str) -> Self {
        match role.to_ascii_lowercase().as_str() {
            "button" | "submit" | "reset" => Self::Button,
            "a" | "link" => Self::Link,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "heading" => Self::Heading,
            "img" | "image" | "svg" | "canvas" | "video" | "picture" => Self::Image,
            "textbox" | "textarea" | "searchbox" | "input" => Self::TextBox,
            "checkbox" => Self::Checkbox,
            "radio" => Self::Radio,
            "switch" => Self::Switch,
            "slider" | "range" => Self::Slider,
            "select" | "combobox" | "listbox" => Self::ComboBox,
            "ul" | "ol" | "list" | "menubar" => Self::List,
            "li" | "listitem" | "option" => Self::ListItem,
            "tab" => Self::Tab,
            "menu" => Self::Menu,
            "menuitem" => Self::MenuItem,
            "dialog" | "alertdialog" => Self::Dialog,
            "p" | "span" | "label" | "text" | "strong" | "em" | "small" | "code" => Self::Text,
            "div" | "section" | "article" | "nav" | "main" | "header" | "footer" | "aside"
            | "form" | "group" | "toolbar" | "tablist" | "body" | "html" => Self::Group,
            _ => Self::Other,
        }
    }

    /// The kind of an Android view, from its class name (`android.widget.Button`, or a
    /// library's subclass such as `com.google.android.material.button.MaterialButton`).
    #[must_use]
    pub fn from_android_class(class: &str) -> Self {
        /// Ordered Android class substring rules (most specific first: e.g. `RadioButton`
        /// and `CheckBox` match before `Button`).
        const ANDROID_CLASS_RULES: &[(&str, WidgetKind)] = &[
            ("RadioButton", WidgetKind::Radio),
            ("CheckBox", WidgetKind::Checkbox),
            ("CheckedTextView", WidgetKind::Checkbox),
            ("Switch", WidgetKind::Switch),
            ("ToggleButton", WidgetKind::Switch),
            ("Button", WidgetKind::Button),
            ("EditText", WidgetKind::TextBox),
            ("TextInput", WidgetKind::TextBox),
            ("AutoComplete", WidgetKind::TextBox),
            ("SeekBar", WidgetKind::Slider),
            ("Slider", WidgetKind::Slider),
            ("Spinner", WidgetKind::ComboBox),
            ("ImageView", WidgetKind::Image),
            ("Image", WidgetKind::Image),
            ("TextView", WidgetKind::Text),
            ("TabLayout", WidgetKind::Tab),
            ("TabWidget", WidgetKind::Tab),
            ("RecyclerView", WidgetKind::List),
            ("ListView", WidgetKind::List),
            ("GridView", WidgetKind::List),
            ("Dialog", WidgetKind::Dialog),
            ("Layout", WidgetKind::Group),
            ("ViewGroup", WidgetKind::Group),
            ("ScrollView", WidgetKind::Group),
        ];

        let name = class.rsplit('.').next().unwrap_or(class);
        if name == "View" {
            return Self::Group;
        }
        ANDROID_CLASS_RULES
            .iter()
            .find_map(|(part, kind)| name.contains(part).then_some(*kind))
            .unwrap_or(Self::Other)
    }

    /// The kind of a Linux AT-SPI accessible node, from its role name (for example
    /// `"push button"`, `"text"`, `"check box"`, `"frame"`).
    #[must_use]
    pub fn from_atspi_role(role: &str) -> Self {
        const ATSPI_ROLE_RULES: &[(&str, WidgetKind)] = &[
            ("push button", WidgetKind::Button),
            ("button", WidgetKind::Button),
            ("link", WidgetKind::Link),
            ("text", WidgetKind::TextBox),
            ("entry", WidgetKind::TextBox),
            ("password text", WidgetKind::TextBox),
            ("spin button", WidgetKind::TextBox),
            ("check box", WidgetKind::Checkbox),
            ("radio button", WidgetKind::Radio),
            ("toggle button", WidgetKind::Switch),
            ("switch", WidgetKind::Switch),
            ("slider", WidgetKind::Slider),
            ("combo box", WidgetKind::ComboBox),
            ("page tab", WidgetKind::Tab),
            ("menu item", WidgetKind::MenuItem),
            ("check menu item", WidgetKind::MenuItem),
            ("radio menu item", WidgetKind::MenuItem),
            ("menu", WidgetKind::Menu),
            ("label", WidgetKind::Text),
            ("static", WidgetKind::Text),
            ("heading", WidgetKind::Heading),
            ("image", WidgetKind::Image),
            ("icon", WidgetKind::Image),
            ("list item", WidgetKind::ListItem),
            ("list", WidgetKind::List),
            ("dialog", WidgetKind::Dialog),
            ("alert", WidgetKind::Dialog),
            ("frame", WidgetKind::Window),
            ("window", WidgetKind::Window),
            ("panel", WidgetKind::Group),
            ("filler", WidgetKind::Group),
            ("scroll pane", WidgetKind::Group),
            ("tool bar", WidgetKind::Group),
            ("grouping", WidgetKind::Group),
            ("page tab list", WidgetKind::Group),
        ];

        let normalized = role.trim().to_ascii_lowercase();
        ATSPI_ROLE_RULES
            .iter()
            .find_map(|(name, kind)| (normalized == *name).then_some(*kind))
            .unwrap_or(Self::Other)
    }

    /// The kind of a Windows UI Automation element, from the name of its control type (for
    /// example `"Button"`, `"Edit"`, `"TabItem"`).
    #[must_use]
    pub fn from_uia_control_type(name: &str) -> Self {
        match name {
            "Button" | "SplitButton" => Self::Button,
            "Hyperlink" => Self::Link,
            "Text" => Self::Text,
            "Image" => Self::Image,
            "Edit" | "Spinner" => Self::TextBox,
            "CheckBox" => Self::Checkbox,
            "RadioButton" => Self::Radio,
            "Slider" => Self::Slider,
            "ComboBox" => Self::ComboBox,
            "List" | "Tree" | "DataGrid" | "Table" => Self::List,
            "ListItem" | "TreeItem" | "DataItem" => Self::ListItem,
            "TabItem" => Self::Tab,
            "Menu" | "MenuBar" => Self::Menu,
            "MenuItem" => Self::MenuItem,
            "Window" => Self::Window,
            "Document" | "Group" | "Header" | "Pane" | "StatusBar" | "Tab" | "TitleBar"
            | "ToolBar" | "AppBar" => Self::Group,
            _ => Self::Other,
        }
    }
}

/// Interactive state flags reported by a widget or DOM node.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "wire flags representing independent widget states"
)]
pub struct WidgetState {
    #[serde(default)]
    pub visible: bool,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub hovered: bool,
    #[serde(default)]
    pub pressed: bool,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub selected: Option<bool>,
}

/// Computed style properties reported for a DOM widget when available.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ComputedStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size_px: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow_x: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow_y: Option<String>,
}

/// Node in a captured UI tree.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WidgetNode {
    pub id: String,
    /// The platform's own name for the widget: an ARIA role or tag, an Android class.
    pub role: String,
    /// What the widget is, in the vocabulary every platform shares.
    #[serde(default)]
    pub kind: WidgetKind,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    pub bounds: Rect,
    #[serde(default)]
    pub state: WidgetState,
    #[serde(default)]
    pub style_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<ComputedStyle>,
    /// Detector confidence score in `[0.0, 1.0]` for vision-derived nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f32>,
    /// Explicit interactability override (for example a clickable icon detected by vision).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactable: Option<bool>,
    #[serde(default)]
    pub children: Vec<WidgetNode>,
}

impl WidgetNode {
    /// Returns `true` when this node is visible, has valid bounds, and is an interactive control.
    #[must_use]
    pub fn is_interactive(&self) -> bool {
        self.state.visible
            && self.bounds.is_valid()
            && self
                .interactable
                .unwrap_or_else(|| self.kind.is_interactive())
    }
}

/// One numbered Set-of-Mark entry linking a visual overlay index to a [`WidgetNode`].
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SomMark {
    /// 1-based mark index drawn on the Set-of-Mark overlay image.
    pub mark_id: u32,
    /// Matching [`WidgetNode::id`] in the [`UiSnapshot`].
    pub node_id: String,
    pub kind: WidgetKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub bounds: Rect,
}

/// Deterministic mapping from 1-based Set-of-Mark overlay indices to widget nodes.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct SomIndex {
    pub marks: Vec<SomMark>,
}

impl SomIndex {
    /// Number of interactive marks in this index.
    #[must_use]
    pub fn len(&self) -> usize {
        self.marks.len()
    }

    /// Returns `true` when no interactive widgets were marked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// Looks up the [`WidgetNode::id`] for a 1-based `mark_id`.
    #[must_use]
    pub fn node_id(&self, mark_id: u32) -> Option<&str> {
        self.marks
            .iter()
            .find(|mark| mark.mark_id == mark_id)
            .map(|mark| mark.node_id.as_str())
    }
}

/// Flattened bounding-box entry extracted from a [`UiSnapshot`].
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetBox {
    pub id: String,
    pub role: String,
    pub kind: WidgetKind,
    pub label: Option<String>,
    pub bounds: Rect,
    pub state: WidgetState,
}

/// Complete UI tree snapshot at a single point in time.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct UiSnapshot {
    pub protocol_version: u32,
    pub app_id: String,
    pub toolkit: ToolkitKind,
    #[serde(default)]
    pub title: Option<String>,
    /// Size of the captured surface, in logical units.
    pub viewport: [u32; 2],
    /// Physical pixels per logical unit. Every `bounds` in the tree is logical, so the
    /// pixels of the screenshot taken at the same moment are `bounds * effective_scale()`
    /// in [`Self::coordinate_space`] (see [`crate::Rect::to_pixel_box_in_space`]).
    pub scale_factor: f64,
    /// Actual pixel ratio observed on the surface when it differs from or confirms
    /// [`Self::scale_factor`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_scale_factor: Option<f64>,
    /// Coordinate system in which widget bounds are expressed.
    #[serde(default)]
    pub coordinate_space: CoordinateSpace,
    pub timestamp_ms: u64,
    /// How the tree was obtained.
    #[serde(default)]
    pub source: SnapshotSource,
    pub root: WidgetNode,
}

impl UiSnapshot {
    /// Effective scale factor to apply when converting logical bounds to physical pixels.
    ///
    /// Uses [`Self::effective_scale_factor`] when present, finite, and strictly positive,
    /// falling back to [`Self::scale_factor`].
    #[must_use]
    pub fn effective_scale(&self) -> f64 {
        self.effective_scale_factor
            .filter(|scale| scale.is_finite() && *scale > 0.0)
            .unwrap_or(self.scale_factor)
    }

    /// Collects all visible nodes with valid bounding boxes in depth-first order.
    #[must_use]
    pub fn flatten_boxes(&self) -> Vec<WidgetBox> {
        let mut out = Vec::new();
        collect_boxes(&self.root, &mut out);
        out
    }

    /// Finds the first node matching `id` in depth-first order.
    #[must_use]
    pub fn find_by_id(&self, id: &str) -> Option<&WidgetNode> {
        find_node(&self.root, id)
    }

    /// Finds the first node whose `label` equals `label` in depth-first order.
    #[must_use]
    pub fn find_by_label(&self, label: &str) -> Option<&WidgetNode> {
        find_node_by_label(&self.root, label)
    }

    /// The same tree without any text a person could have typed or read: the window title and
    /// every label and value. Roles, kinds, bounds and states stay, so the layout can still be
    /// checked.
    #[must_use]
    pub fn without_text(&self) -> Self {
        let mut stripped = self.clone();
        stripped.title = None;
        strip_text(&mut stripped.root);
        stripped
    }

    /// Returns a pruned tree keeping only interactive widgets inside the viewport,
    /// dropping empty `Group` containers, off-screen nodes, duplicate child labels, and
    /// collapsing redundant single-child `Group` wrapper chains.
    #[must_use]
    pub fn prune_non_interactive(&self) -> Self {
        let mut pruned = self.clone();
        let viewport = self.viewport;
        pruned.root.children = pruned
            .root
            .children
            .iter()
            .filter_map(|child| prune_node(child, self.root.label.as_deref(), viewport))
            .collect();
        pruned
    }

    /// Formats the interactive Set-of-Mark elements as compact, token-efficient lines
    /// suitable for LLM prompts: `[1] button "Save note" (524,78,92,34) id=save-btn`.
    #[must_use]
    pub fn to_compact_text(&self) -> String {
        use std::fmt::Write as _;
        let som = self.to_som_index();
        let mut out = String::new();
        for mark in &som.marks {
            let kind = serde_json::to_value(mark.kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "other".to_owned());
            let label = mark
                .label
                .as_deref()
                .map(|l| format!(" \"{l}\""))
                .unwrap_or_default();
            let [x, y, w, h] = mark
                .bounds
                .to_pixel_box_in_space(self.coordinate_space, self.effective_scale());
            let _ = writeln!(
                out,
                "[{}] {kind}{label} ({x},{y},{w},{h}) id={}",
                mark.mark_id, mark.node_id
            );
        }
        out
    }

    /// Collects all visible interactive widgets in depth-first order with deterministic
    /// 1-based Set-of-Mark indices.
    #[must_use]
    pub fn to_som_index(&self) -> SomIndex {
        let mut marks = Vec::new();
        collect_som_marks(&self.root, &mut marks);
        SomIndex { marks }
    }

    /// Fuses non-overlapping vision detections from `vision` into `self`, setting
    /// [`SnapshotSource::Hybrid`].
    ///
    /// Any vision leaf whose bounding box overlaps an existing visible node in `self` with
    /// `IoU >= iou_threshold` is skipped to avoid duplicates.
    #[must_use]
    pub fn merge_vision(&self, vision: &Self, iou_threshold: f64) -> Self {
        let threshold = if iou_threshold.is_finite() {
            iou_threshold.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let existing_boxes = self.flatten_boxes();
        let mut merged = self.clone();
        merged.source = SnapshotSource::Hybrid;
        let mut candidates = Vec::new();
        collect_vision_nodes(&vision.root, true, &mut candidates);
        for candidate in candidates {
            let overlaps = existing_boxes
                .iter()
                .any(|existing| existing.bounds.iou(&candidate.bounds) >= threshold);
            if !overlaps {
                merged.root.children.push(candidate);
            }
        }
        merged
    }
}

fn collect_vision_nodes(node: &WidgetNode, is_root: bool, out: &mut Vec<WidgetNode>) {
    if !is_root && node.state.visible && node.bounds.is_valid() && node.children.is_empty() {
        out.push(node.clone());
    }
    for child in &node.children {
        collect_vision_nodes(child, false, out);
    }
}

fn intersects_viewport(bounds: Rect, viewport: [u32; 2]) -> bool {
    if viewport[0] == 0 || viewport[1] == 0 {
        return true;
    }
    let vw = f64::from(viewport[0]);
    let vh = f64::from(viewport[1]);
    bounds.x + bounds.width > 0.0
        && bounds.y + bounds.height > 0.0
        && bounds.x < vw
        && bounds.y < vh
}

fn prune_node(
    node: &WidgetNode,
    parent_label: Option<&str>,
    viewport: [u32; 2],
) -> Option<WidgetNode> {
    if !node.is_interactive()
        && node.kind == WidgetKind::Text
        && parent_label.is_some()
        && node.label.as_deref() == parent_label
        && node.children.is_empty()
    {
        return None;
    }
    let children: Vec<WidgetNode> = node
        .children
        .iter()
        .filter_map(|child| prune_node(child, node.label.as_deref(), viewport))
        .collect();
    if node.is_interactive() && !intersects_viewport(node.bounds, viewport) && children.is_empty() {
        return None;
    }
    // Collapse redundant single-child non-interactive Group wrappers.
    if !node.is_interactive()
        && node.kind == WidgetKind::Group
        && node.label.is_none()
        && node.value.is_none()
        && children.len() == 1
    {
        return children.into_iter().next();
    }
    if node.is_interactive() || !children.is_empty() {
        let mut kept = node.clone();
        kept.children = children;
        Some(kept)
    } else {
        None
    }
}

fn collect_som_marks(node: &WidgetNode, out: &mut Vec<SomMark>) {
    if node.is_interactive()
        && let Ok(mark_id) = u32::try_from(out.len() + 1)
    {
        out.push(SomMark {
            mark_id,
            node_id: node.id.clone(),
            kind: node.kind,
            label: node.label.clone(),
            bounds: node.bounds,
        });
    }
    for child in &node.children {
        collect_som_marks(child, out);
    }
}

fn strip_text(node: &mut WidgetNode) {
    node.label = None;
    node.value = None;
    for child in &mut node.children {
        strip_text(child);
    }
}

fn collect_boxes(node: &WidgetNode, out: &mut Vec<WidgetBox>) {
    if node.state.visible && node.bounds.is_valid() {
        out.push(WidgetBox {
            id: node.id.clone(),
            role: node.role.clone(),
            kind: node.kind,
            label: node.label.clone(),
            bounds: node.bounds,
            state: node.state,
        });
    }
    for child in &node.children {
        collect_boxes(child, out);
    }
}

fn find_node<'a>(node: &'a WidgetNode, id: &str) -> Option<&'a WidgetNode> {
    if node.id == id {
        return Some(node);
    }
    for child in &node.children {
        if let Some(found) = find_node(child, id) {
            return Some(found);
        }
    }
    None
}

fn find_node_by_label<'a>(node: &'a WidgetNode, label: &str) -> Option<&'a WidgetNode> {
    if node.label.as_deref() == Some(label) {
        return Some(node);
    }
    for child in &node.children {
        if let Some(found) = find_node_by_label(child, label) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, kind: WidgetKind, label: Option<&str>) -> WidgetNode {
        WidgetNode {
            id: id.to_owned(),
            role: "x".to_owned(),
            kind,
            label: label.map(str::to_owned),
            value: label.map(|text| format!("value of {text}")),
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            state: WidgetState {
                visible: true,
                ..WidgetState::default()
            },
            style_hint: None,
            style: None,
            confidence: None,
            interactable: None,
            children: Vec::new(),
        }
    }

    fn snapshot() -> UiSnapshot {
        let mut root = node("root", WidgetKind::Window, Some("Inbox"));
        root.children = vec![
            node("send", WidgetKind::Button, Some("Send")),
            node("box", WidgetKind::TextBox, Some("secret@example.com")),
        ];
        UiSnapshot {
            protocol_version: 1,
            app_id: "org.example.mail".to_owned(),
            toolkit: ToolkitKind::Android,
            title: Some("Inbox of Ana".to_owned()),
            viewport: [360, 800],
            scale_factor: 3.0,
            effective_scale_factor: None,
            coordinate_space: CoordinateSpace::Viewport,
            timestamp_ms: 7,
            source: SnapshotSource::Uiautomator,
            root,
        }
    }

    #[test]
    fn a_snapshot_from_before_kinds_and_sources_still_reads() {
        let old = json!({
            "protocol_version": 1, "app_id": "a", "toolkit": "gtk4",
            "viewport": [1, 1], "scale_factor": 1.0, "timestamp_ms": 0,
            "root": {"id": "r", "role": "window",
                     "bounds": {"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0}}
        });
        let read: UiSnapshot = serde_json::from_value(old).unwrap();
        assert_eq!(read.source, SnapshotSource::Adapter);
        assert_eq!(read.root.kind, WidgetKind::Other);
    }

    #[test]
    fn a_kind_a_newer_sender_adds_reads_as_other() {
        let kind: WidgetKind = serde_json::from_value(json!("carousel")).unwrap();
        assert_eq!(kind, WidgetKind::Other);
        assert_eq!(
            serde_json::to_value(WidgetKind::TextBox).unwrap(),
            "text-box"
        );
    }

    #[test]
    fn a_snapshot_survives_a_round_trip() {
        let text = serde_json::to_string(&snapshot()).unwrap();
        assert_eq!(
            serde_json::from_str::<UiSnapshot>(&text).unwrap(),
            snapshot()
        );
    }

    #[test]
    fn without_text_keeps_the_layout_and_drops_every_string_a_person_wrote() {
        let stripped = snapshot().without_text();
        assert_eq!(stripped.title, None);
        let all = serde_json::to_string(&stripped).unwrap();
        for leaked in ["Inbox", "Send", "secret@example.com", "value of"] {
            assert!(!all.contains(leaked), "{leaked} is still there: {all}");
        }
        let boxes = stripped.flatten_boxes();
        assert_eq!(boxes.len(), 3);
        assert_eq!(boxes[1].kind, WidgetKind::Button);
        assert_eq!(boxes[1].bounds, snapshot().root.children[0].bounds);
        assert_eq!(
            snapshot().title.as_deref(),
            Some("Inbox of Ana"),
            "the original is untouched"
        );
    }

    #[test]
    fn dom_roles_and_tags_map_to_kinds() {
        for (raw, kind) in [
            ("button", WidgetKind::Button),
            ("A", WidgetKind::Link),
            ("h3", WidgetKind::Heading),
            ("img", WidgetKind::Image),
            ("textarea", WidgetKind::TextBox),
            ("checkbox", WidgetKind::Checkbox),
            ("range", WidgetKind::Slider),
            ("select", WidgetKind::ComboBox),
            ("li", WidgetKind::ListItem),
            ("dialog", WidgetKind::Dialog),
            ("span", WidgetKind::Text),
            ("div", WidgetKind::Group),
            ("marquee", WidgetKind::Other),
        ] {
            assert_eq!(WidgetKind::from_dom(raw), kind, "{raw}");
        }
    }

    #[test]
    fn android_classes_map_to_kinds_most_specific_first() {
        for (class, kind) in [
            ("android.widget.Button", WidgetKind::Button),
            ("android.widget.ImageButton", WidgetKind::Button),
            (
                "com.google.android.material.button.MaterialButton",
                WidgetKind::Button,
            ),
            ("android.widget.RadioButton", WidgetKind::Radio),
            ("android.widget.CheckBox", WidgetKind::Checkbox),
            ("android.widget.CheckedTextView", WidgetKind::Checkbox),
            ("androidx.appcompat.widget.SwitchCompat", WidgetKind::Switch),
            ("android.widget.ToggleButton", WidgetKind::Switch),
            ("android.widget.EditText", WidgetKind::TextBox),
            (
                "com.google.android.material.textfield.TextInputLayout",
                WidgetKind::TextBox,
            ),
            ("android.widget.AutoCompleteTextView", WidgetKind::TextBox),
            ("android.widget.SeekBar", WidgetKind::Slider),
            (
                "com.google.android.material.slider.Slider",
                WidgetKind::Slider,
            ),
            ("android.widget.Spinner", WidgetKind::ComboBox),
            ("android.widget.ImageView", WidgetKind::Image),
            ("android.widget.TextView", WidgetKind::Text),
            (
                "com.google.android.material.tabs.TabLayout",
                WidgetKind::Tab,
            ),
            ("android.widget.TabWidget", WidgetKind::Tab),
            (
                "androidx.recyclerview.widget.RecyclerView",
                WidgetKind::List,
            ),
            ("android.widget.ListView", WidgetKind::List),
            ("android.widget.GridView", WidgetKind::List),
            ("android.app.AlertDialog", WidgetKind::Dialog),
            ("android.widget.FrameLayout", WidgetKind::Group),
            ("android.view.ViewGroup", WidgetKind::Group),
            ("android.widget.ScrollView", WidgetKind::Group),
            ("android.view.View", WidgetKind::Group),
            ("android.webkit.WebView", WidgetKind::Other),
        ] {
            assert_eq!(WidgetKind::from_android_class(class), kind, "{class}");
        }
    }

    #[test]
    fn uia_control_types_map_to_kinds() {
        for (name, kind) in [
            ("Button", WidgetKind::Button),
            ("Edit", WidgetKind::TextBox),
            ("Tab", WidgetKind::Group),
            ("TabItem", WidgetKind::Tab),
            ("TreeItem", WidgetKind::ListItem),
            ("Window", WidgetKind::Window),
            ("ScrollBar", WidgetKind::Other),
        ] {
            assert_eq!(WidgetKind::from_uia_control_type(name), kind, "{name}");
        }
    }

    #[test]
    fn atspi_roles_map_to_kinds() {
        for (role, kind) in [
            ("push button", WidgetKind::Button),
            ("button", WidgetKind::Button),
            ("text", WidgetKind::TextBox),
            ("password text", WidgetKind::TextBox),
            ("check box", WidgetKind::Checkbox),
            ("radio button", WidgetKind::Radio),
            ("toggle button", WidgetKind::Switch),
            ("slider", WidgetKind::Slider),
            ("combo box", WidgetKind::ComboBox),
            ("page tab", WidgetKind::Tab),
            ("menu item", WidgetKind::MenuItem),
            ("label", WidgetKind::Text),
            ("heading", WidgetKind::Heading),
            ("image", WidgetKind::Image),
            ("list", WidgetKind::List),
            ("list item", WidgetKind::ListItem),
            ("dialog", WidgetKind::Dialog),
            ("frame", WidgetKind::Window),
            ("panel", WidgetKind::Group),
            ("scroll pane", WidgetKind::Group),
            ("unknown-role", WidgetKind::Other),
        ] {
            assert_eq!(WidgetKind::from_atspi_role(role), kind, "{role}");
        }
    }
}

#[cfg(test)]
mod computed_style_tests {
    use super::*;

    #[test]
    fn computed_style_and_selected_round_trip() {
        let json = r#"{
            "id": "tab-1",
            "role": "tab",
            "kind": "tab",
            "bounds": {"x": 0.0, "y": 0.0, "width": 80.0, "height": 32.0},
            "state": {"visible": true, "enabled": true, "selected": true},
            "style": {
                "color": "rgb(255, 255, 255)",
                "background_color": "rgb(17, 17, 17)",
                "font_size_px": 14.0,
                "overflow_x": "hidden",
                "overflow_y": "auto"
            }
        }"#;
        let node: WidgetNode = serde_json::from_str(json).unwrap();
        assert_eq!(node.state.selected, Some(true));
        let style = node.style.as_ref().unwrap();
        assert_eq!(style.color.as_deref(), Some("rgb(255, 255, 255)"));
        assert_eq!(style.font_size_px, Some(14.0));
        assert_eq!(style.overflow_y.as_deref(), Some("auto"));
    }
}

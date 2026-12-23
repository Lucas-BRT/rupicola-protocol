//! What a session looks up in a UI tree to act on a widget or to wait for one.

use crate::session::{CaptureError, WaitCondition};
use jacana_protocol::{UiAction, UiSnapshot, WidgetKind, WidgetNode};
use std::borrow::Cow;

/// Starts a selector that means the same on every backend.
const KIND: &str = "kind=";
/// Starts of the selectors that only a web page understands.
const PAGE_ONLY: [&str; 4] = ["css=", "xpath=", "role=", "//"];

/// How a plan names a widget of a tree.
#[derive(Debug, PartialEq)]
enum Selector<'a> {
    /// An id or, failing that, a label.
    Name(&'a str),
    Id(&'a str),
    /// The innermost widget on screen whose label holds the text, in any case.
    Text(String),
    /// The widget on screen of a kind and, when there is one, with exactly that label.
    Kind(WidgetKind, Option<String>),
}

impl<'a> Selector<'a> {
    fn parse(target_id: &'a str) -> Result<Self, CaptureError> {
        if let Some(rest) = target_id.strip_prefix(KIND) {
            return Self::parse_kind(rest).ok_or_else(|| {
                CaptureError::environment(format!(
                    "`{target_id}` is not a selector: write `kind=button` or \
                     `kind=button[name=\"Save\"]`, with a kind of the UI tree"
                ))
            });
        }
        if PAGE_ONLY.iter().any(|start| target_id.starts_with(start)) {
            return Err(CaptureError::environment(format!(
                "`{target_id}` only names an element of a web page: use an id, a label, `text=` \
                 or `kind=`"
            )));
        }
        Ok(if let Some(id) = target_id.strip_prefix("id=") {
            Self::Id(id)
        } else if let Some(text) = target_id.strip_prefix("text=") {
            Self::Text(text.trim().to_lowercase())
        } else {
            Self::Name(target_id)
        })
    }

    /// Reads `button` or `button[name="Save"]`, the name as a JSON string.
    fn parse_kind(rest: &str) -> Option<Self> {
        let (word, name) = match rest.split_once("[name=") {
            Some((word, name)) => (
                word,
                Some(serde_json::from_str(name.strip_suffix(']')?).ok()?),
            ),
            None => (rest, None),
        };
        let kind: WidgetKind = serde_json::from_value(word.into()).ok()?;
        // Any word it does not know reads as `Other`.
        (kind != WidgetKind::Other || word == "other").then_some(Self::Kind(kind, name))
    }

    /// The widgets of `tree` it names, each with its path: the position of every ancestor, and
    /// of itself, among its siblings.
    fn find<'t>(&self, tree: &'t UiSnapshot) -> Vec<(Vec<usize>, &'t WidgetNode)> {
        let mut all = Vec::new();
        Self::walk(&tree.root, &mut Vec::new(), &mut all);
        let first =
            |test: &dyn Fn(&WidgetNode) -> bool| all.iter().find(|(_, node)| test(node)).cloned();
        match self {
            Self::Id(id) => first(&|node| node.id == *id).into_iter().collect(),
            Self::Name(name) => first(&|node| node.id == *name)
                .or_else(|| first(&|node| node.label.as_deref() == Some(name)))
                .into_iter()
                .collect(),
            Self::Text(text) => {
                let mut best: Option<(Vec<usize>, &WidgetNode)> = None;
                for (path, node) in &all {
                    let holds = node
                        .label
                        .as_ref()
                        .is_some_and(|label| label.to_lowercase().contains(text));
                    let deeper = best
                        .as_ref()
                        .is_none_or(|(held, _)| path.len() > held.len());
                    if !text.is_empty() && is_shown(node) && holds && deeper {
                        best = Some((path.clone(), node));
                    }
                }
                best.into_iter().collect()
            }
            Self::Kind(kind, name) => all
                .into_iter()
                .filter(|(_, node)| {
                    node.kind == *kind
                        && is_shown(node)
                        && name.as_ref().is_none_or(|name| {
                            node.label
                                .as_ref()
                                .is_some_and(|label| label.trim() == name.trim())
                        })
                })
                .collect(),
        }
    }

    fn walk<'t>(
        node: &'t WidgetNode,
        path: &mut Vec<usize>,
        all: &mut Vec<(Vec<usize>, &'t WidgetNode)>,
    ) {
        all.push((path.clone(), node));
        for (at, child) in node.children.iter().enumerate() {
            path.push(at);
            Self::walk(child, path, all);
            path.pop();
        }
    }
}

/// The one widget that `target_id` names, with its path.
///
/// # Errors
///
/// A target error when the tree has no such widget, or several.
fn only<'t>(
    tree: &'t UiSnapshot,
    target_id: &str,
) -> Result<(Vec<usize>, &'t WidgetNode), CaptureError> {
    let mut found = Selector::parse(target_id)?.find(tree);
    match found.len() {
        0 => Err(CaptureError::target(format!(
            "target '{target_id}' not found in the UI tree"
        ))),
        1 => Ok(found.remove(0)),
        many => Err(CaptureError::target(format!(
            "target '{target_id}' names {many} widgets: add a name, or use an id"
        ))),
    }
}

/// The middle of the widget that `target_id` names, in pixels of the screen.
///
/// # Errors
///
/// A target error when the tree has no such widget, or several.
pub(crate) fn center(tree: &UiSnapshot, target_id: &str) -> Result<[i32; 2], CaptureError> {
    let (_, node) = only(tree, target_id)?;
    let [x, y, width, height] = node
        .bounds
        .to_pixel_box_in_space(tree.coordinate_space, tree.effective_scale());
    Ok([x + width / 2, y + height / 2].map(|pixel| i32::try_from(pixel).unwrap_or(i32::MAX)))
}

/// Whether what `condition` waits for is on screen. A fixed pause waits for nothing in the tree.
///
/// # Errors
///
/// An environment error for a selector that names nothing in any tree.
pub(crate) fn meets(tree: &UiSnapshot, condition: &WaitCondition) -> Result<bool, CaptureError> {
    Ok(match condition {
        WaitCondition::Delay { .. } => true,
        WaitCondition::Visible { target_id } => Selector::parse(target_id)?
            .find(tree)
            .iter()
            .any(|(_, node)| is_shown(node)),
        WaitCondition::Text { text } => shows_text(&tree.root, text),
    })
}

/// Whether a page has to be looked up in its tree to find `target_id`.
pub(crate) fn needs_tree(target_id: &str) -> bool {
    target_id.starts_with(KIND)
}

/// `action` for a web page: a selector the page does not understand becomes the CSS path of the
/// element it names in the tree that `look` takes.
///
/// # Errors
///
/// Those of `look`, and a target error when the selector does not name one element.
pub(crate) fn on_page(
    action: &UiAction,
    look: impl FnOnce() -> Result<UiSnapshot, CaptureError>,
) -> Result<Cow<'_, UiAction>, CaptureError> {
    let mut found = action.clone();
    let Some(target_id) = target_of(&mut found).filter(|target_id| needs_tree(target_id)) else {
        return Ok(Cow::Borrowed(action));
    };
    let (path, _) = only(&look()?, target_id).map(|(path, node)| (path, node.kind))?;
    // The tree holds every element of the body, so positions are the same in both.
    let mut css = vec!["css=body".to_owned()];
    css.extend(path.iter().map(|at| format!(":nth-child({})", at + 1)));
    *target_id = css.join(" > ");
    Ok(Cow::Owned(found))
}

fn target_of(action: &mut UiAction) -> Option<&mut String> {
    match action {
        UiAction::Click { target_id }
        | UiAction::DoubleClick { target_id }
        | UiAction::RightClick { target_id }
        | UiAction::Hover { target_id }
        | UiAction::Focus { target_id }
        | UiAction::TypeText { target_id, .. }
        | UiAction::ScrollIntoView { target_id } => Some(target_id),
        UiAction::Scroll { target_id, .. }
        | UiAction::ScrollTo { target_id, .. }
        | UiAction::ScrollToEnd { target_id } => target_id.as_mut(),
        UiAction::ClickAt { .. }
        | UiAction::PressKey { .. }
        | UiAction::Drag { .. }
        | UiAction::Swipe { .. }
        | UiAction::Pinch { .. }
        | UiAction::WaitMs { .. } => None,
    }
}

fn is_shown(node: &WidgetNode) -> bool {
    node.state.visible && node.bounds.is_valid()
}

fn shows_text(node: &WidgetNode, text: &str) -> bool {
    let holds = |field: &Option<String>| field.as_ref().is_some_and(|held| held.contains(text));
    (is_shown(node) && (holds(&node.label) || holds(&node.value)))
        || node.children.iter().any(|child| shows_text(child, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::ErrorClass;
    use jacana_protocol::{CoordinateSpace, Rect, SnapshotSource, ToolkitKind, WidgetState};

    const LABEL: &str = "Save file";

    fn node(id: &str, label: Option<&str>, visible: bool) -> WidgetNode {
        WidgetNode {
            id: id.to_owned(),
            role: "button".to_owned(),
            kind: WidgetKind::Button,
            label: label.map(str::to_owned),
            value: None,
            bounds: Rect {
                x: 10.0,
                y: 20.0,
                width: 30.0,
                height: 40.0,
            },
            state: WidgetState {
                visible,
                ..WidgetState::default()
            },
            style_hint: None,
            style: None,
            confidence: None,
            interactable: None,
            children: Vec::new(),
        }
    }

    fn tree(button_visible: bool) -> UiSnapshot {
        let mut root = node("root", None, true);
        root.children = vec![node("save", Some(LABEL), button_visible)];
        UiSnapshot {
            protocol_version: 1,
            app_id: "app".to_owned(),
            toolkit: ToolkitKind::Gtk4,
            title: None,
            viewport: [100, 100],
            scale_factor: 2.0,
            effective_scale_factor: None,
            coordinate_space: CoordinateSpace::Viewport,
            timestamp_ms: 0,
            source: SnapshotSource::Atspi,
            root,
        }
    }

    #[test]
    fn a_widget_is_found_by_id_or_label_and_its_center_is_in_pixels() {
        assert_eq!(center(&tree(true), "save").unwrap(), [50, 80]);
        assert_eq!(center(&tree(true), LABEL).unwrap(), [50, 80]);
        let error = center(&tree(true), "missing").unwrap_err();
        assert!(error.message.contains("'missing' not found"), "{error}");
    }

    #[test]
    fn waits_look_only_at_what_is_shown() {
        let text = WaitCondition::Text {
            text: "Save".to_owned(),
        };
        let visible = WaitCondition::Visible {
            target_id: "save".to_owned(),
        };
        for condition in [&text, &visible] {
            assert!(meets(&tree(true), condition).unwrap());
            assert!(!meets(&tree(false), condition).unwrap());
        }
    }

    #[test]
    fn selectors_find_the_widget_they_describe() {
        for target_id in [
            "id=save",
            "text=save FILE",
            "kind=button[name=\"Save file\"]",
        ] {
            assert_eq!(
                center(&tree(true), target_id).unwrap(),
                [50, 80],
                "{target_id}"
            );
        }
        for target_id in [
            "id=Save file",
            "text=",
            "kind=link",
            "kind=button[name=\"Save\"]",
        ] {
            let error = center(&tree(true), target_id).unwrap_err();
            assert!(error.message.contains("not found"), "{target_id}: {error}");
        }
    }

    #[test]
    fn a_selector_of_several_widgets_is_enough_to_wait_but_not_to_act() {
        let tree = tree(true);
        let error = center(&tree, "kind=button").unwrap_err();
        assert!(error.message.contains("names 2 widgets"), "{error}");
        let shown = WaitCondition::Visible {
            target_id: "kind=button".to_owned(),
        };
        assert!(meets(&tree, &shown).unwrap());
    }

    #[test]
    fn a_selector_that_can_name_nothing_is_refused_at_once() {
        for target_id in ["kind=knob", "kind=button[name=Save]", "css=.a", "//a"] {
            let error = center(&tree(true), target_id).unwrap_err();
            assert_eq!(error.class, ErrorClass::Environment, "{target_id}");
        }
    }

    #[test]
    fn a_page_gets_the_css_path_of_the_element() {
        let click = |target_id: &str| UiAction::Click {
            target_id: target_id.to_owned(),
        };
        let named = click("kind=button[name=\"Save file\"]");
        let found = on_page(&named, || Ok(tree(true)));
        assert_eq!(*found.unwrap(), click("css=body > :nth-child(1)"));
        let same = click("css=.a");
        let kept = on_page(&same, || unreachable!("the page understands it"));
        assert_eq!(*kept.unwrap(), same);
    }
}

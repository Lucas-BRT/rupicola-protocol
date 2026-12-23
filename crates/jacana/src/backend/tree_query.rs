//! What a session looks up in a UI tree to act on a widget or to wait for one.

use crate::session::{CaptureError, WaitCondition};
use jacana_protocol::{UiSnapshot, WidgetNode};

/// The middle of the widget that `target_id` names, by id or else by label, in pixels of the
/// screen.
///
/// # Errors
///
/// A target error when the tree has no such widget.
pub(crate) fn center(tree: &UiSnapshot, target_id: &str) -> Result<[i32; 2], CaptureError> {
    let node = named(tree, target_id).ok_or_else(|| {
        CaptureError::target(format!("target '{target_id}' not found in the UI tree"))
    })?;
    let [x, y, width, height] = node
        .bounds
        .to_pixel_box_in_space(tree.coordinate_space, tree.effective_scale());
    Ok([x + width / 2, y + height / 2].map(|pixel| i32::try_from(pixel).unwrap_or(i32::MAX)))
}

/// Whether what `condition` waits for is on screen. A fixed pause waits for nothing in the tree.
pub(crate) fn meets(tree: &UiSnapshot, condition: &WaitCondition) -> bool {
    match condition {
        WaitCondition::Delay { .. } => true,
        WaitCondition::Visible { target_id } => named(tree, target_id).is_some_and(is_shown),
        WaitCondition::Text { text } => shows_text(&tree.root, text),
    }
}

fn named<'a>(tree: &'a UiSnapshot, target_id: &str) -> Option<&'a WidgetNode> {
    tree.find_by_id(target_id)
        .or_else(|| tree.find_by_label(target_id))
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
    use jacana_protocol::{
        CoordinateSpace, Rect, SnapshotSource, ToolkitKind, WidgetKind, WidgetState,
    };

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
            assert!(meets(&tree(true), condition));
            assert!(!meets(&tree(false), condition));
        }
    }
}

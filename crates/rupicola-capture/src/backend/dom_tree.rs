//! The tree of a web page, as `dom_snapshot.js` reports it, made ready to keep.

use rupicola_protocol::{CoordinateSpace, SnapshotSource, UiSnapshot, WidgetKind, WidgetNode};

/// What walks the DOM in the page: the one script every web backend runs.
pub(crate) const DOM_SNAPSHOT_JS: &str = include_str!("../dom_snapshot.js");

/// A tree walked out of a page's DOM.
pub(crate) struct DomTree;

impl DomTree {
    /// The tree, marked as a DOM and with every node in the shared vocabulary.
    pub(crate) fn finish(mut tree: UiSnapshot) -> UiSnapshot {
        tree.source = SnapshotSource::Dom;
        tree.coordinate_space = CoordinateSpace::Viewport;
        tree.effective_scale_factor = Some(tree.scale_factor);
        Self::classify(&mut tree.root);
        tree
    }

    fn classify(node: &mut WidgetNode) {
        node.kind = WidgetKind::from_dom(&node.role);
        for child in &mut node.children {
            Self::classify(child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rupicola_protocol::{Rect, ToolkitKind, WidgetState};

    #[test]
    fn finish_marks_viewport_space_and_effective_scale() {
        let raw = UiSnapshot {
            protocol_version: 1,
            app_id: "demo".to_owned(),
            toolkit: ToolkitKind::WebDom,
            title: None,
            viewport: [640, 480],
            scale_factor: 2.0,
            effective_scale_factor: None,
            coordinate_space: CoordinateSpace::Screen,
            timestamp_ms: 1,
            source: SnapshotSource::Adapter,
            root: WidgetNode {
                id: "btn".to_owned(),
                role: "button".to_owned(),
                kind: WidgetKind::Other,
                label: Some("Go".to_owned()),
                value: None,
                bounds: Rect {
                    x: 10.0,
                    y: 20.0,
                    width: 80.0,
                    height: 30.0,
                },
                state: WidgetState::default(),
                style_hint: None,
                style: None,
                confidence: None,
                interactable: None,
                children: Vec::new(),
            },
        };
        let finished = DomTree::finish(raw);
        assert_eq!(finished.source, SnapshotSource::Dom);
        assert_eq!(finished.coordinate_space, CoordinateSpace::Viewport);
        assert_eq!(finished.effective_scale_factor, Some(2.0));
        assert_eq!(finished.root.kind, WidgetKind::Button);
    }
}

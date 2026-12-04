use rupicola_protocol::{
    CoordinateSpace, PROTOCOL_VERSION, ProtocolRequest, ProtocolResponse, Rect, SnapshotSource,
    SomIndex, SomMark, ToolkitKind, UiAction, UiSnapshot, WidgetKind, WidgetNode, WidgetState,
    read_ndjson, write_ndjson,
};
use std::io::Cursor;

#[test]
fn rect_validation_and_hidpi_scaling_edge_cases() {
    assert!(
        !Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 10.0
        }
        .is_valid()
    );
    assert!(
        !Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: -1.0
        }
        .is_valid()
    );
    assert!(
        !Rect {
            x: f64::NAN,
            y: 0.0,
            width: 10.0,
            height: 10.0
        }
        .is_valid()
    );
    assert!(
        !Rect {
            x: 0.0,
            y: f64::INFINITY,
            width: 10.0,
            height: 10.0
        }
        .is_valid()
    );

    let rect = Rect {
        x: -4.0,
        y: 12.5,
        width: 100.0,
        height: 32.0,
    };
    assert!(rect.is_valid());
    // Negative origin clamps cleanly to 0; non-positive/NaN scale falls back to 1.0.
    assert_eq!(rect.to_pixel_box(2.0), [0, 25, 200, 64]);
    assert_eq!(rect.to_pixel_box(0.0), [0, 13, 100, 32]);
    assert_eq!(rect.to_pixel_box(f64::NAN), [0, 13, 100, 32]);
}

#[test]
fn all_ui_actions_and_error_responses_roundtrip_ndjson() {
    let actions = [
        UiAction::Click {
            target_id: "btn-ok".into(),
        },
        UiAction::ClickAt { x: 42.5, y: 88.0 },
        UiAction::Hover {
            target_id: "card-1".into(),
        },
        UiAction::Focus {
            target_id: "email".into(),
        },
        UiAction::TypeText {
            target_id: "email".into(),
            text: "dev@rupicola.dev".into(),
        },
        UiAction::PressKey {
            key: "Enter".into(),
            modifiers: vec!["Control".into()],
        },
        UiAction::Scroll {
            target_id: Some("list".into()),
            dx: 0.0,
            dy: 240.0,
        },
        UiAction::ScrollIntoView {
            target_id: "footer".into(),
        },
        UiAction::ScrollTo {
            target_id: None,
            x: 0.0,
            y: 1200.0,
        },
        UiAction::ScrollToEnd {
            target_id: Some("list".into()),
        },
        UiAction::DoubleClick {
            target_id: "item-1".into(),
        },
        UiAction::RightClick {
            target_id: "item-1".into(),
        },
        UiAction::Drag {
            from: [10.0, 20.0],
            to: [180.0, 220.0],
            steps: Some(8),
        },
        UiAction::Swipe {
            from: [200.0, 500.0],
            to: [200.0, 120.0],
            duration_ms: Some(300),
        },
        UiAction::Pinch {
            center: [320.0, 240.0],
            scale: 1.5,
            duration_ms: Some(250),
        },
        UiAction::WaitMs { ms: 150 },
    ];

    let mut wire = Vec::new();
    for action in &actions {
        write_ndjson(
            &mut wire,
            &ProtocolRequest::PerformAction {
                action: action.clone(),
            },
        )
        .unwrap();
    }
    write_ndjson(
        &mut wire,
        &ProtocolResponse::Error {
            code: "target-not-found".into(),
            message: "No widget with id 'missing'".into(),
        },
    )
    .unwrap();

    let mut reader = Cursor::new(wire);
    for expected in &actions {
        let parsed: ProtocolRequest = read_ndjson(&mut reader).unwrap().unwrap();
        assert_eq!(
            parsed,
            ProtocolRequest::PerformAction {
                action: expected.clone()
            }
        );
    }
    let err_resp: ProtocolResponse = read_ndjson(&mut reader).unwrap().unwrap();
    assert!(
        matches!(err_resp, ProtocolResponse::Error { ref code, .. } if code == "target-not-found")
    );
    assert!(
        read_ndjson::<_, ProtocolResponse>(&mut reader)
            .unwrap()
            .is_none()
    );
}

#[test]
fn malformed_ndjson_line_returns_invalid_data_error() {
    let mut bad = Cursor::new(b"{not-valid-json\n".as_slice());
    let err = read_ndjson::<_, ProtocolRequest>(&mut bad).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}

#[test]
#[allow(clippy::too_many_lines)]
fn snapshot_flattens_visible_boxes_only_and_finds_nested_ids() {
    let snap = UiSnapshot {
        protocol_version: PROTOCOL_VERSION,
        app_id: "nested-demo".into(),
        toolkit: ToolkitKind::Egui,
        title: None,
        viewport: [800, 600],
        scale_factor: 1.0,
        effective_scale_factor: None,
        coordinate_space: CoordinateSpace::Viewport,
        timestamp_ms: 100,
        source: SnapshotSource::Adapter,
        root: WidgetNode {
            id: "root".into(),
            role: "window".into(),
            kind: WidgetKind::Window,
            label: None,
            value: None,
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 600.0,
            },
            state: WidgetState {
                visible: true,
                enabled: true,
                ..WidgetState::default()
            },
            style_hint: None,
            style: None,
            confidence: None,
            interactable: None,
            children: vec![
                WidgetNode {
                    id: "panel".into(),
                    role: "container".into(),
                    kind: WidgetKind::Group,
                    label: None,
                    value: None,
                    bounds: Rect {
                        x: 10.0,
                        y: 10.0,
                        width: 300.0,
                        height: 200.0,
                    },
                    state: WidgetState {
                        visible: true,
                        enabled: true,
                        ..WidgetState::default()
                    },
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![WidgetNode {
                        id: "deep-input".into(),
                        role: "textbox".into(),
                        kind: WidgetKind::TextBox,
                        label: Some("Name".into()),
                        value: Some("Rupicola".into()),
                        bounds: Rect {
                            x: 20.0,
                            y: 30.0,
                            width: 200.0,
                            height: 32.0,
                        },
                        state: WidgetState {
                            visible: true,
                            enabled: true,
                            focused: true,
                            ..WidgetState::default()
                        },
                        style_hint: None,
                        style: None,
                        confidence: None,
                        interactable: None,
                        children: vec![],
                    }],
                },
                WidgetNode {
                    id: "hidden-modal".into(),
                    role: "dialog".into(),
                    kind: WidgetKind::Dialog,
                    label: Some("Hidden".into()),
                    value: None,
                    bounds: Rect {
                        x: 100.0,
                        y: 100.0,
                        width: 200.0,
                        height: 150.0,
                    },
                    state: WidgetState {
                        visible: false,
                        enabled: true,
                        ..WidgetState::default()
                    },
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![],
                },
            ],
        },
    };

    let boxes = snap.flatten_boxes();
    assert_eq!(boxes.len(), 3);
    assert!(boxes.iter().all(|b| b.id != "hidden-modal"));
    let deep = snap.find_by_id("deep-input").unwrap();
    assert_eq!(deep.value.as_deref(), Some("Rupicola"));
    assert!(deep.state.focused);
}

#[test]
fn coordinate_space_serde_and_pixel_conversion() {
    assert_eq!(CoordinateSpace::default(), CoordinateSpace::Viewport);

    let cases = [
        (CoordinateSpace::Viewport, r#"{"space":"viewport"}"#),
        (
            CoordinateSpace::Window {
                origin: [12.0, 34.5],
            },
            r#"{"space":"window","origin":[12.0,34.5]}"#,
        ),
        (CoordinateSpace::Screen, r#"{"space":"screen"}"#),
    ];

    for (space, expected_json) in cases {
        let json = serde_json::to_string(&space).unwrap();
        assert_eq!(json, expected_json);
        let parsed: CoordinateSpace = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, space);
    }

    let rect = Rect {
        x: 10.0,
        y: 20.0,
        width: 50.0,
        height: 25.0,
    };
    assert_eq!(
        rect.to_pixel_box_in_space(CoordinateSpace::Viewport, 2.0),
        [20, 40, 100, 50]
    );
    assert_eq!(
        rect.to_pixel_box_in_space(
            CoordinateSpace::Window {
                origin: [15.0, 5.0]
            },
            2.0
        ),
        [50, 50, 100, 50]
    );
    assert_eq!(
        rect.to_pixel_box_in_space(
            CoordinateSpace::Window {
                origin: [-20.0, f64::NAN]
            },
            2.0
        ),
        [0, 40, 100, 50]
    );
    assert_eq!(
        rect.to_pixel_box_in_space(CoordinateSpace::Screen, 1.5),
        [15, 30, 75, 38]
    );
}

#[test]
fn ui_snapshot_deserializes_legacy_payload_and_resolves_effective_scale() {
    let legacy = serde_json::json!({
        "protocol_version": PROTOCOL_VERSION,
        "app_id": "legacy-app",
        "toolkit": "web-dom",
        "title": "Legacy",
        "viewport": [800, 600],
        "scale_factor": 2.0,
        "timestamp_ms": 123,
        "root": {
            "id": "root",
            "role": "main",
            "bounds": { "x": 0.0, "y": 0.0, "width": 800.0, "height": 600.0 }
        }
    });

    let mut snap: UiSnapshot = serde_json::from_value(legacy).unwrap();
    assert_eq!(snap.coordinate_space, CoordinateSpace::Viewport);
    assert_eq!(snap.effective_scale_factor, None);
    assert!((snap.effective_scale() - 2.0).abs() < f64::EPSILON);

    snap.effective_scale_factor = Some(1.5);
    assert!((snap.effective_scale() - 1.5).abs() < f64::EPSILON);

    // Non-positive or NaN effective scale falls back to scale_factor.
    snap.effective_scale_factor = Some(0.0);
    assert!((snap.effective_scale() - 2.0).abs() < f64::EPSILON);
    snap.effective_scale_factor = Some(f64::NAN);
    assert!((snap.effective_scale() - 2.0).abs() < f64::EPSILON);
}

#[test]
#[allow(clippy::too_many_lines)]
fn widget_kind_interactivity_and_tree_pruning() {
    assert!(WidgetKind::Button.is_interactive());
    assert!(WidgetKind::TextBox.is_interactive());
    assert!(WidgetKind::Link.is_interactive());
    assert!(!WidgetKind::Group.is_interactive());
    assert!(!WidgetKind::Text.is_interactive());
    assert!(!WidgetKind::Heading.is_interactive());

    let visible = WidgetState {
        visible: true,
        enabled: true,
        ..WidgetState::default()
    };
    let box_rect = Rect {
        x: 10.0,
        y: 20.0,
        width: 100.0,
        height: 32.0,
    };

    let snap = UiSnapshot {
        protocol_version: PROTOCOL_VERSION,
        app_id: "prune-demo".into(),
        toolkit: ToolkitKind::WebDom,
        title: Some("Demo".into()),
        viewport: [800, 600],
        scale_factor: 2.0,
        effective_scale_factor: Some(2.0),
        coordinate_space: CoordinateSpace::Viewport,
        timestamp_ms: 42,
        source: SnapshotSource::Dom,
        root: WidgetNode {
            id: "root".into(),
            role: "main".into(),
            kind: WidgetKind::Group,
            label: None,
            value: None,
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 600.0,
            },
            state: visible,
            style_hint: None,
            style: None,
            confidence: None,
            interactable: None,
            children: vec![
                WidgetNode {
                    id: "empty-wrapper".into(),
                    role: "div".into(),
                    kind: WidgetKind::Group,
                    label: None,
                    value: None,
                    bounds: box_rect,
                    state: visible,
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![WidgetNode {
                        id: "decorative-text".into(),
                        role: "p".into(),
                        kind: WidgetKind::Text,
                        label: Some("Just text".into()),
                        value: None,
                        bounds: box_rect,
                        state: visible,
                        style_hint: None,
                        style: None,
                        confidence: None,
                        interactable: None,
                        children: vec![],
                    }],
                },
                WidgetNode {
                    id: "hidden-btn".into(),
                    role: "button".into(),
                    kind: WidgetKind::Button,
                    label: Some("Hidden".into()),
                    value: None,
                    bounds: box_rect,
                    state: WidgetState {
                        visible: false,
                        enabled: true,
                        ..WidgetState::default()
                    },
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![],
                },
                WidgetNode {
                    id: "form-group".into(),
                    role: "form".into(),
                    kind: WidgetKind::Group,
                    label: None,
                    value: None,
                    bounds: box_rect,
                    state: visible,
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![
                        WidgetNode {
                            id: "note-input".into(),
                            role: "textbox".into(),
                            kind: WidgetKind::TextBox,
                            label: Some("Write a quick note...".into()),
                            value: None,
                            bounds: box_rect,
                            state: visible,
                            style_hint: None,
                            style: None,
                            confidence: None,
                            interactable: None,
                            children: vec![],
                        },
                        WidgetNode {
                            id: "add-btn".into(),
                            role: "button".into(),
                            kind: WidgetKind::Button,
                            label: Some("Add note".into()),
                            value: None,
                            bounds: Rect {
                                x: 120.0,
                                y: 20.0,
                                width: 80.0,
                                height: 32.0,
                            },
                            state: visible,
                            style_hint: None,
                            style: None,
                            confidence: None,
                            interactable: None,
                            children: vec![],
                        },
                    ],
                },
            ],
        },
    };

    let pruned = snap.prune_non_interactive();
    assert!(pruned.find_by_id("empty-wrapper").is_none());
    assert!(pruned.find_by_id("decorative-text").is_none());
    assert!(pruned.find_by_id("hidden-btn").is_none());
    assert!(pruned.find_by_id("note-input").is_some());
    assert!(pruned.find_by_id("add-btn").is_some());

    let som: SomIndex = snap.to_som_index();
    assert_eq!(som.len(), 2);
    assert!(!som.is_empty());
    assert_eq!(som.node_id(1), Some("note-input"));
    assert_eq!(som.node_id(2), Some("add-btn"));
    assert_eq!(som.node_id(3), None);

    let first: &SomMark = &som.marks[0];
    assert_eq!(first.mark_id, 1);
    assert_eq!(first.kind, WidgetKind::TextBox);

    let json = serde_json::to_string(&som).unwrap();
    let parsed: SomIndex = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, som);
}

#[test]
#[allow(clippy::too_many_lines)]
fn vision_and_hybrid_sources_iou_and_merge() {
    assert_eq!(
        serde_json::to_string(&SnapshotSource::Vision).unwrap(),
        "\"vision\""
    );
    assert_eq!(
        serde_json::to_string(&SnapshotSource::Hybrid).unwrap(),
        "\"hybrid\""
    );

    let a = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    let b = Rect {
        x: 50.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    let far = Rect {
        x: 300.0,
        y: 300.0,
        width: 40.0,
        height: 40.0,
    };
    assert!((a.iou(&a) - 1.0).abs() < 1e-9);
    assert!((a.iou(&far) - 0.0).abs() < 1e-9);
    assert!((a.iou(&b) - (1.0 / 3.0)).abs() < 1e-9);

    let visible = WidgetState {
        visible: true,
        enabled: true,
        ..WidgetState::default()
    };
    let mut icon = WidgetNode {
        id: "vision-icon".into(),
        role: "icon".into(),
        kind: WidgetKind::Image,
        label: Some("Settings".into()),
        value: None,
        bounds: far,
        state: visible,
        style_hint: None,
        style: None,
        confidence: Some(0.92),
        interactable: Some(true),
        children: vec![],
    };
    assert!(icon.is_interactive());
    icon.interactable = Some(false);
    assert!(!icon.is_interactive());
    icon.interactable = Some(true);

    let native = UiSnapshot {
        protocol_version: PROTOCOL_VERSION,
        app_id: "hybrid-demo".into(),
        toolkit: ToolkitKind::WebDom,
        title: None,
        viewport: [800, 600],
        scale_factor: 1.0,
        effective_scale_factor: Some(1.0),
        coordinate_space: CoordinateSpace::Viewport,
        timestamp_ms: 1,
        source: SnapshotSource::Dom,
        root: WidgetNode {
            id: "root".into(),
            role: "main".into(),
            kind: WidgetKind::Group,
            label: None,
            value: None,
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 800.0,
                height: 600.0,
            },
            state: visible,
            style_hint: None,
            style: None,
            confidence: None,
            interactable: None,
            children: vec![WidgetNode {
                id: "dom-btn".into(),
                role: "button".into(),
                kind: WidgetKind::Button,
                label: Some("Save".into()),
                value: None,
                bounds: a,
                state: visible,
                style_hint: None,
                style: None,
                confidence: None,
                interactable: None,
                children: vec![],
            }],
        },
    };

    let vision = UiSnapshot {
        source: SnapshotSource::Vision,
        root: WidgetNode {
            children: vec![
                // Overlaps dom-btn with IoU 1.0 -> deduplicated.
                WidgetNode {
                    id: "vision-dup".into(),
                    role: "button".into(),
                    kind: WidgetKind::Button,
                    label: Some("Save".into()),
                    value: None,
                    bounds: a,
                    state: visible,
                    style_hint: None,
                    style: None,
                    confidence: Some(0.88),
                    interactable: Some(true),
                    children: vec![],
                },
                // Non-overlapping icon -> appended into hybrid tree.
                icon,
            ],
            ..native.root.clone()
        },
        ..native.clone()
    };

    let merged = native.merge_vision(&vision, 0.5);
    assert_eq!(merged.source, SnapshotSource::Hybrid);
    assert!(merged.find_by_id("dom-btn").is_some());
    assert!(merged.find_by_id("vision-dup").is_none());
    let added = merged.find_by_id("vision-icon").unwrap();
    assert_eq!(added.confidence, Some(0.92));
    assert!(added.is_interactive());
}

#[test]
#[allow(clippy::too_many_lines)]
fn prune_flattens_wrappers_clips_offscreen_dedups_labels_and_exports_compact_text() {
    let visible = WidgetState {
        visible: true,
        enabled: true,
        ..WidgetState::default()
    };
    let snap = UiSnapshot {
        protocol_version: PROTOCOL_VERSION,
        app_id: "compact-demo".into(),
        toolkit: ToolkitKind::Gtk4,
        title: Some("Bench notes".into()),
        viewport: [640, 480],
        scale_factor: 1.0,
        effective_scale_factor: Some(1.0),
        coordinate_space: CoordinateSpace::Viewport,
        timestamp_ms: 1,
        source: SnapshotSource::Atspi,
        root: WidgetNode {
            id: "root".into(),
            role: "frame".into(),
            kind: WidgetKind::Window,
            label: Some("Bench notes".into()),
            value: None,
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 640.0,
                height: 480.0,
            },
            state: visible,
            style_hint: None,
            style: None,
            confidence: None,
            interactable: None,
            children: vec![
                // Single-child Group wrapper chain around a button with a duplicate child label.
                WidgetNode {
                    id: "outer-panel".into(),
                    role: "panel".into(),
                    kind: WidgetKind::Group,
                    label: None,
                    value: None,
                    bounds: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 640.0,
                        height: 100.0,
                    },
                    state: visible,
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![WidgetNode {
                        id: "save-btn".into(),
                        role: "push button".into(),
                        kind: WidgetKind::Button,
                        label: Some("Save note".into()),
                        value: None,
                        bounds: Rect {
                            x: 524.0,
                            y: 78.0,
                            width: 92.0,
                            height: 34.0,
                        },
                        state: visible,
                        style_hint: None,
                        style: None,
                        confidence: None,
                        interactable: None,
                        children: vec![WidgetNode {
                            id: "dup-label".into(),
                            role: "label".into(),
                            kind: WidgetKind::Text,
                            label: Some("Save note".into()),
                            value: None,
                            bounds: Rect {
                                x: 530.0,
                                y: 84.0,
                                width: 80.0,
                                height: 20.0,
                            },
                            state: visible,
                            style_hint: None,
                            style: None,
                            confidence: None,
                            interactable: None,
                            children: vec![],
                        }],
                    }],
                },
                // Off-screen button outside 640x480 viewport.
                WidgetNode {
                    id: "offscreen-btn".into(),
                    role: "push button".into(),
                    kind: WidgetKind::Button,
                    label: Some("Hidden below".into()),
                    value: None,
                    bounds: Rect {
                        x: 20.0,
                        y: 900.0,
                        width: 100.0,
                        height: 32.0,
                    },
                    state: visible,
                    style_hint: None,
                    style: None,
                    confidence: None,
                    interactable: None,
                    children: vec![],
                },
            ],
        },
    };

    let pruned = snap.prune_non_interactive();
    assert!(pruned.find_by_id("outer-panel").is_none());
    assert!(pruned.find_by_id("dup-label").is_none());
    assert!(pruned.find_by_id("offscreen-btn").is_none());
    assert_eq!(pruned.root.children.len(), 1);
    assert_eq!(pruned.root.children[0].id, "save-btn");

    let compact = pruned.to_compact_text();
    assert_eq!(
        compact.trim(),
        r#"[1] button "Save note" (524,78,92,34) id=save-btn"#
    );
}

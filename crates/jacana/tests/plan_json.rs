//! The plan the README shows as JSON must stay readable as one.

use jacana::session::{Capability, Plan, Step, Target};

const README_PLAN: &str = r#"{
  "target": { "url": "https://example.com" },
  "environment": { "viewport": [480, 240], "warmup_ms": 0 },
  "steps": [
    { "step": "checkpoint", "id": "before" },
    { "step": "start-recording" },
    { "step": "action", "action": { "action": "click", "target_id": "go" } },
    { "step": "wait", "condition": { "wait": "text", "text": "Done" } },
    { "step": "checkpoint", "id": "after" },
    { "step": "stop-recording", "id": "click" }
  ]
}"#;

const STEPS: usize = 6;

#[test]
fn the_json_plan_in_the_readme_parses_with_defaults_for_what_it_omits() {
    let plan: Plan = serde_json::from_str(README_PLAN).unwrap();
    assert_eq!(plan.steps.len(), STEPS);
    assert_eq!(plan.steps[1], Step::StartRecording);
    assert!(!plan.allow_degraded);
    assert_eq!(plan.target, Target::url("https://example.com"));
}

#[test]
fn expanded_actions_parse_from_json_and_map_capabilities() {
    const EXPANDED_PLAN: &str = r#"{
      "target": { "url": "https://example.com" },
      "environment": { "viewport": [800, 600], "warmup_ms": 0 },
      "steps": [
        { "step": "action", "action": { "action": "double-click", "target_id": "item" } },
        { "step": "action", "action": { "action": "right-click", "target_id": "item" } },
        { "step": "action", "action": { "action": "drag", "from": [10.0, 20.0], "to": [120.0, 80.0], "steps": 4 } },
        { "step": "action", "action": { "action": "swipe", "from": [200.0, 500.0], "to": [200.0, 100.0], "duration_ms": 200 } },
        { "step": "action", "action": { "action": "pinch", "center": [300.0, 300.0], "scale": 1.5 } }
      ]
    }"#;

    let plan: Plan = serde_json::from_str(EXPANDED_PLAN).unwrap();
    assert_eq!(plan.steps.len(), 5);
    assert!(plan.steps[0].needs().contains(Capability::Widgets));
    assert!(plan.steps[1].needs().contains(Capability::Widgets));
    assert!(plan.steps[2].needs().contains(Capability::Pointer));
    assert!(plan.steps[3].needs().contains(Capability::Pointer));
    assert!(plan.steps[4].needs().contains(Capability::Touch));
}

#[test]
fn environment_zoom_and_timezone_default_to_none_and_roundtrip() {
    use jacana::session::Environment;

    let default_env = Environment::new([1440, 900]);
    assert_eq!(default_env.zoom, None);
    assert_eq!(default_env.timezone, None);

    let mut custom = Environment::new([1440, 900]);
    custom.zoom = Some(1.25);
    custom.timezone = Some("UTC".to_owned());

    let json = serde_json::to_string(&custom).unwrap();
    let decoded: Environment = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.zoom, Some(1.25));
    assert_eq!(decoded.timezone.as_deref(), Some("UTC"));
}

#[test]
fn every_kind_of_target_reads_from_the_json_it_writes() {
    for (json, target) in [
        (
            r#"{"url":"https://example.com"}"#,
            Target::url("https://example.com"),
        ),
        (
            r#"{"program":{"command":"./app","args":["-v"]}}"#,
            Target::program("./app", &["-v"]),
        ),
        (
            r#"{"app":"org.example.app"}"#,
            Target::App("org.example.app".to_owned()),
        ),
        (r#""screen""#, Target::Screen),
    ] {
        assert_eq!(serde_json::from_str::<Target>(json).unwrap(), target);
        assert_eq!(serde_json::to_string(&target).unwrap(), json);
    }
}

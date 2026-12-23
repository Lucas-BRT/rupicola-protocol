//! Captures a small page twice, records the click in between, then annotates the first
//! screenshot and turns the clip into a GIF.
//!
//! ```sh
//! cargo run -p jacana --example capture_a_page
//! ```

use jacana::session::{CaptureError, Environment, Plan, Step, Target, UiTreeMode, WaitCondition};
use jacana::{annotate_png, installed_browser, mp4_to_gif, run_plan};
use jacana_protocol::{AnnotationBox, AnnotationShape, AnnotationStyle, UiAction};
use std::path::Path;

/// A page with one button that changes its heading.
const PAGE: &str = "data:text/html,<h1 id=heading>Hello</h1>\
    <button id=go onclick=\"heading.textContent='Done'\">Go</button>";
const VIEWPORT: [u32; 2] = [480, 240];
const OUT: &str = "target/capture-a-page";
/// How long the clip keeps recording after the click, in milliseconds.
const CLIP_MS: u64 = 500;
/// Widest GIF, in pixels.
const GIF_WIDTH: u32 = 320;

fn main() -> Result<(), CaptureError> {
    let Some(backend) = installed_browser() else {
        eprintln!("no Chromium-family browser and no Firefox found");
        return Ok(());
    };

    let mut environment = Environment::new(VIEWPORT);
    // The tree says where the button is.
    environment.ui_tree = UiTreeMode::Structure;
    let plan = Plan {
        target: Target::url(PAGE),
        environment,
        steps: vec![
            Step::Checkpoint {
                id: "before".to_owned(),
                full_page: false,
            },
            Step::StartRecording,
            Step::Action {
                action: UiAction::Click {
                    target_id: "go".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Text {
                    text: "Done".to_owned(),
                },
            },
            Step::Wait {
                condition: WaitCondition::Delay { ms: CLIP_MS },
            },
            Step::Checkpoint {
                id: "after".to_owned(),
                full_page: false,
            },
            Step::StopRecording {
                id: "click".to_owned(),
            },
        ],
        allow_degraded: false,
    };

    println!(
        "{} can do {}",
        backend.id(),
        serde_json::to_string(&backend.capabilities()).unwrap_or_default()
    );
    let bundle = run_plan(backend.as_ref(), &plan, Path::new(OUT))?;
    for checkpoint in &bundle.checkpoints {
        println!("checkpoint {}: {}", checkpoint.id, checkpoint.png.display());
    }
    for clip in &bundle.clips {
        println!("clip {}: {}", clip.id, clip.mp4.display());
    }

    // What the bundle holds can be annotated and turned into a GIF afterwards.
    let before = &bundle.checkpoints[0];
    let tree = before.snapshot.as_ref();
    let go = tree
        .and_then(|tree| tree.find_by_id("go"))
        .ok_or_else(|| CaptureError::target("the page has no button"))?;
    let button = AnnotationBox {
        bounds: go.bounds,
        label: "go".to_owned(),
        shape: AnnotationShape::Rect,
        style: AnnotationStyle::default(),
        time_range: None,
        keyframes: Vec::new(),
    };
    let annotated = Path::new(OUT).join("before-annotated.png");
    annotate_png(&before.png, &annotated, &[button], 1.0).map_err(CaptureError::environment)?;
    let gif = Path::new(OUT).join("click.gif");
    mp4_to_gif(&bundle.clips[0].mp4, &gif, GIF_WIDTH).map_err(CaptureError::environment)?;
    println!("annotated: {}\ngif: {}", annotated.display(), gif.display());
    Ok(())
}

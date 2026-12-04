//! `run_plan`, written once and generated for each flavour.

#[maybe_async_cfg::maybe(
    idents(
        flavour(sync = "sync", async = "asynchronous"),
        rt(sync = "rt_sync", async = "rt_async")
    ),
    sync(feature = "sync"),
    async(feature = "async")
)]
pub(crate) mod flavour {
    use crate::common::annotate::flavour::annotate_som_png;
    use crate::common::rt::Runtime;
    use crate::common::traits::flavour::{CaptureBackend, CaptureSession, VisionDetector};
    use crate::session::{Bundle, Capability, CaptureError, Plan, Step, UiTreeMode};
    use std::path::Path;

    /// Default `IoU` threshold used when fusing native and vision UI trees.
    const DEFAULT_VISION_IOU_THRESHOLD: f64 = 0.5;

    /// Runs `plan` on `backend`, writing files under `out`.
    ///
    /// # Errors
    ///
    /// An [`crate::session::ErrorClass::Environment`] error before anything starts, from
    /// [`Plan::preflight`]; otherwise the first failing step's error, after the session has
    /// been finished.
    pub async fn run_plan(
        backend: &dyn CaptureBackend,
        plan: &Plan,
        out: &Path,
    ) -> Result<Bundle, CaptureError> {
        run_plan_with_vision(backend, plan, out, None).await
    }

    /// Runs `plan` on `backend`, optionally augmenting or supplying UI trees through `vision`.
    ///
    /// When `vision` is `Some`, [`Capability::UiTree`] is considered satisfied during preflight
    /// so backends without native accessibility trees (such as X11/Wayland) can still emit
    /// [`rupicola_protocol::SnapshotSource::Vision`] trees, and backends with native trees fuse
    /// detections into [`rupicola_protocol::SnapshotSource::Hybrid`].
    ///
    /// # Errors
    ///
    /// Same error contract as [`run_plan`], plus any error returned by `vision`.
    pub async fn run_plan_with_vision(
        backend: &dyn CaptureBackend,
        plan: &Plan,
        out: &Path,
        vision: Option<&dyn VisionDetector>,
    ) -> Result<Bundle, CaptureError> {
        let mut capabilities = backend.capabilities();
        if vision.is_some() {
            capabilities = capabilities.with(Capability::UiTree);
        }
        let preflight = plan.preflight(backend.id(), capabilities)?;
        let mut bundle = Bundle {
            warnings: preflight.warnings,
            ..Bundle::default()
        };
        let mut session = backend.start(&plan.target, &plan.environment, out).await?;
        let outcome = play(
            session.as_mut(),
            plan,
            &preflight.missing,
            vision,
            &mut bundle,
        )
        .await;
        bundle.effective_environment = session.effective_environment();
        let finished = session.finish().await;
        outcome?;
        finished?;
        Ok(bundle)
    }

    /// Runs the plan's steps on `session`, skipping those the backend lacks the capability for.
    async fn play(
        session: &mut dyn CaptureSession,
        plan: &Plan,
        missing: &[Capability],
        vision: Option<&dyn VisionDetector>,
        bundle: &mut Bundle,
    ) -> Result<(), CaptureError> {
        for step in plan.steps.iter().filter(|step| !step.is_skipped(missing)) {
            match step {
                Step::Action { action } => session.perform(action).await?,
                Step::Wait { condition } => session.wait_for(condition).await?,
                Step::Checkpoint { id, full_page } => {
                    let mut checkpoint = if *full_page {
                        session.screenshot_full_page(id).await?
                    } else {
                        session.screenshot(id).await?
                    };
                    let wants_tree =
                        plan.environment.ui_tree != UiTreeMode::Off || plan.environment.som;
                    if wants_tree && let Some(detector) = vision {
                        let detected = detector
                            .detect(
                                &checkpoint.png,
                                plan.environment.viewport,
                                plan.environment.scale,
                            )
                            .await?;
                        checkpoint.snapshot = Some(match checkpoint.snapshot.take() {
                            Some(native) => {
                                native.merge_vision(&detected, DEFAULT_VISION_IOU_THRESHOLD)
                            }
                            None => detected,
                        });
                    }
                    let som_source = if plan.environment.som {
                        checkpoint.snapshot.as_ref().map(|snap| {
                            if plan.environment.ui_tree == UiTreeMode::Structure {
                                snap.without_text()
                            } else {
                                snap.clone()
                            }
                        })
                    } else {
                        None
                    };
                    // Whatever the backend collected, the plan decides what is kept.
                    checkpoint.snapshot = plan.environment.ui_tree.apply(checkpoint.snapshot);
                    if let Some(ref snap) = som_source {
                        let index = snap.to_som_index();
                        if !index.is_empty() {
                            if Runtime::exists(&checkpoint.png).await {
                                let som_path = checkpoint.png.with_extension("som.png");
                                match annotate_som_png(&checkpoint.png, &som_path, snap).await {
                                    Ok(rendered) => {
                                        checkpoint.som_png = Some(som_path);
                                        checkpoint.som_marks = Some(rendered);
                                    }
                                    Err(err) => {
                                        bundle.warnings.push(format!(
                                            "checkpoint '{id}' SoM overlay skipped: {err}"
                                        ));
                                        checkpoint.som_marks = Some(index);
                                    }
                                }
                            } else {
                                checkpoint.som_marks = Some(index);
                            }
                        }
                    }
                    bundle.checkpoints.push(checkpoint);
                }
                Step::StartRecording => session.start_recording().await?,
                Step::StopRecording { id } => {
                    let clip = session.stop_recording(id).await?;
                    if let Some(warning) = clip.low_fps_warning() {
                        bundle.warnings.push(warning);
                    }
                    bundle.clips.push(clip);
                }
            }
        }
        Ok(())
    }
}

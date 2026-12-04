//! The Android ADB backend as a session, written once and generated for each flavour.

#[maybe_async_cfg::maybe(
    idents(
        flavour(sync = "sync", async = "asynchronous"),
        rt(sync = "rt_sync", async = "rt_async")
    ),
    sync(feature = "sync"),
    async(feature = "async")
)]
pub(crate) mod flavour {
    use crate::backend::AndroidAdbBackend;
    use crate::backend::android_adb::{ADB, DUMP_ATTEMPTS, DUMP_RETRY_MS, RECORDING_FLUSH_MS};
    use crate::backend::android_ui::{AndroidDump, density_dpi, png_size};
    use crate::backend::artifacts::Artifacts;
    use crate::backend::messages::{NO_RECORDING, NO_UI_TREE_WAIT, RECORDING_RUNNING};
    use crate::backend::tool::Tool;
    use crate::common::rt::{Child, Runtime};
    use crate::common::traits::flavour::{CaptureBackend, CaptureSession};
    use crate::session::{
        Capabilities, Capability, CaptureError, CaptureTiming, Checkpoint, Clip,
        EffectiveEnvironment, Environment, Target, UiTreeMode, WaitCondition,
    };
    use rupicola_protocol::{UiAction, UiSnapshot};
    use std::path::Path;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl CaptureBackend for AndroidAdbBackend {
        fn id(&self) -> &'static str {
            "mobile-android-adb"
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::of(&[
                Capability::Video,
                Capability::UiTree,
                Capability::Pointer,
                Capability::Actions,
            ])
        }

        async fn start(
            &self,
            _target: &Target,
            environment: &Environment,
            out: &Path,
        ) -> Result<Box<dyn CaptureSession>, CaptureError> {
            Runtime::require(Tool(ADB)).await?;
            let state = Runtime::output(self.get_state())
                .await
                .map_err(|e| CaptureError::environment(format!("run {ADB}: {e}")))?;
            if !state.status.success() {
                return Err(CaptureError::environment(format!(
                    "no Android device: {}",
                    String::from_utf8_lossy(&state.stderr).trim()
                )));
            }
            Runtime::create_dir_all(out)
                .await
                .map_err(|e| CaptureError::environment(format!("create {}: {e}", out.display())))?;
            Ok(Box::new(AndroidSession {
                backend: self.clone(),
                artifacts: Artifacts::new(out),
                recording: None,
                tree: environment.ui_tree != UiTreeMode::Off || environment.som,
                density: None,
                effective_environment: EffectiveEnvironment {
                    backend: self.id().to_owned(),
                    renderer: Some("uiautomator".to_owned()),
                    renderer_version: None,
                    platform: "android".to_owned(),
                    viewport: environment.viewport,
                    scale: environment.scale,
                },
            }))
        }
    }

    struct AndroidSession {
        backend: AndroidAdbBackend,
        artifacts: Artifacts,
        recording: Option<Child>,
        /// Whether the plan wants the view hierarchy with each screenshot.
        tree: bool,
        /// The screen's density, asked once.
        density: Option<u32>,
        effective_environment: EffectiveEnvironment,
    }

    impl AndroidSession {
        fn unsupported() -> CaptureError {
            CaptureError::environment(
                "this backend only supports wait-ms, click, double-click, click-at, drag, and swipe actions",
            )
        }

        async fn tap_px(&self, x: i32, y: i32) -> Result<(), CaptureError> {
            let cmd = self.backend.tap(x, y);
            let status = Runtime::status(cmd)
                .await
                .map_err(|e| CaptureError::environment(format!("run {ADB} input tap: {e}")))?;
            if status.success() {
                Ok(())
            } else {
                Err(CaptureError::target(format!(
                    "adb input tap exited with {status}"
                )))
            }
        }

        async fn resolve_target_center(
            &mut self,
            target_id: &str,
        ) -> Result<[i32; 2], CaptureError> {
            let output = Runtime::output(self.backend.screencap())
                .await
                .map_err(|e| CaptureError::environment(format!("run {ADB} screencap: {e}")))?;
            let screen = png_size(&output.stdout)
                .ok_or_else(|| CaptureError::target("the screenshot is not a PNG"))?;
            let tree = self.view_tree(screen).await?;
            let node = tree
                .find_by_id(target_id)
                .or_else(|| find_by_label(&tree.root, target_id))
                .ok_or_else(|| {
                    CaptureError::target(format!(
                        "target '{target_id}' not found in Android UI Automator tree"
                    ))
                })?;
            let [x, y, w, h] = node
                .bounds
                .to_pixel_box_in_space(tree.coordinate_space, tree.effective_scale());
            Ok([
                i32::try_from(x + w / 2).unwrap_or(0),
                i32::try_from(y + h / 2).unwrap_or(0),
            ])
        }

        #[expect(
            clippy::cast_possible_truncation,
            reason = "clamped finite screen pixel coordinates"
        )]
        fn to_device_px(&self, logical: f64) -> i32 {
            let scale = if self.effective_environment.scale.is_finite()
                && self.effective_environment.scale > 0.0
            {
                self.effective_environment.scale
            } else {
                1.0
            };
            (logical * scale).round().clamp(0.0, f64::from(i32::MAX)) as i32
        }

        /// The view hierarchy of what the screen shows, for a screenshot of `screen` pixels.
        async fn view_tree(&mut self, screen: [u32; 2]) -> Result<UiSnapshot, CaptureError> {
            let density = if let Some(density) = self.density {
                density
            } else {
                let output = Runtime::output(self.backend.density())
                    .await
                    .map_err(|e| CaptureError::environment(format!("run {ADB}: {e}")))?;
                let density = density_dpi(&String::from_utf8_lossy(&output.stdout))
                    .ok_or_else(|| CaptureError::target("the device did not state its density"))?;
                self.density = Some(density);
                density
            };
            let mut failure = String::new();
            for attempt in 0..DUMP_ATTEMPTS {
                if attempt > 0 {
                    Runtime::sleep(DUMP_RETRY_MS).await;
                }
                let output = Runtime::output(self.backend.ui_dump()).await.map_err(|e| {
                    CaptureError::environment(format!("run {ADB} uiautomator: {e}"))
                })?;
                match AndroidDump::parse(&String::from_utf8_lossy(&output.stdout)) {
                    Ok(dump) => {
                        let now = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(0));
                        let snap = dump.into_snapshot(screen, density, now);
                        self.effective_environment.viewport = snap.viewport;
                        self.effective_environment.scale = snap.effective_scale();
                        return Ok(snap);
                    }
                    Err(error) => failure = error.to_string(),
                }
            }
            Err(CaptureError::target(format!(
                "uiautomator gave no view hierarchy after {DUMP_ATTEMPTS} tries: {failure}"
            )))
        }

        async fn discard_recording(&mut self) {
            if let Some(mut child) = self.recording.take() {
                child.kill().await;
            }
            let _ = Runtime::status(self.backend.remove()).await;
        }
    }

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl CaptureSession for AndroidSession {
        async fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
            const DEFAULT_SWIPE_DURATION_MS: u64 = 250;
            const DOUBLE_TAP_GAP_MS: u64 = 80;
            match action {
                UiAction::WaitMs { ms } => {
                    Runtime::sleep(*ms).await;
                    Ok(())
                }
                UiAction::Click { target_id } => {
                    let [x, y] = self.resolve_target_center(target_id).await?;
                    self.tap_px(x, y).await
                }
                UiAction::DoubleClick { target_id } => {
                    let [x, y] = self.resolve_target_center(target_id).await?;
                    self.tap_px(x, y).await?;
                    Runtime::sleep(DOUBLE_TAP_GAP_MS).await;
                    self.tap_px(x, y).await
                }
                UiAction::ClickAt { x, y } => {
                    self.tap_px(self.to_device_px(*x), self.to_device_px(*y))
                        .await
                }
                UiAction::Swipe {
                    from,
                    to,
                    duration_ms,
                } => {
                    let from_px = [self.to_device_px(from[0]), self.to_device_px(from[1])];
                    let to_px = [self.to_device_px(to[0]), self.to_device_px(to[1])];
                    let cmd = self.backend.swipe(
                        from_px,
                        to_px,
                        duration_ms.unwrap_or(DEFAULT_SWIPE_DURATION_MS),
                    );
                    let status = Runtime::status(cmd).await.map_err(|e| {
                        CaptureError::environment(format!("run {ADB} input swipe: {e}"))
                    })?;
                    if status.success() {
                        Ok(())
                    } else {
                        Err(CaptureError::target(format!(
                            "adb input swipe exited with {status}"
                        )))
                    }
                }
                UiAction::Drag { from, to, .. } => {
                    let from_px = [self.to_device_px(from[0]), self.to_device_px(from[1])];
                    let to_px = [self.to_device_px(to[0]), self.to_device_px(to[1])];
                    let cmd = self
                        .backend
                        .swipe(from_px, to_px, DEFAULT_SWIPE_DURATION_MS);
                    let status = Runtime::status(cmd).await.map_err(|e| {
                        CaptureError::environment(format!("run {ADB} input swipe: {e}"))
                    })?;
                    if status.success() {
                        Ok(())
                    } else {
                        Err(CaptureError::target(format!(
                            "adb input swipe exited with {status}"
                        )))
                    }
                }
                _ => Err(Self::unsupported()),
            }
        }

        async fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
            match condition {
                WaitCondition::Delay { ms } => {
                    Runtime::sleep(*ms).await;
                    Ok(())
                }
                WaitCondition::Visible { .. } | WaitCondition::Text { .. } => {
                    Err(CaptureError::environment(NO_UI_TREE_WAIT))
                }
            }
        }

        async fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
            let shot_start = Instant::now();
            let png = self.artifacts.png(id)?;
            let output = Runtime::output(self.backend.screencap())
                .await
                .map_err(|e| CaptureError::environment(format!("run {ADB} screencap: {e}")))?;
            if !output.status.success() || output.stdout.is_empty() {
                return Err(CaptureError::target(format!(
                    "adb screencap failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            Runtime::write(&png, &output.stdout)
                .await
                .map_err(|e| CaptureError::environment(format!("write {}: {e}", png.display())))?;
            let shot_done = Instant::now();
            let screenshot_ms =
                u64::try_from(shot_done.duration_since(shot_start).as_millis()).unwrap_or(u64::MAX);
            let (snapshot, tree_ms, tree_skew_ms) = if self.tree {
                let tree_start = Instant::now();
                let screen = png_size(&output.stdout)
                    .ok_or_else(|| CaptureError::target("the screenshot is not a PNG"))?;
                let snap = self.view_tree(screen).await?;
                let tree_done = Instant::now();
                let elapsed = u64::try_from(tree_done.duration_since(tree_start).as_millis())
                    .unwrap_or(u64::MAX);
                let skew = u64::try_from(tree_done.duration_since(shot_done).as_millis())
                    .unwrap_or(u64::MAX);
                (Some(snap), Some(elapsed), Some(skew))
            } else {
                (None, None, None)
            };
            Ok(Checkpoint {
                id: id.to_owned(),
                png,
                snapshot,
                som_png: None,
                som_marks: None,
                timing: Some(CaptureTiming {
                    screenshot_ms,
                    tree_ms,
                    tree_skew_ms,
                }),
            })
        }

        async fn start_recording(&mut self) -> Result<(), CaptureError> {
            if self.recording.is_some() {
                return Err(CaptureError::environment(RECORDING_RUNNING));
            }
            let child = Runtime::spawn(self.backend.record())
                .map_err(|e| CaptureError::environment(format!("run {ADB} screenrecord: {e}")))?;
            self.recording = Some(child);
            Ok(())
        }

        async fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
            let mp4 = self.artifacts.mp4(id)?;
            let Some(mut child) = self.recording.take() else {
                return Err(CaptureError::environment(NO_RECORDING));
            };
            let stopped = Runtime::status(self.backend.stop_record())
                .await
                .map_err(|e| CaptureError::environment(format!("run {ADB}: {e}")))?
                .success();
            let _ = child.wait().await;
            Runtime::sleep(RECORDING_FLUSH_MS).await;
            let pulled = stopped
                && Runtime::status(self.backend.pull(&mp4))
                    .await
                    .is_ok_and(|status| status.success());
            let _ = Runtime::status(self.backend.remove()).await;
            if pulled && Runtime::exists(&mp4).await {
                Ok(Clip {
                    id: id.to_owned(),
                    mp4,
                    telemetry: None,
                })
            } else {
                Err(CaptureError::target("the recording could not be retrieved"))
            }
        }

        fn effective_environment(&self) -> Option<EffectiveEnvironment> {
            Some(self.effective_environment.clone())
        }

        async fn finish(mut self: Box<Self>) -> Result<(), CaptureError> {
            self.discard_recording().await;
            Ok(())
        }
    }

    fn find_by_label<'a>(
        node: &'a rupicola_protocol::WidgetNode,
        label: &str,
    ) -> Option<&'a rupicola_protocol::WidgetNode> {
        if node.label.as_deref() == Some(label) {
            return Some(node);
        }
        for child in &node.children {
            if let Some(found) = find_by_label(child, label) {
                return Some(found);
            }
        }
        None
    }
}

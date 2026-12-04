//! The Playwright web backend as a session, written once and generated for each flavour.

#[maybe_async_cfg::maybe(
    idents(
        flavour(sync = "sync", async = "asynchronous"),
        rt(sync = "rt_sync", async = "rt_async")
    ),
    sync(feature = "sync"),
    async(feature = "async")
)]
pub(crate) mod flavour {
    use crate::backend::WebBackend;
    use crate::backend::artifacts::Artifacts;
    use crate::backend::messages::{DRIVER_EXITED, DRIVER_NO_PIPES, NO_FRAMES};
    use crate::backend::web::{Encoder, FRAME_LIST, FRAMES_DIR};
    use crate::backend::web_driver::{DriverReply, DriverRequest, Frame};
    use crate::common::rt::{Child, Runtime};
    use crate::common::traits::flavour::{CaptureBackend, CaptureSession};
    use crate::session::{
        Capabilities, Capability, CaptureError, CaptureTiming, Checkpoint, Clip,
        EffectiveEnvironment, Environment, Target, UiTreeMode, WaitCondition,
    };
    use rupicola_protocol::UiAction;
    use std::path::Path;
    use std::time::Instant;

    /// Finds `node` and a Playwright module.
    #[cfg_attr(feature = "async", async_trait::async_trait)]
    pub trait WebDiscovery: Sized {
        /// Auto-discovers `node` and a local `playwright` module installation for `browser_engine`.
        async fn discover(browser_engine: &str) -> Option<Self>;

        /// Discovers `WebBackend` for the first supported engine in `preferred` (or
        /// `SUPPORTED_ENGINES` when `preferred` is empty).
        async fn discover_any(preferred: &[&str]) -> Option<Self>;
    }

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl WebDiscovery for WebBackend {
        async fn discover(browser_engine: &str) -> Option<Self> {
            if !Self::is_supported_engine(browser_engine) {
                return None;
            }
            let candidates = Self::candidates()?;
            let mut node_bin = None;
            for node in candidates.nodes {
                let works = node.as_os_str() == "node"
                    && Runtime::status(Self::node_probe(&node))
                        .await
                        .is_ok_and(|status| status.success());
                if works || Runtime::is_file(&node).await {
                    node_bin = Some(node);
                    break;
                }
            }
            let mut playwright_module = None;
            for module in candidates.modules {
                if Runtime::exists(&module).await {
                    playwright_module = Some(module);
                    break;
                }
            }
            Some(Self {
                browser_engine: browser_engine.to_owned(),
                node_bin: node_bin?,
                playwright_module: playwright_module?,
            })
        }

        async fn discover_any(preferred: &[&str]) -> Option<Self> {
            let engines = if preferred.is_empty() {
                crate::backend::web::SUPPORTED_ENGINES
            } else {
                preferred
            };
            for engine in engines {
                if let Some(backend) = Self::discover(engine).await {
                    return Some(backend);
                }
            }
            None
        }
    }

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl CaptureBackend for WebBackend {
        fn id(&self) -> &'static str {
            "web-playwright"
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::of(&[
                Capability::Actions,
                Capability::UiTree,
                Capability::Video,
                Capability::ColorScheme,
                Capability::Scale,
                Capability::FullPage,
            ])
        }

        async fn start(
            &self,
            target: &Target,
            environment: &Environment,
            out: &Path,
        ) -> Result<Box<dyn CaptureSession>, CaptureError> {
            crate::common::network::flavour::check_network_url(
                environment.network_policy,
                &target.command,
            )
            .await?;
            Runtime::create_dir_all(out)
                .await
                .map_err(|e| CaptureError::environment(format!("create {}: {e}", out.display())))?;
            let child = Runtime::spawn(self.driver())
                .map_err(|e| CaptureError::environment(format!("run node: {e}")))?;
            if !child.has_pipes() {
                return Err(CaptureError::environment(DRIVER_NO_PIPES));
            }
            let mut session = WebSession {
                child,
                artifacts: Artifacts::new(out),
                tree: environment.ui_tree != UiTreeMode::Off || environment.som,
                effective_environment: EffectiveEnvironment {
                    backend: self.id().to_owned(),
                    renderer: Some(self.browser_engine.clone()),
                    renderer_version: None,
                    platform: std::env::consts::OS.to_owned(),
                    viewport: environment.viewport,
                    scale: environment.scale,
                },
            };
            session
                .call(&DriverRequest::launch(self, target, environment))
                .await?;
            Ok(Box::new(session))
        }
    }

    /// A browser page driven through a long-lived Playwright process.
    struct WebSession {
        child: Child,
        artifacts: Artifacts,
        /// Whether the plan wants the DOM tree with each screenshot.
        tree: bool,
        effective_environment: EffectiveEnvironment,
    }

    impl WebSession {
        /// Sends `request` and waits for the driver's answer.
        async fn call(&mut self, request: &DriverRequest<'_>) -> Result<DriverReply, CaptureError> {
            let line = request
                .to_line()
                .map_err(|e| CaptureError::environment(format!("write to the driver: {e}")))?;
            self.child
                .write(&line)
                .await
                .map_err(|e| CaptureError::environment(format!("write to the driver: {e}")))?;
            let reply = self
                .child
                .read_line()
                .await
                .map_err(|e| CaptureError::environment(format!("read from the driver: {e}")))?
                .ok_or_else(|| CaptureError::environment(DRIVER_EXITED))?;
            DriverReply::from_line(&reply)
                .map_err(|e| CaptureError::environment(format!("read from the driver: {e}")))?
                .into_result()
        }

        /// One checkpoint of the viewport, or of the whole page when `full_page`.
        async fn shoot(&mut self, id: &str, full_page: bool) -> Result<Checkpoint, CaptureError> {
            let start = Instant::now();
            let png = self.artifacts.png(id)?;
            let mut reply = self
                .call(&DriverRequest::Screenshot {
                    path: &png,
                    tree: self.tree,
                    full_page,
                })
                .await?;
            let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            let snapshot = reply.tree();
            if let Some(ref snap) = snapshot {
                self.effective_environment.viewport = snap.viewport;
                self.effective_environment.scale = snap.effective_scale();
            }
            Ok(Checkpoint {
                id: id.to_owned(),
                png,
                snapshot,
                som_png: None,
                som_marks: None,
                timing: Some(CaptureTiming {
                    screenshot_ms: elapsed,
                    tree_ms: None,
                    tree_skew_ms: None,
                }),
            })
        }

        /// Encodes `frames` into `mp4`, holding each until the next was taken.
        async fn encode(frames: &[Frame], mp4: &Path, list: &Path) -> Result<(), CaptureError> {
            Runtime::write(list, Encoder::frame_list(frames, None).as_bytes())
                .await
                .map_err(|e| CaptureError::environment(format!("write the frame list: {e}")))?;
            let status = Runtime::status(Encoder::command(list, mp4))
                .await
                .map_err(|e| CaptureError::environment(format!("run ffmpeg: {e}")))?;
            if status.success() {
                Ok(())
            } else {
                Err(CaptureError::environment(format!(
                    "ffmpeg exited with {status}"
                )))
            }
        }
    }

    #[cfg_attr(feature = "async", async_trait::async_trait)]
    impl CaptureSession for WebSession {
        async fn perform(&mut self, action: &UiAction) -> Result<(), CaptureError> {
            self.call(&DriverRequest::Perform { action })
                .await
                .map(|_| ())
        }

        async fn wait_for(&mut self, condition: &WaitCondition) -> Result<(), CaptureError> {
            self.call(&DriverRequest::Wait { condition })
                .await
                .map(|_| ())
        }

        async fn screenshot(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
            self.shoot(id, false).await
        }

        async fn screenshot_full_page(&mut self, id: &str) -> Result<Checkpoint, CaptureError> {
            self.shoot(id, true).await
        }

        async fn start_recording(&mut self) -> Result<(), CaptureError> {
            let dir = self.artifacts.file(FRAMES_DIR);
            let _ = Runtime::remove_dir_all(&dir).await;
            Runtime::create_dir_all(&dir)
                .await
                .map_err(|e| CaptureError::environment(format!("create {}: {e}", dir.display())))?;
            self.call(&DriverRequest::StartRecording { dir: &dir })
                .await?;
            Ok(())
        }

        async fn stop_recording(&mut self, id: &str) -> Result<Clip, CaptureError> {
            let mp4 = self.artifacts.mp4(id)?;
            let reply = self.call(&DriverRequest::StopRecording).await?;
            let dir = self.artifacts.file(FRAMES_DIR);
            let encoded = if reply.frames.is_empty() {
                Err(CaptureError::environment(NO_FRAMES))
            } else {
                Self::encode(&reply.frames, &mp4, &dir.join(FRAME_LIST)).await
            };
            let _ = Runtime::remove_dir_all(&dir).await;
            encoded?;
            Ok(Clip {
                id: id.to_owned(),
                mp4,
                telemetry: None,
            })
        }

        fn effective_environment(&self) -> Option<EffectiveEnvironment> {
            Some(self.effective_environment.clone())
        }

        async fn finish(mut self: Box<Self>) -> Result<(), CaptureError> {
            let closed = self.call(&DriverRequest::Close).await.map(|_| ());
            self.child.kill().await;
            let _ = Runtime::remove_dir_all(&self.artifacts.file(FRAMES_DIR)).await;
            closed
        }
    }
}

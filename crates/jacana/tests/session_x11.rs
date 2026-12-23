//! The X11 backend as a session, in both flavours: one display serves several checkpoints and a clip.

#![cfg(unix)]

#[maybe_async_cfg::maybe(
    idents(flavour(sync = "sync", async = "asynchronous")),
    sync(feature = "sync", drop_attrs(async_test)),
    async(feature = "async", drop_attrs(sync_test))
)]
mod flavour {
    #[allow(unused_imports)]
    use core::prelude::v1::test as sync_test;
    #[allow(unused_imports)]
    use tokio::test as async_test;

    /// Moves the names this flavour's tests use away from the other flavour's,
    /// so both can run at once.
    #[maybe_async_cfg::only_if(sync)]
    const TAG: &str = "sync";
    #[maybe_async_cfg::only_if(async)]
    const TAG: &str = "async";

    use jacana::{
        flavour::{LinuxX11Backend, run_plan},
        session::{Environment, Plan, Step, Target, UiTreeMode, WaitCondition},
    };
    use jacana_protocol::{CoordinateSpace, SnapshotSource, WidgetKind};
    use std::{fs, path::PathBuf, process::Command};

    const VIEWPORT: [u32; 2] = [320, 240];
    const GTK4_VIEWPORT: [u32; 2] = [640, 480];
    /// Pause between the two checkpoints, so the clip has some length.
    const CLIP_MS: u64 = 600;
    /// How long the placeholder target lives.
    const TARGET_SECONDS: &str = "30";

    fn available(tool: &str) -> bool {
        Command::new("which")
            .arg(tool)
            .output()
            .is_ok_and(|output| output.status.success())
    }

    #[sync_test]
    #[async_test]
    async fn one_display_serves_two_checkpoints_and_a_clip() {
        if !available("Xvfb") || !available("ffmpeg") {
            return;
        }
        let out = std::env::temp_dir().join(format!("jacana-{TAG}-session-x11"));
        let _ = fs::remove_dir_all(&out);
        let mut environment = Environment::new(VIEWPORT);
        environment.warmup_ms = 100;
        let plan = Plan {
            target: Target {
                command: "sleep".to_owned(),
                args: vec![TARGET_SECONDS.to_owned()],
            },
            environment,
            steps: vec![
                Step::Checkpoint {
                    id: "before".to_owned(),
                    full_page: false,
                },
                Step::StartRecording,
                Step::Wait {
                    condition: WaitCondition::Delay { ms: CLIP_MS },
                },
                Step::Checkpoint {
                    id: "after".to_owned(),
                    full_page: false,
                },
                Step::StopRecording {
                    id: "walk".to_owned(),
                },
            ],
            allow_degraded: false,
        };
        let bundle = run_plan(&LinuxX11Backend::default(), &plan, &out)
            .await
            .unwrap();
        assert_eq!(bundle.checkpoints.len(), 2);
        assert!(bundle.checkpoints.iter().all(|c| c.png.is_file()));
        assert!(bundle.clips[0].mp4.is_file());
        assert!(!out.join(".recording.mp4").exists());
        let _ = fs::remove_dir_all(&out);
    }

    #[sync_test]
    #[async_test]
    async fn a_recording_stopped_at_once_still_yields_a_clip() {
        if !available("Xvfb") || !available("ffmpeg") {
            return;
        }
        let out = std::env::temp_dir().join(format!("jacana-{TAG}-session-x11-short"));
        let _ = fs::remove_dir_all(&out);
        let mut environment = Environment::new(VIEWPORT);
        environment.warmup_ms = 0;
        let plan = Plan {
            target: Target {
                command: "sleep".to_owned(),
                args: vec![TARGET_SECONDS.to_owned()],
            },
            environment,
            steps: vec![
                Step::StartRecording,
                Step::StopRecording {
                    id: "short".to_owned(),
                },
            ],
            allow_degraded: false,
        };
        let bundle = run_plan(&LinuxX11Backend::default(), &plan, &out)
            .await
            .unwrap();
        assert!(fs::metadata(&bundle.clips[0].mp4).unwrap().len() > 0);
        let _ = fs::remove_dir_all(&out);
    }

    /// Another X server, stopped when dropped.
    struct OtherServer {
        process: std::process::Child,
        display_num: u16,
    }

    impl OtherServer {
        fn start() -> Self {
            let mut process = Command::new("Xvfb")
                .args(["-nolisten", "tcp", "-displayfd", "1"])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let mut report = String::new();
            let stdout = process.stdout.take().unwrap();
            std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut report).unwrap();
            Self {
                process,
                display_num: report.trim().parse().unwrap(),
            }
        }
    }

    impl Drop for OtherServer {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    #[sync_test]
    #[async_test]
    async fn a_display_in_use_is_refused_instead_of_captured() {
        if !available("Xvfb") {
            return;
        }
        let other = OtherServer::start();
        let out = std::env::temp_dir().join(format!("jacana-{TAG}-session-x11-in-use"));
        let plan = Plan {
            target: Target {
                command: "sleep".to_owned(),
                args: vec![TARGET_SECONDS.to_owned()],
            },
            environment: Environment::new(VIEWPORT),
            steps: Vec::new(),
            allow_degraded: false,
        };
        let taken = LinuxX11Backend {
            display_num: Some(other.display_num),
        };
        let error = run_plan(&taken, &plan, &out).await.unwrap_err();
        assert_eq!(error.class, jacana::session::ErrorClass::Environment);
        assert!(error.message.contains("in use"), "{error}");
        // Without a number, the session takes a display of its own.
        run_plan(&LinuxX11Backend::default(), &plan, &out)
            .await
            .unwrap();
        let _ = fs::remove_dir_all(&out);
    }

    #[sync_test]
    #[async_test]
    async fn a_missing_target_is_a_target_error_and_leaves_nothing_running() {
        if !available("Xvfb") {
            return;
        }
        let out = std::env::temp_dir().join(format!("jacana-{TAG}-session-x11-missing"));
        let plan = Plan {
            target: Target {
                command: "/nonexistent/jacana-target".to_owned(),
                args: Vec::new(),
            },
            environment: Environment::new(VIEWPORT),
            steps: Vec::new(),
            allow_degraded: false,
        };
        let error = run_plan(&LinuxX11Backend::default(), &plan, &out)
            .await
            .unwrap_err();
        assert_eq!(error.class, jacana::session::ErrorClass::Target);
        let _ = fs::remove_dir_all(&out);
    }

    #[sync_test]
    #[async_test]
    async fn an_unsafe_id_is_refused_before_anything_starts() {
        let plan = Plan {
            target: Target {
                command: "sleep".to_owned(),
                args: Vec::new(),
            },
            environment: Environment::new(VIEWPORT),
            steps: vec![Step::Checkpoint {
                id: "../escape".to_owned(),
                full_page: false,
            }],
            allow_degraded: false,
        };
        let out = std::env::temp_dir().join(format!("jacana-{TAG}-session-x11-id"));
        let error = run_plan(&LinuxX11Backend::default(), &plan, &out)
            .await
            .unwrap_err();
        assert!(error.message.contains("valid id"));
        assert!(!out.exists());
    }

    #[sync_test]
    #[async_test]
    async fn gtk4_app_emits_live_atspi_tree_and_som_overlay() {
        let gtk4_bin = PathBuf::from("/tmp/jacana-gtk4-target/debug/gtk4-notes");
        if !available("Xvfb")
            || !available("ffmpeg")
            || !available("dbus-daemon")
            || !gtk4_bin.is_file()
        {
            return;
        }
        let out = std::env::temp_dir().join(format!("jacana-{TAG}-session-x11-atspi"));
        let _ = fs::remove_dir_all(&out);
        let mut environment = Environment::new(GTK4_VIEWPORT);
        environment.ui_tree = UiTreeMode::Interactive;
        environment.som = true;
        let plan = Plan {
            target: Target {
                command: gtk4_bin.display().to_string(),
                args: Vec::new(),
            },
            environment,
            steps: vec![Step::Checkpoint {
                id: "gtk4".to_owned(),
                full_page: false,
            }],
            allow_degraded: false,
        };
        let bundle = run_plan(&LinuxX11Backend::default(), &plan, &out)
            .await
            .unwrap();
        let checkpoint = &bundle.checkpoints[0];
        let timing = checkpoint
            .timing
            .expect("X11 AT-SPI backend must record CaptureTiming");
        assert!(timing.tree_skew_ms.is_some());
        let snap = checkpoint
            .snapshot
            .as_ref()
            .expect("AT-SPI snapshot must be captured");
        assert_eq!(snap.source, SnapshotSource::Atspi);
        assert_eq!(
            snap.coordinate_space,
            CoordinateSpace::Window { origin: [0.0, 0.0] }
        );
        let marks = checkpoint
            .som_marks
            .as_ref()
            .expect("SoM index must be populated from live AT-SPI tree");
        assert!(
            marks.marks.iter().any(|m| m.kind == WidgetKind::Button),
            "expected at least one interactive button in AT-SPI SoM marks"
        );
        let som_png = checkpoint
            .som_png
            .as_ref()
            .expect("SoM PNG must be rendered");
        assert!(som_png.is_file());
        assert!(fs::metadata(som_png).unwrap().len() > 0);
        let _ = fs::remove_dir_all(&out);
    }
}

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Folder, inside the output directory, where a recording's frames wait for encoding.
pub(crate) const FRAMES_DIR: &str = ".recording-frames";
/// Name of the list that tells `ffmpeg` which frames make a clip.
pub(crate) const FRAME_LIST: &str = "frames.txt";
/// Display time given to the last frame of a clip, in seconds.
const LAST_FRAME_SECONDS: f64 = 0.1;
/// Milliseconds per second.
const MS_PER_SECOND: f64 = 1000.0;
/// The concat image demuxer defaults to 25 fps; use millisecond precision for frame durations.
const CONCAT_INPUT_FRAMERATE: &str = "1000";
/// How every clip is encoded.
///
/// Without B-frames: frames come at uneven times, and when the last one stored is shown before
/// another, the file gets a duration that ends too soon and players cut the end of the clip.
pub(crate) const H264: [&str; 6] = ["-c:v", "libx264", "-bf", "0", "-pix_fmt", "yuv420p"];
/// The filter that makes both sides of a frame even, as the encoder needs them.
pub(crate) const EVEN_SIZE: &str = "scale=trunc(iw/2)*2:trunc(ih/2)*2";
/// The most of what `ffmpeg` says that an error repeats.
const MAX_STDERR_TAIL_BYTES: usize = 512;

/// One recorded frame: its file and when it was shown, in milliseconds.
pub(crate) struct Frame {
    pub(crate) file: PathBuf,
    pub(crate) ms: f64,
}

/// Turns the frames of a recording into a clip.
pub(crate) struct Encoder;

impl Encoder {
    /// Escapes a path for `ffmpeg`'s concat demuxer single-quoted `file '...'` syntax.
    fn escape_concat_path(path: &Path) -> String {
        Self::absolute(path)
            .display()
            .to_string()
            .replace('\'', "'\\''")
    }

    /// Formats an `ffmpeg` failure with a bounded tail of its captured `stderr`.
    pub(crate) fn failure_message(output: &std::process::Output) -> String {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let trimmed = stderr.trim();
        if trimmed.is_empty() {
            return format!("ffmpeg exited with {}", output.status);
        }
        let tail = if trimmed.len() > MAX_STDERR_TAIL_BYTES {
            let mut start = trimmed.len() - MAX_STDERR_TAIL_BYTES;
            while !trimmed.is_char_boundary(start) {
                start += 1;
            }
            format!("...{}", trimmed[start..].trim_start())
        } else {
            trimmed.to_owned()
        };
        format!("ffmpeg exited with {}: {tail}", output.status)
    }

    /// The `ffmpeg` concat list that holds each frame until the next was taken, and the last
    /// one until `end_ms`, when the clip ended on the frames' clock, if that is later than the
    /// default hold.
    pub(crate) fn frame_list(frames: &[Frame], end_ms: Option<f64>) -> String {
        let mut script = String::new();
        for (index, frame) in frames.iter().enumerate() {
            let seconds = frames.get(index + 1).map_or_else(
                || Self::last_hold(frame, end_ms),
                |next| (next.ms - frame.ms) / MS_PER_SECOND,
            );
            let _ = write!(
                script,
                "file '{}'\noption framerate {CONCAT_INPUT_FRAMERATE}\nduration {seconds:.3}\n",
                Self::escape_concat_path(&frame.file)
            );
        }
        // The concat demuxer ignores the duration of the last entry unless it is repeated.
        if let Some(last) = frames.last() {
            let _ = writeln!(
                script,
                "file '{}'\noption framerate {CONCAT_INPUT_FRAMERATE}",
                Self::escape_concat_path(&last.file)
            );
        }
        script
    }

    /// Seconds the last frame is held: until `end_ms`, but never less than the default hold.
    fn last_hold(last: &Frame, end_ms: Option<f64>) -> f64 {
        end_ms.map_or(LAST_FRAME_SECONDS, |end| {
            ((end - last.ms) / MS_PER_SECOND).max(LAST_FRAME_SECONDS)
        })
    }

    /// `path` made absolute, because `ffmpeg` reads the paths in a list relative to the
    /// list's own folder, not to the working directory.
    fn absolute(path: &Path) -> PathBuf {
        std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
    }

    /// The `ffmpeg` command that encodes the frames listed in `list` into `mp4`.
    pub(crate) fn command(list: &Path, mp4: &Path) -> Command {
        let mut command = crate::ffmpeg::command();
        command
            .args(["-y", "-f", "concat", "-safe", "0", "-i"])
            .arg(list)
            .args(["-vf", EVEN_SIZE, "-fps_mode", "vfr"])
            .args(H264)
            .args(["-movflags", "+faststart"])
            .arg(mp4)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::runtime::Runtime;

    const RELATIVE_FRAME: &str = "out/.recording-frames/frame000000.jpg";

    #[test]
    fn the_frame_list_names_frames_by_absolute_path() {
        let list = Encoder::frame_list(
            &[Frame {
                file: PathBuf::from(RELATIVE_FRAME),
                ms: 0.0,
            }],
            None,
        );
        let expected =
            std::path::absolute(std::env::current_dir().unwrap().join(RELATIVE_FRAME)).unwrap();
        assert!(list.contains(&format!("file '{}'", expected.display())));
    }

    fn two_frames() -> [Frame; 2] {
        ["a", "b"].map(|name| Frame {
            file: PathBuf::from(format!("/frames/{name}.jpg")),
            ms: if name == "a" { 0.0 } else { 100.0 },
        })
    }

    fn last_duration(list: &str) -> &str {
        let entry = list
            .lines()
            .rev()
            .find(|line| line.starts_with("duration "));
        entry.unwrap().trim_start_matches("duration ")
    }

    #[test]
    fn the_last_frame_is_held_until_the_clip_ends() {
        let list = Encoder::frame_list(&two_frames(), Some(1500.0));
        assert_eq!(last_duration(&list), "1.400");
    }

    #[test]
    fn the_last_frame_keeps_the_default_hold_without_an_end_or_before_it() {
        assert_eq!(
            last_duration(&Encoder::frame_list(&two_frames(), None)),
            "0.100"
        );
        // An end earlier than the default hold must not shorten the clip.
        let list = Encoder::frame_list(&two_frames(), Some(120.0));
        assert_eq!(last_duration(&list), "0.100");
    }

    /// Encodes a clip of frames shown at `times`, in milliseconds, that ends at `end_ms`, and
    /// gives what `ffprobe` says about `entries` of it; `None` without the tools.
    fn probe_clip(times: &[f64], end_ms: Option<f64>, entries: &str) -> Option<String> {
        let probe_available = Command::new("ffprobe").arg("-version").output().is_ok();
        if !probe_available || crate::ffmpeg::command().arg("-version").output().is_err() {
            return None;
        }
        let dir = Runtime::private_dir().unwrap();
        let frames: Vec<_> = times
            .iter()
            .enumerate()
            .map(|(index, ms)| {
                let file = dir.join(format!("frame-{index}.ppm"));
                let shade = u8::try_from(index * 40).unwrap();
                let mut ppm = b"P6\n2 2\n255\n".to_vec();
                ppm.extend_from_slice(&[shade, 0, 0].repeat(4));
                std::fs::write(&file, ppm).unwrap();
                Frame { file, ms: *ms }
            })
            .collect();
        let list = dir.join(FRAME_LIST);
        let mp4 = dir.join("clip.mp4");
        std::fs::write(&list, Encoder::frame_list(&frames, end_ms)).unwrap();
        let encoded = Runtime::output(Encoder::command(&list, &mp4)).unwrap();
        assert!(encoded.status.success(), "{encoded:?}");
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0"])
            .args(["-show_entries", entries, "-of", "csv=p=0"])
            .arg(&mp4)
            .output()
            .unwrap();
        assert!(probe.status.success(), "{probe:?}");
        std::fs::remove_dir_all(dir).unwrap();
        Some(String::from_utf8(probe.stdout).unwrap())
    }

    #[test]
    fn encoding_preserves_sixteen_millisecond_frame_timestamps() {
        const TIMES: [f64; 4] = [0.0, 16.0, 32.0, 48.0];
        let Some(probed) = probe_clip(&TIMES, None, "frame=best_effort_timestamp_time") else {
            return;
        };
        let timestamps: Vec<f64> = probed
            .lines()
            .map(|line| line.split(',').next().unwrap().parse().unwrap())
            .collect();
        assert!(timestamps.len() >= TIMES.len(), "{timestamps:?}");
        for pair in timestamps.windows(2).take(TIMES.len() - 1) {
            let interval = pair[1] - pair[0];
            assert!(
                (interval - 0.016).abs() <= 0.001,
                "expected 16 ms PTS spacing, got {interval:.3} s"
            );
        }
    }

    #[test]
    fn a_clip_lasts_until_its_end_whatever_the_pauses_between_frames() {
        for (times, end_ms) in [
            (&[0.0, 40.0, 80.0, 713.0][..], 813.0),
            (&[0.0, 50.0, 100.0, 150.0], 750.0),
            (&[0.0, 16.0, 136.0, 1036.0], 1936.0),
        ] {
            let Some(probed) = probe_clip(times, Some(end_ms), "format=duration") else {
                return;
            };
            let seconds: f64 = probed.trim().parse().unwrap();
            assert!(
                (seconds - end_ms / MS_PER_SECOND).abs() < 0.01,
                "{times:?} until {end_ms} ms made a clip of {seconds} s"
            );
        }
    }

    #[test]
    fn frame_list_escapes_single_quotes_in_paths() {
        let list = Encoder::frame_list(
            &[Frame {
                file: PathBuf::from("out/user's/.recording-frames/frame000000.jpg"),
                ms: 0.0,
            }],
            None,
        );
        let sep = std::path::MAIN_SEPARATOR;
        let expected = format!("user'\\''s{sep}.recording-frames{sep}frame000000.jpg");
        assert!(
            list.contains(&expected),
            "expected escaped single quote in frame list: {list}"
        );
    }

    #[test]
    fn failure_message_includes_bounded_stderr_tail() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt as _;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt as _;

        let long_stderr = format!("{}final ffmpeg diagnostic", "x".repeat(800));
        let output = std::process::Output {
            status: std::process::ExitStatus::from_raw(1),
            stdout: Vec::new(),
            stderr: long_stderr.into_bytes(),
        };
        let msg = Encoder::failure_message(&output);
        assert!(msg.contains("final ffmpeg diagnostic"), "got: {msg}");
        assert!(
            msg.len() < 600,
            "expected bounded stderr tail, got len {}",
            msg.len()
        );
    }
}

//! Annotations and GIFs through `ffmpeg`, written once and generated for each flavour.

#[maybe_async_cfg::maybe(
    idents(
        flavour(sync = "sync", async = "asynchronous"),
        rt(sync = "rt_sync", async = "rt_async")
    ),
    sync(feature = "sync"),
    async(feature = "async")
)]
pub(crate) mod flavour {
    use crate::backend::annotate::{
        Ffmpeg, GIF_FAILED, PNG_FAILED, RUN_FAILED, RUN_GIF_FAILED, SOM_FAILED, VIDEO_FAILED,
    };
    use crate::common::rt::Runtime;
    use rupicola_protocol::{AnnotationBox, SomIndex, UiSnapshot};
    use std::path::Path;

    /// Renders `boxes` onto `input_png` and writes the annotated image to `output_png`
    /// using `ffmpeg`'s `drawbox` filter.
    ///
    /// # Errors
    ///
    /// Returns an error if `boxes` is empty, `ffmpeg` is missing, or encoding fails.
    pub async fn annotate_png(
        input_png: &Path,
        output_png: &Path,
        boxes: &[AnnotationBox],
        scale_factor: f64,
    ) -> Result<(), String> {
        let command = Ffmpeg::annotate_png(input_png, output_png, boxes, scale_factor)?;
        Ffmpeg::outcome(Runtime::status(command).await, RUN_FAILED, PNG_FAILED)
    }

    /// Renders Set-of-Mark boxes and 1-based numeric badges for every interactive widget in
    /// `snapshot` onto `input_png`, writing the result to `output_png` and returning the
    /// deterministic [`SomIndex`].
    ///
    /// Falls back to box-only rendering when the installed `ffmpeg` lacks `drawtext`.
    ///
    /// # Errors
    ///
    /// Returns an error if `snapshot` has no interactive widgets, `ffmpeg` is missing, or
    /// encoding fails.
    pub async fn annotate_som_png(
        input_png: &Path,
        output_png: &Path,
        snapshot: &UiSnapshot,
    ) -> Result<SomIndex, String> {
        let index = snapshot.to_som_index();
        let space = snapshot.coordinate_space;
        let scale = snapshot.effective_scale();
        let labeled =
            Ffmpeg::annotate_som(input_png, output_png, &index.marks, space, scale, true)?;
        if Ffmpeg::outcome(Runtime::status(labeled).await, RUN_FAILED, SOM_FAILED).is_ok() {
            return Ok(index);
        }
        let boxes_only =
            Ffmpeg::annotate_som(input_png, output_png, &index.marks, space, scale, false)?;
        Ffmpeg::outcome(Runtime::status(boxes_only).await, RUN_FAILED, SOM_FAILED)?;
        Ok(index)
    }

    /// Renders `boxes` (with optional temporal `TimeRange` gates) onto `input_mp4`
    /// and writes the annotated video to `output_mp4`.
    ///
    /// # Errors
    ///
    /// Returns an error if `boxes` is empty, `ffmpeg` is missing, or encoding fails.
    pub async fn annotate_video(
        input_mp4: &Path,
        output_mp4: &Path,
        boxes: &[AnnotationBox],
        scale_factor: f64,
    ) -> Result<(), String> {
        let command = Ffmpeg::annotate_video(input_mp4, output_mp4, boxes, scale_factor)?;
        Ffmpeg::outcome(Runtime::status(command).await, RUN_FAILED, VIDEO_FAILED)
    }

    /// Converts an MP4 walkthrough into an inline-friendly animated GIF for docs/READMEs.
    ///
    /// # Errors
    ///
    /// Returns an error if `ffmpeg` is missing or GIF conversion fails.
    pub async fn mp4_to_gif(
        input_mp4: &Path,
        output_gif: &Path,
        max_width: u32,
    ) -> Result<(), String> {
        let command = Ffmpeg::gif(input_mp4, output_gif, max_width);
        Ffmpeg::outcome(Runtime::status(command).await, RUN_GIF_FAILED, GIF_FAILED)
    }
}

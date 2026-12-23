use crate::session::{self, CaptureError};
use std::path::{Path, PathBuf};

/// Where a session writes its files, named by checked ids.
#[derive(Clone, Debug)]
pub(crate) struct Artifacts {
    out: PathBuf,
}

impl Artifacts {
    /// The files of a session inside `out`, which is created if it has to be.
    ///
    /// # Errors
    ///
    /// An environment error when it cannot be created.
    pub(crate) fn create(out: &Path) -> Result<Self, CaptureError> {
        std::fs::create_dir_all(out)
            .map_err(|e| CaptureError::environment(format!("create {}: {e}", out.display())))?;
        Ok(Self {
            out: out.to_path_buf(),
        })
    }

    /// The file for a screenshot called `id`.
    ///
    /// # Errors
    ///
    /// When `id` is not a safe file name.
    pub(crate) fn png(&self, id: &str) -> Result<PathBuf, CaptureError> {
        Ok(self.out.join(format!("{}.png", session::checked_id(id)?)))
    }

    /// The file for a clip called `id`.
    ///
    /// # Errors
    ///
    /// When `id` is not a safe file name.
    pub(crate) fn mp4(&self, id: &str) -> Result<PathBuf, CaptureError> {
        Ok(self.out.join(format!("{}.mp4", session::checked_id(id)?)))
    }

    /// The file inside the output directory called `name`.
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.out.join(name)
    }
}

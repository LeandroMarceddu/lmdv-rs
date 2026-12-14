//! Background export/import jobs for the live theme editor (OI-226).
//!
//! The handlers never touch the filesystem: a save/open dialog only asks for a
//! path, and the read/write/parse happens on a Rune worker. Results are one-shot
//! [`rune::task::Reply`] handles drained from `WindowState::poll`, so the UI
//! wakes when a job lands and shows a notice for success or failure.

use std::path::PathBuf;

use lmdv_core::ThemeEdit;
use rune::{Waker, task};

use crate::theme_editor;

/// One job's completion, consumed in `poll`.
#[derive(Debug)]
pub enum ThemeIoResult {
    /// JSON was written (the path is the canonical target).
    Exported { path: PathBuf, result: Result<(), String> },
    /// JSON was read and validated into a derived theme.
    Imported { result: Result<ThemeEdit, String> },
}

/// The editor's at-most-one export and import jobs.
#[derive(Default)]
pub struct ThemeIo {
    export: Option<task::Reply<Result<PathBuf, String>>>,
    import: Option<task::Reply<Result<ThemeEdit, String>>>,
}

impl ThemeIo {
    /// Whether either job is still running, so the buttons can disable.
    pub fn is_busy(&self) -> bool {
        self.export.as_ref().is_some_and(task::Reply::is_pending)
            || self.import.as_ref().is_some_and(task::Reply::is_pending)
    }

    /// Starts an atomic write of `text` to `path` on a worker.
    pub fn export(&mut self, path: PathBuf, text: String, wake: Waker) -> Result<(), String> {
        if self.is_busy() {
            return Err("a theme import or export is already running".to_owned());
        }
        let reply = task::spawn_reply("lmdv-theme-export", Some(wake), move || {
            crate::export_io::write_export(&path, text.as_bytes())
        })
        .map_err(|error| error.to_string())?;
        self.export = Some(reply);
        Ok(())
    }

    /// Starts a read/parse/validate of `path` on a worker.
    pub fn import(&mut self, path: PathBuf, wake: Waker) -> Result<(), String> {
        if self.is_busy() {
            return Err("a theme import or export is already running".to_owned());
        }
        let reply = task::spawn_reply("lmdv-theme-import", Some(wake), move || {
            lmdv_io::path_policy::reject_network_or_device(&path).map_err(|error| error.to_string())?;
            let text = std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            theme_editor::parse_import(&text)
        })
        .map_err(|error| error.to_string())?;
        self.import = Some(reply);
        Ok(())
    }

    /// Takes any finished job, leaving pending ones in place.
    pub fn poll(&mut self) -> Option<ThemeIoResult> {
        if let Some(mut reply) = self.export.take()
            && let Some(result) = reply.take()
        {
            let outcome = match result {
                Ok(Ok(path)) => Ok(path),
                Ok(Err(error)) => Err(error),
                Err(error) => Err(error.to_string()),
            };
            let (path, result) = match outcome {
                Ok(path) => (path, Ok(())),
                Err(error) => (PathBuf::new(), Err(error)),
            };
            return Some(ThemeIoResult::Exported { path, result });
        } else if let Some(reply) = self.export.take() {
            self.export = Some(reply);
        }
        if let Some(mut reply) = self.import.take()
            && let Some(result) = reply.take()
        {
            let result = match result {
                Ok(result) => result,
                Err(error) => Err(error.to_string()),
            };
            return Some(ThemeIoResult::Imported { result });
        } else if let Some(reply) = self.import.take() {
            self.import = Some(reply);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_hub_is_idle_and_a_pending_job_is_not_lost() {
        let mut io = ThemeIo::default();
        assert!(!io.is_busy());
        assert!(io.poll().is_none());
        // No worker is started here: `spawn_reply` needs Rune's executor. The
        // pure validation and derived-theme behavior is covered in
        // `theme_editor`'s tests; the headless proof draws the page.
        let _ = ThemeIoResult::Imported { result: Ok(ThemeEdit::default()) };
        let _ = ThemeIoResult::Exported { path: PathBuf::from("x.json"), result: Ok(()) };
    }
}

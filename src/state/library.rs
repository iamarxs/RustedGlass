use super::worker::{prep, PreparedImport};
use super::*;

impl State {
    /// Changes how the next image is picked while preserving the current image and playlist.
    pub fn set_random_order(&mut self, enabled: bool) {
        self.knobs.random_order = enabled;
        self.config
            .set("EnableRandomDisplayOrder", Value::Bool(enabled));
        self.photos.reset_random_pass();
    }

    /// The splitter's answer: the playlist pane's new share of the window, in whole
    /// percent, clamped and marked for saving. The share — not a pixel width — is
    /// stored, so resizing the window never alters the pane.
    pub fn set_playlist_percent(&mut self, percent: f64) {
        let percent = crate::view::clamp_playlist_percent(percent);
        self.playlist_percent = percent;
        self.config
            .set(crate::view::PANE_PERCENT_KEY, Value::from(percent as u64));
    }

    /// Replace the playlist with supported paths from the picker or drop.
    pub fn open_files(&mut self, paths: &[PathBuf]) {
        if self.worker.is_some() {
            if let [path] = paths {
                if photo::is_image_file(path, &self.photos.formats) && path.is_file() {
                    self.open_direct_image(path);
                    return;
                }
            }
            self.submit_import(
                Source::Batch {
                    paths: paths.to_vec(),
                    include_hidden: self.knobs.include_hidden,
                    recurse: self.knobs.recurse,
                },
                true,
            );
            return;
        }
        let rows = prep::batch(
            paths,
            self.knobs.include_hidden,
            self.knobs.recurse,
            &self.photos.formats,
        );
        // `from_files` sorts the rows by name, the order a replacing batch arrives in.
        let photos = PhotoList::from_files(&rows.files, photo::image_formats());
        self.report_skipped(rows.skipped);
        self.report_import_error(rows.read_error);
        if !photos.is_empty() {
            self.photos = photos;
            // A playlist in the batch had its saved metadata checked like any open's.
            crate::playlist::seed_saved(&self.photos, rows.saved);
            self.load_current();
        }
    }

    pub fn open_folder(&mut self, dir: &Path) {
        self.notice = None;
        if self.worker.is_some() {
            self.submit_import(
                Source::Folder {
                    path: dir.to_path_buf(),
                    include_hidden: self.knobs.include_hidden,
                    recurse: self.knobs.recurse,
                    seed: None,
                },
                true,
            );
            return;
        }
        let rows = prep::folder(
            dir,
            self.knobs.include_hidden,
            self.knobs.recurse,
            &self.photos.formats,
        );
        self.report_import_error(rows.read_error);
        if !rows.files.is_empty() {
            self.photos = PhotoList::empty();
            self.photos.files = rows.files;
            self.load_current();
        }
    }

    /// Append supported paths, keeping intentional duplicate entries.
    pub fn add_files(&mut self, paths: &[PathBuf]) -> usize {
        if self.worker.is_some() {
            return if self.submit_import(
                Source::Batch {
                    paths: paths.to_vec(),
                    include_hidden: self.knobs.include_hidden,
                    recurse: self.knobs.recurse,
                },
                false,
            ) {
                // The count arrives with the Appended event; batched drops report there.
                paths.len()
            } else {
                0
            };
        }
        let rows = prep::paths(paths, &self.photos.formats);
        self.append_rows(rows)
    }

    pub(super) fn append_rows(&mut self, rows: PreparedImport) -> usize {
        let was_empty = self.photos.is_empty();
        let PreparedImport { files, saved, .. } = rows;
        let added = self.photos.extend_files(files);
        if !saved.is_empty() {
            // A dropped playlist's saved metadata rides along as written, like an open's.
            crate::playlist::seed_saved(&self.photos, saved);
        }
        self.report_skipped(rows.skipped);
        self.report_remote_rows(rows.remote);
        self.report_import_error(rows.read_error);
        if added > 0 && was_empty {
            self.load_current();
            return self.photos.len();
        }
        added
    }

    pub fn add_folder(&mut self, dir: &Path) -> usize {
        if self.worker.is_some() {
            self.submit_import(
                Source::Folder {
                    path: dir.to_path_buf(),
                    include_hidden: self.knobs.include_hidden,
                    recurse: self.knobs.recurse,
                    seed: None,
                },
                false,
            );
            return 0;
        }
        let rows = prep::folder(
            dir,
            self.knobs.include_hidden,
            self.knobs.recurse,
            &self.photos.formats,
        );
        self.append_rows(rows)
    }

    pub fn append_drop(&mut self, paths: Vec<PathBuf>) {
        if self.worker.is_some() {
            self.add_files(&paths);
            return;
        }
        let rows = prep::batch(
            &paths,
            self.knobs.include_hidden,
            self.knobs.recurse,
            &self.photos.formats,
        );
        self.append_rows(rows);
    }

    /// Reports how many import candidates were dropped.
    pub(super) fn report_skipped(&mut self, skipped: usize) {
        self.notice = (skipped != 0).then(|| format!("Skipped {skipped} unsupported image(s)."));
    }

    pub(super) fn report_import_error(&mut self, error: Option<String>) {
        if let Some(error) = error {
            self.notice = Some(match self.notice.take() {
                Some(other) => format!("{error} {other}"),
                None => error,
            });
        }
    }

    /// The few-second warning that network shares are being accessed, without gating
    /// the import on an answer.
    pub(super) fn report_remote_rows(&mut self, count: usize) {
        if count != 0 {
            let message = format!("Opening {count} image(s) on network shares.");
            self.notice = Some(match self.notice.take() {
                Some(other) => format!("{other} {message}"),
                None => message,
            });
        }
    }

    /// Read paths in playlist order and report missing entries together.
    pub fn open_playlist(&mut self, path: &Path) -> Result<usize, String> {
        if self.worker.is_some() {
            if self.submit_import(
                Source::PlaylistFile {
                    path: path.to_path_buf(),
                },
                true,
            ) {
                self.open_playlist_path = Some(path.to_path_buf());
                return Ok(0);
            }
            return Err(format!(
                "Could not queue the playlist at {}",
                path.display()
            ));
        }
        let rows = prep::playlist(path, &self.photos.formats)?;
        // Every row is a file, a missing path or a skipped one, so the original count is
        // their sum: an empty playlist still clears, an all-missing one leaves the rows.
        let original_count = rows.files.len() + rows.skipped + rows.missing;
        let loaded = !rows.files.is_empty() || original_count == 0;
        self.report_skipped(rows.skipped);
        if loaded {
            self.photos = PhotoList::empty();
            self.photos.files = rows.files;
            if let Some(active) = self.startup_select.take() {
                if let Some(index) = self.photos.files.iter().position(|path| path == &active) {
                    self.photos.index = index;
                }
            }
            // The saved metadata rides along as written; the image's own play
            // is where it is checked against the live file.
            crate::playlist::seed_saved(&self.photos, rows.saved);
            self.load_current();
            if self.message.is_none() {
                // A notice, so it expires on its own timer and merges with whatever
                // the open already reported.
                let opened = format!(
                    "Opened {} images from {}",
                    self.photos.len(),
                    path.display()
                );
                self.notice = Some(match self.notice.take() {
                    Some(other) => format!("{other} {opened}"),
                    None => opened,
                });
            }
        }
        if rows.missing != 0 {
            let warning = format!("Playlist skipped {} missing image(s).", rows.missing);
            self.notice = Some(match self.notice.take() {
                Some(other) => format!("{warning} {other}"),
                None => warning,
            });
        }
        self.report_remote_rows(rows.remote);
        Ok(if loaded { self.photos.len() } else { 0 })
    }

    /// Saves the visible playlist and selected image as the next session.
    pub(crate) fn save_last_session(&mut self) -> Result<usize, String> {
        let path = crate::config::session_playlist_path()
            .ok_or_else(|| "Could not locate the executable folder".to_string())?;
        let count = self.save_playlist(&path)?;
        let active = self
            .photos
            .current()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.config
            .set(crate::config::LAST_SESSION_IMAGE, Value::String(active));
        Ok(count)
    }

    /// Writes the rows, in the order they are shown, to a `.rgpl` file. A row the viewer
    /// has metadata for carries it after its path; the others stay plain paths.
    pub fn save_playlist(&mut self, path: &Path) -> Result<usize, String> {
        // The details the background pass collected, per shown row; a row it never
        // reached saves the plain path a save has always written.
        let rows: Vec<(PathBuf, Option<photo::Details>)> = self
            .photos
            .visible_rows()
            .map(|file| (file.clone(), crate::playlist::details_of(file)))
            .collect();
        let count = rgpl::write_file_with_details(
            path,
            rows.iter().map(|(file, details)| (file, details.as_ref())),
        )?;
        // A notice, so it expires on its own timer.
        self.notice = Some(format!("Saved {} rows to {}", count, path.display()));
        Ok(count)
    }

    /// Takes the shown entry out of the playlist, leaving the file on disk.
    pub fn remove_current(&mut self) -> bool {
        let undo = self.capture_playlist_edit();
        if self.photos.remove_current().is_none() {
            return false;
        }
        self.commit_playlist_edit(undo);
        self.load_current();
        true
    }

    /// Takes the listed rows out of the playlist, leaving the files on disk. The shown picture
    /// stays shown when its row is not one of them.
    pub fn remove_many(&mut self, rows: &[usize]) {
        let undo = self.capture_playlist_edit();
        if self.photos.remove_rows(rows) != 0 {
            self.commit_playlist_edit(undo);
            self.load_current();
        }
    }
}

mod files;

use super::worker::OpenedOutcome;
use super::*;

impl State {
    pub(super) fn apply_opened(
        &mut self,
        generation: u64,
        identity: Option<crate::cache::FileStat>,
        outcome: OpenedOutcome,
    ) -> bool {
        if !self.accepts(generation) || !self.load_pending {
            return false;
        }
        self.load_pending = false;
        self.file_size = identity.map(|(len, _)| len);
        match outcome {
            OpenedOutcome::Still { image, eligible } => {
                self.animated_selection = false;
                if let Some(path) = self.photos.current().cloned() {
                    // The decode lane validated the file after the decode; storing takes
                    // its stat and no further stat of our own.
                    let validated = eligible.then_some(identity).flatten();
                    let (width, height) = (image.width, image.height);
                    // The image on screen: its pixels are resident whether or not the cache
                    // keeps them, so a huge one is stored regardless of the size gate.
                    self.bitmap = Some(crate::cache::store_validated_for(
                        &path,
                        validated,
                        image,
                        true,
                    ));
                    if let Some(stat) = validated {
                        // The play is the one moment a playlist's saved metadata is
                        // checked: the decode just read the file.
                        crate::playlist::played(&path, width, height, stat);
                    }
                }
            }
            OpenedOutcome::Cached => {
                if let Some(path) = self.photos.current().cloned() {
                    match identity.and_then(|stat| crate::cache::hit(&path, stat)) {
                        Some(bitmap) => {
                            // The cached entry was validated against the same stat, so
                            // the play refresh runs here too: a re-seeded saved line is
                            // checked on view, not only on a fresh decode.
                            if let Some(stat) = identity {
                                crate::playlist::played(&path, bitmap.width, bitmap.height, stat);
                            }
                            self.bitmap = Some(bitmap)
                        }
                        // The predicted hit was evicted meanwhile: reopen through the
                        // worker, which validates the file before decoding for real.
                        None => {
                            match self.worker.as_ref().map(|worker| {
                                worker.open(path.clone(), crate::cache::candidate(&path))
                            }) {
                                Some(Ok(generation)) => {
                                    self.selection = generation;
                                    self.load_pending = true;
                                }
                                Some(Err(_)) => {
                                    self.report_unreadable(&path, "The decoder is unavailable.")
                                }
                                None => {}
                            }
                        }
                    }
                }
            }
            OpenedOutcome::AnimatedFirst { frame } => {
                self.animated_selection = true;
                self.frame_pending = false;
                let (width, height) = (frame.image.width, frame.image.height);
                if let (Some(path), Some(stat)) = (self.photos.current(), identity) {
                    crate::playlist::played(path, width, height, stat);
                }
                self.show_frame(frame);
            }
            OpenedOutcome::Draft { image } => {
                // A draft of a huge JPEG shows at once; the full decode's Still
                // for the same generation replaces it, so the load stays pending.
                self.animated_selection = false;
                self.load_pending = true;
                self.show_frame(decode::AnimFrame { image, delay_ms: 0 });
            }
            OpenedOutcome::Failed { error } => {
                self.animated_selection = false;
                if let Some(path) = self.photos.current().cloned() {
                    self.report_unreadable(&path, &error);
                }
            }
        }
        if self.bitmap.is_none() && !self.load_pending {
            self.message = Some(
                "Drop files or a folder here. Press O to open files or F to open a folder.".into(),
            );
        }
        true
    }
}

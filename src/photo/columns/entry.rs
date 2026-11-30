//! One playlist entry's per-file details: the fields the columns show.

use std::borrow::Cow;
use std::fs::{self, File};
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use crate::cache::FileStat;

use super::image_type;

/// The cheap filesystem fields of one file, taken in a single stat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileFacts {
    pub(crate) size: u64,
    /// Modification time as Windows FILETIME ticks, including subsecond resolution.
    pub(crate) modified: u64,
}

/// The fields the columns show for one file.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Details {
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    /// Detected image format, or the extension when the header did not say.
    pub(crate) image_type: Option<Cow<'static, str>>,
    pub(crate) size: Option<u64>,
    /// Modification time as Windows FILETIME ticks, including subsecond resolution.
    pub(crate) modified: Option<u64>,
    /// The entry still says what a playlist file wrote; the row's own play refreshes it.
    pub(crate) saved: bool,
    pub(crate) header_attempted: bool,
}

impl Details {
    /// The stat fields only, as a seeded row looks before its header was read.
    pub(crate) fn from_facts(facts: FileFacts) -> Self {
        Self {
            size: Some(facts.size),
            modified: Some(facts.modified),
            ..Self::default()
        }
    }

    /// The fields a playlist file saved for a row, taken as written: the background
    /// pass never re-checks them, and the image's own play refreshes what changed.
    pub(crate) fn from_saved(
        width: Option<u32>,
        height: Option<u32>,
        image_type: Option<String>,
        size: Option<u64>,
        modified: Option<u64>,
    ) -> Self {
        let header_attempted = width.is_some() || height.is_some();
        Self {
            width,
            height,
            image_type: image_type.map(Cow::Owned),
            size,
            modified,
            saved: true,
            header_attempted,
        }
    }

    /// True while the entry still says what a playlist file wrote — the background
    /// pass leaves such rows alone.
    pub(crate) fn is_saved(&self) -> bool {
        self.saved
    }

    /// The stat fields when they were read from the live filesystem, not a playlist
    /// line — a read that reuses them would store stale facts as live truth.
    pub(crate) fn trusted_facts(&self) -> Option<FileFacts> {
        (!self.saved).then(|| self.facts()).flatten()
    }

    /// The details of an image the viewer just played: the decode read the file, so
    /// these are the live truth — the one moment saved metadata is checked.
    pub(crate) fn played(path: &Path, width: u32, height: u32, stat: FileStat) -> Self {
        let (size, modified) = stat;
        // FILETIME ticks since 1601: the Unix epoch is 11,644,473,600 seconds in.
        const UNIX_EPOCH_TICKS: u64 = 11_644_473_600 * 10_000_000;
        let ticks = match modified.duration_since(std::time::SystemTime::UNIX_EPOCH) {
            Ok(since) => UNIX_EPOCH_TICKS.saturating_add(ticks_of(since)),
            // Pre-1970 mtimes count back from the epoch; ticks below zero saturate.
            Err(too_early) => UNIX_EPOCH_TICKS.saturating_sub(ticks_of(too_early.duration())),
        };
        Self {
            width: Some(width),
            height: Some(height),
            image_type: Some(image_type::extension(path)),
            size: Some(size),
            modified: Some(ticks),
            saved: false,
            header_attempted: true,
        }
    }

    /// The filesystem fields when both were read, for a caller reusing one stat.
    pub(crate) fn facts(&self) -> Option<FileFacts> {
        let size = self.size?;
        let modified = self.modified?;
        Some(FileFacts { size, modified })
    }

    /// True once a header read was tried, even when it found nothing usable.
    pub(crate) fn header_read(&self) -> bool {
        self.header_attempted
    }

    /// The stat fields when given, otherwise one stat of the file; the image header
    /// only when asked, within the same limits Image Info uses.
    pub(crate) fn read_with_facts(
        path: &Path,
        facts: Option<FileFacts>,
        read_header: bool,
    ) -> Self {
        let file = read_header.then(|| File::open(path).ok()).flatten();
        let facts = facts.or_else(|| match &file {
            Some(file) => file.metadata().ok().and_then(facts_of),
            None => fs::metadata(path).ok().and_then(facts_of),
        });
        let mut read = Self {
            image_type: facts.is_some().then(|| image_type::extension(path)),
            size: facts.map(|facts| facts.size),
            modified: facts.map(|facts| facts.modified),
            header_attempted: read_header,
            ..Self::default()
        };
        if let Some(file) = file.filter(|_| facts.is_some()) {
            read.header(path, file);
        }
        read
    }

    /// One bounded read: filesystem fields always, the image header within the same
    /// limits Image Info uses.
    #[cfg(test)]
    pub(crate) fn read(path: &Path) -> Self {
        Self::read_with_facts(path, None, true)
    }
}

/// FILETIME ticks of a duration, saturating so a far timestamp cannot panic in debug.
fn ticks_of(duration: std::time::Duration) -> u64 {
    duration.as_secs().saturating_mul(10_000_000) + u64::from(duration.subsec_nanos()) / 100
}

/// One stat: the filesystem fields of an existing file.
pub(crate) fn facts_of(stat: fs::Metadata) -> Option<FileFacts> {
    stat.is_file().then(|| FileFacts {
        size: stat.len(),
        modified: stat.last_write_time(),
    })
}

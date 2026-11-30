//! Verifying playlist rows with directory enumerations instead of per-row stats: one
//! `read_dir` answers every row that lives in the directory, the same bulk read a
//! folder scan uses. On a network share that is one round trip per folder where one
//! stat per row was one round trip per file — the reason a playlist of a shared
//! folder opened far slower than dropping the folder itself. The enumeration answers
//! existence; each row's saved metadata rides along as the playlist wrote it.

use std::collections::HashMap;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{spec::PreparedImport, Gone};
use crate::photo;

/// Verifies one batch of rows: a row whose parent directory was already listed costs
/// no I/O, and every landing row reports through `found` the way a folder scan's do.
pub(super) fn verify(
    rows: &mut PreparedImport,
    pending: &mut Vec<(PathBuf, Option<photo::Details>)>,
    listings: &mut HashMap<PathBuf, HashMap<String, bool>>,
    gone: Gone,
    mut found: Option<&mut dyn FnMut(&Path)>,
) {
    for (file, saved) in pending.drain(..) {
        let entry = file
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .and_then(|parent| {
                let directory = listings
                    .entry(parent.to_path_buf())
                    .or_insert_with(|| listing(parent));
                file.file_name().map(|name| {
                    directory
                        .get(&name.to_string_lossy().to_lowercase())
                        .copied()
                })
            })
            .flatten();
        match entry {
            Some(true) => {
                rows.files.push(file.clone());
                // The saved metadata is taken as the playlist wrote it: the background
                // pass never re-checks it, and the image's own play refreshes it.
                if let Some(saved) = saved {
                    rows.saved.push((file.clone(), saved));
                }
                if let Some(found) = &mut found {
                    found(&file);
                }
            }
            // The directory lists the name, but it is no file.
            Some(false) => rows.skipped += 1,
            // The row's directory does not list it; an unreadable directory lists
            // nothing, so its rows count missing the way a failed stat did.
            None => match gone {
                Gone::Missing => rows.missing += 1,
                Gone::Skipped => rows.skipped += 1,
                Gone::Silent => {}
            },
        }
    }
}

/// One directory's entries by lowered name: `true` for a file, `false` for anything
/// else. Windows hands each entry's type out with the enumeration, so listing a
/// directory costs no stat per file.
fn listing(parent: &Path) -> HashMap<String, bool> {
    let mut entries = HashMap::new();
    let Ok(read) = std::fs::read_dir(parent) else {
        return entries;
    };
    for entry in read.flatten() {
        // The enumeration describes the link itself, not what it points at, so a row
        // that links to an image costs one stat of its target, as the folder scan does.
        let metadata = entry.metadata().and_then(|metadata| {
            if is_reparse_point(&metadata) {
                std::fs::metadata(entry.path())
            } else {
                Ok(metadata)
            }
        });
        if let Ok(metadata) = metadata {
            entries.insert(
                entry.file_name().to_string_lossy().to_lowercase(),
                metadata.is_file(),
            );
        }
    }
    entries
}

fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

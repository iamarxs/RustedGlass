//! The `.rgpl` playlist file: one path per line, a line starting with `#` is a comment.
//!
//! Saves use absolute paths. Relative paths in existing playlists still resolve from the
//! playlist's folder. A row the viewer had metadata for carries it after a tab —
//! `path\twidth\theight\ttype\tsize\tmodified`, empty fields unknown — and a row
//! without collected metadata stays a plain path.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use crate::photo::Details;

pub const EXTENSION: &str = "rgpl";
pub const PACKED_EXTENSION: &str = "rgplz";

mod packed;

/// The lines of a playlist file, comments and empty lines gone. `base` is the file the text came
/// from: a relative path is taken from its folder.
#[cfg(test)]
pub fn parse(text: &str, base: &Path) -> Vec<PathBuf> {
    read_rows(text.as_bytes(), base)
        .unwrap()
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

fn resolve(line: &str, directory: &Path) -> PathBuf {
    let path = PathBuf::from(line);
    if path.is_relative() {
        let joined = directory.join(&path);
        if joined.is_absolute() {
            std::path::absolute(&joined).unwrap_or(joined)
        } else {
            joined
        }
    } else {
        path
    }
}

/// The path rows of a playlist file for the format tests.
#[cfg(test)]
pub fn read_file(path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    visit_file(path, &|| true, &mut |path, _| paths.push(path))?;
    Ok(paths)
}

/// The rows with the metadata a previous save left on their lines.
#[cfg(test)]
pub fn read_file_with_details(path: &Path) -> Result<Vec<(PathBuf, Option<Details>)>, String> {
    let mut rows = Vec::new();
    visit_file(path, &|| true, &mut |path, saved| rows.push((path, saved)))?;
    Ok(rows)
}

/// Streams the file's rows to `row` as they are read, each with the metadata a previous
/// save left on its line. `active` is checked before every row and before every chunk of a
/// long row or of decompressed archive data, so a cancelled read returns `Ok` after the
/// caller stops sending rows.
pub fn visit_file(
    path: &Path,
    active: &dyn Fn() -> bool,
    row: &mut dyn FnMut(PathBuf, Option<Details>),
) -> Result<(), String> {
    if !active() {
        return Ok(());
    }
    let result = fs::File::open(path).and_then(|file| {
        if has_extension(path, PACKED_EXTENSION) {
            packed::visit(file, path, active, row)
        } else {
            visit_rows(file, path, active, row)
        }
    });
    if active() {
        result.map_err(|error| format!("{path:?}: {error}"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
fn read_rows(input: impl io::Read, path: &Path) -> io::Result<Vec<(PathBuf, Option<Details>)>> {
    let mut paths = Vec::new();
    visit_rows(input, path, &|| true, &mut |path, saved| {
        paths.push((path, saved))
    })?;
    Ok(paths)
}

fn visit_rows(
    input: impl io::Read,
    path: &Path,
    active: &dyn Fn() -> bool,
    row: &mut dyn FnMut(PathBuf, Option<Details>),
) -> io::Result<()> {
    let directory = path.parent().unwrap_or(path);
    let mut input = io::BufReader::with_capacity(64 * 1024, input);
    let mut bytes = Vec::new();
    let mut first = true;
    loop {
        if !active() {
            return Ok(());
        }
        let available = input.fill_buf()?;
        if !active() {
            return Ok(());
        }
        if available.is_empty() {
            if !bytes.is_empty() {
                push_row(&bytes, &mut first, directory, row)?;
            }
            return Ok(());
        }
        let take = available
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(available.len(), |index| index + 1);
        bytes.extend_from_slice(&available[..take]);
        input.consume(take);
        if bytes.last() == Some(&b'\n') {
            push_row(&bytes, &mut first, directory, row)?;
            bytes.clear();
        }
    }
}

fn push_row(
    bytes: &[u8],
    first: &mut bool,
    directory: &Path,
    row: &mut dyn FnMut(PathBuf, Option<Details>),
) -> io::Result<()> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "playlist is not valid UTF-8"))?;
    let line = text.lines().next().unwrap_or("");
    let line = if *first {
        *first = false;
        line.trim_start_matches('\u{feff}')
    } else {
        line
    };
    // The metadata block of a saved row follows the path's tab, recognized only whole
    // so a path that itself holds tabs stays a plain path.
    let (line, saved) = match line.split_once('\t') {
        Some((path, block)) => match saved_details(block) {
            Some(details) => (path, Some(details)),
            None => (line, None),
        },
        None => (line, None),
    };
    if line.trim().is_empty() || line.starts_with('#') {
        return Ok(());
    }
    row(resolve(line, directory), saved);
    Ok(())
}

/// The metadata block of a saved row: `width\theight\ttype\tsize\tmodified`, a field
/// empty when it was never collected. The block counts only whole — exactly five
/// fields, numeric dimensions and size and time, the way the save writes it — so a
/// path of its own tabs is never mistaken for one.
fn saved_details(block: &str) -> Option<Details> {
    let mut fields = block.split('\t');
    // A dimension is empty or numeric on a written line; anything else means this is
    // not a block, and the caller keeps the whole line as a plain path.
    let dimension = |field: Option<&str>| -> Option<Option<u32>> {
        match field? {
            "" => Some(None),
            text => Some(Some(text.parse().ok()?)),
        }
    };
    let width = dimension(fields.next())?;
    let height = dimension(fields.next())?;
    let image_type = fields.next().and_then(|text| {
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    });
    let size = fields.next()?.parse().ok()?;
    let modified = fields.next()?.parse().ok()?;
    (fields.next().is_none())
        .then(|| Details::from_saved(width, height, image_type, Some(size), Some(modified)))
}

/// Streams one absolute path per line. A failure mid-save leaves the old playlist in place.
/// Plain-path saves are the tests'; the viewer always writes its collected metadata.
#[cfg(test)]
pub fn write_file<'a>(
    path: &Path,
    files: impl IntoIterator<Item = &'a PathBuf>,
) -> Result<usize, String> {
    write_file_with_details(path, files.into_iter().map(|file| (file, None)))
}

/// The same rows, each with the metadata the viewer collected for it: a row whose
/// stat was never read stays a plain path, the way a save always wrote it.
pub fn write_file_with_details<'a>(
    path: &Path,
    rows: impl IntoIterator<Item = (&'a PathBuf, Option<&'a Details>)>,
) -> Result<usize, String> {
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    let mut count = 0usize;
    crate::atomic_file::write_with(&path, |output| {
        count = if has_extension(&path, PACKED_EXTENSION) {
            packed::write(output, rows)?
        } else {
            write_rows(output, rows)?
        };
        Ok(())
    })?;
    Ok(count)
}

fn write_rows<'a>(
    output: impl Write,
    rows: impl IntoIterator<Item = (&'a PathBuf, Option<&'a Details>)>,
) -> io::Result<usize> {
    let mut output = io::BufWriter::new(output);
    let mut count = 0;
    for (file, details) in rows {
        let absolute = std::path::absolute(file)?;
        let line = absolute.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{absolute:?} is not valid UTF-8"),
            )
        })?;
        output.write_all(line.as_bytes())?;
        // A path or a type field holding a tab would corrupt the row's fields on read.
        let details = details.filter(|read| {
            !line.contains('\t')
                && read
                    .image_type
                    .as_deref()
                    .map_or(true, |text| !text.contains('\t'))
        });
        if let Some(facts) = details.and_then(Details::facts) {
            write!(
                output,
                "\t{}\t{}\t{}\t{}\t{}",
                number(details.and_then(|read| read.width)),
                number(details.and_then(|read| read.height)),
                details
                    .and_then(|read| read.image_type.as_deref())
                    .unwrap_or_default(),
                facts.size,
                facts.modified,
            )?;
        }
        output.write_all(b"\n")?;
        count += 1;
    }
    output.flush()?;
    Ok(count)
}

fn number(value: Option<u32>) -> String {
    value.map_or_else(String::new, |value| value.to_string())
}

pub fn is_playlist_file(path: &Path) -> bool {
    has_extension(path, EXTENSION) || has_extension(path, PACKED_EXTENSION)
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .map(|e| e.eq_ignore_ascii_case(extension))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests;

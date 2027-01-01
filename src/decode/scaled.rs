//! Reduced-resolution JPEG drafts: a huge image shows a 1/8-scale decode first,
//! while the full decode continues in the same lane.
//!
//! zune-jpeg's scaled IDCT runs a reduced inverse transform per block and emits
//! 1/64 of the pixels, so a 300-megapixel panorama paints in a fraction of the
//! full decode's time. Only JPEGs at or above the draft threshold are drafted;
//! everything else goes straight to the full decode.

use std::path::Path;

use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::{JpegDecoder, JpegScale};

use super::{Decoded, MAX_DIMENSION};

/// A JPEG of this many pixels or more is drafted: below it the full decode is
/// fast enough that the extra file read would not pay off.
const DRAFT_PIXELS: u64 = 64 * 1024 * 1024;

/// True when a full decode of `width`x`height` is slow enough that showing a
/// reduced draft first pays off.
fn is_worth_drafting(width: usize, height: usize) -> bool {
    width as u64 * height as u64 >= DRAFT_PIXELS
}

/// A reduced-resolution draft of `path`, to show while the full decode runs, or
/// `None` when the file is not a big-enough JPEG — the caller falls through to
/// the full decode either way.
///
/// shortcut: the file is read once here and again by the full decode, even when
/// nothing is drafted; the draft check stays content-sniffing rather than a
/// header peek, so upgrade to a `File` seek-and-read if the double read shows.
pub fn draft(path: &Path) -> Option<Decoded> {
    let bytes = std::fs::read(path).ok()?;
    // JPEG SOI plus the next marker, sniffed from the content like the rest of
    // the decode path.
    if bytes.len() < 3 || bytes[0] != 0xFF || bytes[1] != 0xD8 || bytes[2] != 0xFF {
        return None;
    }
    let mut decoder = decoder_for(&bytes);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    if !is_worth_drafting(width, height) {
        return None;
    }
    if width > MAX_DIMENSION as usize || height > MAX_DIMENSION as usize {
        return None;
    }
    draft_decoder(&mut decoder)
}

/// The draft's own decoder, carrying the full decode's options: the app's budget
/// and dimension checks guard allocation, not zune's defaults — whose 16384 cap
/// would reject the very panoramas this drafts.
fn decoder_for(bytes: &[u8]) -> JpegDecoder<ZCursor<&[u8]>> {
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX);
    JpegDecoder::new_with_options(ZCursor::new(bytes), options)
}

/// Decodes the headers' image at 1/8 scale and stands it upright the way the
/// still path produces it. `None` for a file the scaled path cannot take
/// (lossless, DNL-declared height) or one that fails to decode; the full decode
/// handles those like any other.
fn draft_decoder(decoder: &mut JpegDecoder<ZCursor<&[u8]>>) -> Option<Decoded> {
    let scale = JpegScale::Eighth;
    let (width, height) = decoder.scaled_dimensions(scale)?;
    let mut rgb = vec![0; decoder.scaled_output_buffer_size(scale)?];
    decoder.decode_scaled_into(scale, &mut rgb).ok()?;
    // Packed RGB triples become the RGBA the bitmap wants.
    let mut rgba = Vec::with_capacity(width * height * 4);
    for pixel in rgb.chunks_exact(3) {
        rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
    }
    let orientation = decoder
        .exif()
        .and_then(|exif| image::metadata::Orientation::from_exif_chunk(exif))
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    Some(super::upright(
        Decoded {
            width: width as u32,
            height: height as u32,
            rgba,
        },
        orientation,
    ))
}

#[cfg(test)]
mod tests;
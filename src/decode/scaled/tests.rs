//! Scaled-draft tests: the gate, the content sniff, and the reduced decode.

use super::*;
use std::path::Path;

/// A solid JPEG.
fn solid_jpeg(path: &Path, width: u32, height: u32) {
    let image = image::RgbImage::from_pixel(width, height, image::Rgb([40, 90, 160]));
    image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(path).unwrap())
        .encode_image(&image)
        .unwrap();
}

#[test]
fn the_draft_gate_catches_only_huge_images() {
    assert!(!is_worth_drafting(8191, 8192), "one pixel under is not drafted");
    assert!(is_worth_drafting(8192, 8192), "exactly the threshold is drafted");
    assert!(is_worth_drafting(31286, 11000), "a panorama is drafted");
}

#[test]
fn a_small_jpeg_is_not_drafted() {
    let path = crate::test_path("scaled-small.jpg");
    solid_jpeg(&path, 512, 256);
    assert!(draft(&path).is_none(), "a small JPEG goes to the full decode");
    std::fs::remove_file(&path).ok();
}

#[test]
fn a_huge_non_jpeg_is_not_drafted() {
    let path = crate::test_path("scaled-huge.png");
    image::RgbaImage::from_pixel(8192, 8192, image::Rgba([40, 90, 160, 255]))
        .save(&path)
        .unwrap();
    assert!(draft(&path).is_none(), "the content sniff rejects the PNG");
    std::fs::remove_file(&path).ok();
}

#[test]
fn a_draft_follows_the_exif_orientation() {
    let path = crate::test_path("scaled-exif.jpg");
    solid_jpeg(&path, 512, 256);
    // Splice an APP1 carrying orientation 6 (rotate 90°) into the encoded JPEG.
    let mut jpeg = std::fs::read(&path).unwrap();
    let exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let length = ((exif.len() + 2) as u16).to_be_bytes();
    jpeg.splice(
        2..2,
        [0xff, 0xe1, length[0], length[1]]
            .into_iter()
            .chain(exif.iter().copied()),
    );
    std::fs::write(&path, jpeg).unwrap();

    let bytes = std::fs::read(&path).unwrap();
    let mut decoder = decoder_for(&bytes);
    decoder.decode_headers().unwrap();
    let image = draft_decoder(&mut decoder).unwrap();
    // The draft is at an eighth of each side — 64x32 — and orientation 6 swaps it.
    assert_eq!((image.width, image.height), (32, 64), "orientation 6 swaps");
    std::fs::remove_file(&path).ok();
}
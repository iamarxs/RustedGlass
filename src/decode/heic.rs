//! HEIC/HEIF photos, decoded by the OS.
//!
//! HEIF is an ISO base-media container around HEVC (or AV1) samples, which the `image`
//! crate does not decode. Windows does, through the HEIF Image Extension (which rides the
//! HEVC decoder): WIC exposes it as `IWICImagingFactory`, so a photo becomes BGRA pixels
//! with no new dependency. A machine without the extension gets a clean error naming the
//! HRESULT instead of pixels. Frame 0 is the photo, later frames being thumbnails.
//!
//! WIC hands back the *coded* grid, top-down; the file's `irot`/`imir` item transform
//! surfaces as the `System.Photo.Orientation` policy value, applied here. Rows are top-down
//! (verified against the reference viewer: the HEIF extension writes top-down, unlike the
//! bottom-up DIB convention).

use super::budget;
use super::MAX_DIMENSION;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{GENERIC_READ, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapDecoder, IWICBitmapFrameDecode,
    IWICBitmapSource, IWICFormatConverter, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapPaletteType, WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::VT_UI2;

/// WIC needs COM up on the decoding thread. `S_OK` means this call brought it up and must
/// shut it down; `S_FALSE` (already up in the same mode) and `RPC_E_CHANGED_MODE` (the
/// thread is an STA, where WIC is happy too) both mean somebody else initialised it.
struct ComUp(bool);

impl ComUp {
    fn init() -> Result<Self, windows::core::Error> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK {
            Ok(Self(true))
        } else if hr == S_FALSE || hr == RPC_E_CHANGED_MODE {
            Ok(Self(false))
        } else {
            Err(hr.into())
        }
    }
}

impl Drop for ComUp {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

fn wic_error(path: &Path, what: &str, e: windows::core::Error) -> String {
    format!("{path:?}: {what} (HRESULT {:#010X})", e.code().0)
}

/// The decoded frame's orientation as a TIFF-style 1..=8 value. The HEIF decoder maps the
/// file's `irot`/`imir` item transform onto the `System.Photo.Orientation` policy value;
/// a file without a transform (or without a readable reader) reports nothing.
fn orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    let Ok(reader) = (unsafe { frame.GetMetadataQueryReader() }) else {
        return 1;
    };
    let name: Vec<u16> = "System.Photo.Orientation".encode_utf16().chain([0]).collect();
    let mut variant = PROPVARIANT::default();
    if unsafe { reader.GetMetadataByName(PCWSTR(name.as_ptr()), &mut variant) }.is_err() {
        return 1;
    }
    if unsafe { variant.Anonymous.Anonymous.vt } == VT_UI2 {
        unsafe { variant.Anonymous.Anonymous.Anonymous.uiVal }
    } else {
        1
    }
}

/// A TIFF orientation 1..=8 as the `image` crate's EXIF `Orientation`, the same mapping
/// `apply_orientation` uses on the JPEG path; WIC reports the item transform as this value
/// rather than as an `image::metadata::Orientation`.
fn orientation_enum(value: u16) -> image::metadata::Orientation {
    match value {
        2 => image::metadata::Orientation::FlipHorizontal,
        3 => image::metadata::Orientation::Rotate180,
        4 => image::metadata::Orientation::FlipVertical,
        5 => image::metadata::Orientation::Rotate90FlipH,
        6 => image::metadata::Orientation::Rotate90,
        7 => image::metadata::Orientation::Rotate270FlipH,
        8 => image::metadata::Orientation::Rotate270,
        _ => image::metadata::Orientation::NoTransforms,
    }
}

pub(super) fn load(path: &Path) -> Result<image::RgbaImage, String> {
    let _com = ComUp::init().map_err(|e| wic_error(path, "COM initialisation", e))?;

    let factory: IWICImagingFactory = unsafe {
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
    }
    .map_err(|e| wic_error(path, "the WIC imaging factory did not start", e))?;

    let wide = path.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let decoder: IWICBitmapDecoder = unsafe {
        factory.CreateDecoderFromFilename(
            PCWSTR(wide.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|e| {
        format!(
            "{path:?}: WIC cannot open the HEIF file (HRESULT {:#010X}); the HEIF Image \
             Extension may not be installed",
            e.code().0
        )
    })?;

    let frame_count =
        unsafe { decoder.GetFrameCount() }.map_err(|e| wic_error(path, "frame count", e))?;
    if frame_count == 0 {
        return Err(format!("{path:?}: the HEIF file has no frames"));
    }
    let frame = unsafe { decoder.GetFrame(0) }.map_err(|e| wic_error(path, "frame 0", e))?;
    let source: IWICBitmapSource = frame.cast().map_err(|e| wic_error(path, "frame cast", e))?;

    let (mut width, mut height) = (0, 0);
    unsafe { source.GetSize(&mut width, &mut height) }.map_err(|e| wic_error(path, "size", e))?;
    if width == 0
        || height == 0
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
    {
        return Err(format!("{path:?}: {width}x{height} is too large to display"));
    }
    let native = budget::buffer_bytes(width, height)
        .ok_or_else(|| format!("{path:?}: {width}x{height} overflows the buffer size"))?;
    budget::check(width, height, native).map_err(|e| format!("{path:?}: {e}"))?;

    let orientation = orientation(&frame);

    let converter: IWICFormatConverter =
        unsafe { factory.CreateFormatConverter() }.map_err(|e| wic_error(path, "converter", e))?;
    unsafe {
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            1.0,
            WICBitmapPaletteType(0), // FixedPalette; 32bppBGRA carries no palette
        )
    }
    .map_err(|e| wic_error(path, "BGRA conversion", e))?;

    let pixels: IWICBitmapSource = converter
        .cast()
        .map_err(|e| wic_error(path, "converter cast", e))?;
    let stride = (width * 4) as usize;
    let mut bgra = vec![0u8; stride * height as usize];
    let rect = WICRect {
        X: 0,
        Y: 0,
        Width: width as i32,
        Height: height as i32,
    };
    unsafe { pixels.CopyPixels(&rect, width * 4, &mut bgra) }
        .map_err(|e| wic_error(path, "pixel copy", e))?;

    // WIC hands back BGRA; the viewer wants RGB. Rows are already top-down.
    let mut rgba = vec![0u8; bgra.len()];
    for (row, src) in rgba.chunks_exact_mut(stride).zip(bgra.chunks_exact(stride)) {
        for (dst, px) in row.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            dst.copy_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    let img = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| format!("{path:?}: decoded buffer does not match its dimensions"))?;
    let mut dyn_image = image::DynamicImage::ImageRgba8(img);
    dyn_image.apply_orientation(orientation_enum(orientation));
    Ok(dyn_image.into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x2 image with a black pixel top-left and a white one top-right; every
    /// orientation value must land the black pixel where the TIFF table says.
    #[test]
    fn each_orientation_lands_the_pixels_where_tiff_says() {
        let source = image::RgbaImage::from_raw(
            2,
            2,
            vec![
                0, 0, 0, 255, 255, 255, 255, 255, // top row: black, white
                10, 10, 10, 255, 200, 200, 200, 255, // bottom row: dark, light
            ],
        )
        .unwrap();
        let at = |img: &image::RgbaImage, x: u32, y: u32| -> (u8, u8, u8) {
            let p = img.get_pixel(x, y).0;
            (p[0], p[1], p[2])
        };
        let apply = |value: u16| {
            let mut dyn_image = image::DynamicImage::ImageRgba8(source.clone());
            dyn_image.apply_orientation(orientation_enum(value));
            dyn_image.into_rgba8()
        };

        // 1: identity.
        let img = apply(1);
        assert_eq!((img.width(), img.height()), (2, 2));
        assert_eq!(at(&img, 0, 0), (0, 0, 0));
        assert_eq!(at(&img, 1, 0), (255, 255, 255));

        // 2: mirrored horizontally.
        let img = apply(2);
        assert_eq!(at(&img, 0, 0), (255, 255, 255));
        assert_eq!(at(&img, 1, 0), (0, 0, 0));

        // 3: turned a half turn.
        let img = apply(3);
        assert_eq!(at(&img, 1, 1), (0, 0, 0));
        assert_eq!(at(&img, 0, 1), (255, 255, 255));

        // 4: flipped vertically.
        let img = apply(4);
        assert_eq!(at(&img, 0, 1), (0, 0, 0));
        assert_eq!(at(&img, 1, 1), (255, 255, 255));

        // 5: quarter turn clockwise then mirrored.
        let img = apply(5);
        assert_eq!(at(&img, 0, 0), (0, 0, 0));
        assert_eq!(at(&img, 1, 0), (10, 10, 10));
        assert_eq!(at(&img, 0, 1), (255, 255, 255));
        assert_eq!(at(&img, 1, 1), (200, 200, 200));

        // 6: a quarter turn clockwise.
        let img = apply(6);
        assert_eq!(at(&img, 1, 0), (0, 0, 0));
        assert_eq!(at(&img, 0, 0), (10, 10, 10));
        assert_eq!(at(&img, 1, 1), (255, 255, 255));
        assert_eq!(at(&img, 0, 1), (200, 200, 200));

        // 7: three quarters clockwise then mirrored.
        let img = apply(7);
        assert_eq!(at(&img, 1, 1), (0, 0, 0));
        assert_eq!(at(&img, 0, 1), (10, 10, 10));
        assert_eq!(at(&img, 1, 0), (255, 255, 255));
        assert_eq!(at(&img, 0, 0), (200, 200, 200));

        // 8: three quarters clockwise.
        let img = apply(8);
        assert_eq!(at(&img, 0, 1), (0, 0, 0));
        assert_eq!(at(&img, 1, 1), (10, 10, 10));
        assert_eq!(at(&img, 0, 0), (255, 255, 255));
        assert_eq!(at(&img, 1, 0), (200, 200, 200));
    }
}


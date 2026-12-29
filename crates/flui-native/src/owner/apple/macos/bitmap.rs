//! An `NSImage` of pixels in memory: a cursor's, a drag's.

#![expect(
    unsafe_code,
    reason = "the pixels are written into the buffer AppKit allocated for them"
)]

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::{NSBitmapFormat, NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage};
use objc2_foundation::NSSize;

/// How the color of a pixel stands to its alpha.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Alpha {
    Straight,
    Premultiplied,
}

/// The image of `rgba`, eight bits a channel, `pixels` wide and high, shown over `points`.
///
/// The bitmap representation's initializer is the one step AppKit may refuse (`nullable` in
/// `NSBitmapImageRep.h`), and its buffer the one pointer it may leave null;
/// `-[NSImage initWithSize:]` is declared `nonnull`.
///
/// # Errors
///
/// What AppKit did not make.
pub(crate) fn image(
    rgba: &[u8],
    pixels: (u32, u32),
    points: NSSize,
    alpha: Alpha,
) -> Result<Retained<NSImage>, &'static str> {
    let integer = |count: u32| isize::try_from(count).map_err(|_| "size");
    let (width, height) = (integer(pixels.0)?, integer(pixels.1)?);
    let row = width.checked_mul(4).ok_or("size")?;
    if row
        .checked_mul(height)
        .and_then(|len| usize::try_from(len).ok())
        != Some(rgba.len())
    {
        return Err("size");
    }
    // SAFETY: the planes pointer is null, so the representation allocates its own buffer;
    // `NSDeviceRGBColorSpace` is an AppKit constant, read where AppKit is loaded.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width,
            height,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            match alpha {
                Alpha::Straight => NSBitmapFormat::AlphaNonpremultiplied,
                Alpha::Premultiplied => NSBitmapFormat::empty(),
            },
            row,
            32,
        )
    }
    .ok_or("bitmap")?;
    let data = rep.bitmapData();
    if data.is_null() {
        return Err("bitmap buffer");
    }
    // SAFETY: the representation allocated `row * height` bytes for the geometry it was given (one
    // plane, four 8-bit samples, `row` bytes a row), which is the length of `rgba`, checked above.
    // `rep` keeps the buffer alive across the copy.
    unsafe {
        std::ptr::copy_nonoverlapping(rgba.as_ptr(), data, rgba.len());
    }
    rep.setSize(points);
    let image = NSImage::initWithSize(NSImage::alloc(), points);
    image.addRepresentation(&rep);
    Ok(image)
}

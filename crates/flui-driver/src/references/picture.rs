//! A changed picture as it is seen: the part that differs, before, after and marked.
//!
//! Both files are untrusted: a test program wrote one, and anyone may have committed the other. How long
//! each is and the size it declares are held to a bound before a pixel of it is decoded.

use std::ops::RangeInclusive;

use flui_protocol::references::{PixelRect, ReferencePane, ReferencePicture, ReferenceView};

use crate::pixels::{DeviceRect, Image, MAX_PNG_FILE_BYTES, Tolerance, codec, metric};

/// The longest side of a picture that is shown: a 4096 by 4096 window.
pub(super) const MAX_SIDE: u32 = 4096;

/// How much of the picture around what differs is shown with it, on each side.
const MARGIN: u32 = 24;

/// The gap between two panes, before the image is made to fit.
const GAP: u32 = 8;

/// The colour between two panes: neither a light window's nor a dark one's.
const BETWEEN: [u8; 4] = [128, 128, 128, 255];

/// The pictures of one change.
#[derive(Debug)]
pub(super) struct Views {
    /// The part of the picture the panes show, all of it where there is nothing to compare.
    pub(super) region: DeviceRect,
    /// In the order they are read.
    pub(super) panes: Vec<(ReferenceView, Image)>,
    /// All of what the test drew, where the panes show a part of it.
    pub(super) whole: Option<Image>,
}

/// Whether the candidate named `file` is a picture: the hold gives it the reference's extension.
pub(super) fn is_one(file: &std::path::Path) -> bool {
    file.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
}

/// The pictures of a change from the PNG file `before`, where there is one, to `after`.
///
/// # Errors
///
/// Why they are not shown, with the numbers of the picture that is not decoded, or that it was given up.
pub(super) fn views(
    before: Option<&[u8]>,
    after: &[u8],
    is_given_up: &dyn Fn() -> bool,
) -> Result<Views, String> {
    // Both are asked for their size before either is decoded.
    if let Some(before) = before {
        ask_is_bounded("the reference", before)?;
    }
    ask_is_bounded("the new picture", after)?;
    let decoded = |which: &str, png| {
        if is_given_up() {
            return Err("nobody waits for the picture".to_owned());
        }
        codec::decode(png).map_err(|why| format!("{which} cannot be shown: {why}"))
    };
    let after = decoded("the new picture", after)?;
    let before = before
        .map(|before| decoded("the reference", before))
        .transpose()?;
    let all = DeviceRect::new(0, 0, after.width(), after.height());
    let is_of_one_size = before
        .as_ref()
        .is_some_and(|before| (before.width(), before.height()) == (all.width, all.height));
    let Some(before) = before else {
        return Ok(Views {
            region: all,
            panes: vec![(ReferenceView::After, after)],
            whole: None,
        });
    };
    if !is_of_one_size {
        return Ok(Views {
            region: all,
            panes: vec![
                (ReferenceView::Before, before),
                (ReferenceView::After, after),
            ],
            whole: None,
        });
    }
    let region = differing(&before, &after).unwrap_or(all);
    let not_shown = |error: crate::Error| format!("the picture cannot be shown: {error}");
    let old = before.crop(region).map_err(not_shown)?;
    let new = after.crop(region).map_err(not_shown)?;
    let difference = metric::compare(&old, &new, &Tolerance::exact())
        .map_err(not_shown)?
        .diff;
    Ok(Views {
        region,
        panes: vec![
            (ReferenceView::Before, old),
            (ReferenceView::After, new),
            (ReferenceView::Difference, difference),
        ],
        whole: (region != all).then_some(after),
    })
}

/// How many pixels [`views`] of the two would decode, by the sizes the files declare: none of what it
/// refuses.
pub(super) fn to_decode(before: Option<&[u8]>, after: &[u8]) -> u64 {
    let mut pixels = 0;
    for png in before.into_iter().chain([after]) {
        if ask_is_bounded("", png).is_err() {
            return 0;
        }
        let (width, height) = codec::declared_size(png).unwrap_or_default();
        pixels += u64::from(width) * u64::from(height);
    }
    pixels
}

/// Refuses the PNG file `png` where it is longer, or says it is larger, than what is shown.
fn ask_is_bounded(which: &str, png: &[u8]) -> Result<(), String> {
    if png.len() as u64 > MAX_PNG_FILE_BYTES {
        return Err(format!(
            "{which} is not shown: it is a file of {} bytes, and the most is {MAX_PNG_FILE_BYTES}",
            png.len()
        ));
    }
    let (width, height) =
        codec::declared_size(png).map_err(|why| format!("{which} cannot be shown: {why}"))?;
    if width.max(height) > MAX_SIDE {
        return Err(format!(
            "{which} is not shown: it is {width} x {height} pixels, and the most is {MAX_SIDE} a side"
        ));
    }
    Ok(())
}

/// The smallest part of two pictures of one size that holds every pixel they differ in, and a margin
/// around it; `None` where they differ in none.
fn differing(before: &Image, after: &Image) -> Option<DeviceRect> {
    let across = before.width() as usize * 4;
    let mut columns: Option<RangeInclusive<usize>> = None;
    let mut rows: Option<RangeInclusive<usize>> = None;
    let both = before
        .rgba()
        .chunks_exact(across)
        .zip(after.rgba().chunks_exact(across));
    for (y, (old, new)) in both.enumerate() {
        if old == new {
            continue;
        }
        let mut differ = (old.as_chunks::<4>().0.iter())
            .zip(new.as_chunks::<4>().0)
            .enumerate()
            .filter(|(_, (old, new))| old != new)
            .map(|(x, _)| x);
        let first = differ.next()?;
        let last = differ.next_back().unwrap_or(first);
        columns = Some(columns.map_or(first..=last, |columns| {
            first.min(*columns.start())..=last.max(*columns.end())
        }));
        rows = Some(rows.map_or(y..=y, |rows| *rows.start()..=y));
    }
    let around = |range: RangeInclusive<usize>, most: u32| {
        // Both are below a side of the image, which is a `u32`.
        let start = (*range.start() as u32).saturating_sub(MARGIN);
        let end = (*range.end() as u32 + 1).saturating_add(MARGIN).min(most);
        (start, end - start)
    };
    let (x, width) = around(columns?, before.width());
    let (y, height) = around(rows?, before.height());
    Some(DeviceRect::new(x, y, width, height))
}

impl Views {
    /// The panes in one PNG, beside or below one another, whichever shows them larger, and what it says
    /// of them. `fit` is the largest size of its proportions that an image of a size may be sent at.
    pub(super) fn composed(
        &self,
        fit: impl Fn(u32, u32) -> (u32, u32),
    ) -> crate::Result<(Vec<u8>, ReferencePicture)> {
        let sizes: Vec<_> = (self.panes.iter())
            .map(|(_, pane)| (pane.width(), pane.height()))
            .collect();
        let across = Arrangement::fitting(&sizes, true, &fit);
        let down = Arrangement::fitting(&sizes, false, &fit);
        let arranged = if across.scale >= down.scale {
            across
        } else {
            down
        };
        let mut canvas = Image::filled(arranged.width, arranged.height, BETWEEN)?;
        let mut panes = Vec::new();
        for ((shows, pane), at) in self.panes.iter().zip(&arranged.panes) {
            let shrunk = shrunk(pane, at.width, at.height)?;
            canvas.paste(&shrunk, at.x, at.y);
            panes.push(ReferencePane::new(*shows, *at));
        }
        let DeviceRect {
            x,
            y,
            width,
            height,
        } = self.region;
        let region = PixelRect::new(x, y, width, height);
        let png = codec::encode(&canvas)?;
        Ok((png, ReferencePicture::new(region, arranged.scale, panes)))
    }
}

/// `image` at `width` by `height`, neither larger than it is.
fn shrunk(image: &Image, width: u32, height: u32) -> crate::Result<Image> {
    if (width, height) == (image.width(), image.height()) {
        return Ok(image.clone());
    }
    image.shrunk(width, height)
}

/// `image` as a PNG file, its longer side at most `side`.
pub(super) fn png_within(image: &Image, side: u32) -> crate::Result<Vec<u8>> {
    let longer = image.width().max(image.height());
    let scale = (f64::from(side) / f64::from(longer)).min(1.0);
    let image = shrunk(
        image,
        scaled(image.width(), scale),
        scaled(image.height(), scale),
    )?;
    codec::encode(&image)
}

/// `length` at `scale`, a pixel at least; `scale` is at most 1.
fn scaled(length: u32, scale: f64) -> u32 {
    ((f64::from(length) * scale).floor() as u32).max(1)
}

/// Where the panes of an image go.
#[derive(Debug)]
struct Arrangement {
    scale: f64,
    width: u32,
    height: u32,
    panes: Vec<PixelRect>,
}

impl Arrangement {
    /// Panes of `sizes` at `scale`, beside one another where `is_across`.
    fn at(sizes: &[(u32, u32)], is_across: bool, scale: f64) -> Self {
        let gap = scaled(GAP, scale);
        let (mut width, mut height) = (0_u32, 0_u32);
        let mut panes = Vec::new();
        for &(wide, high) in sizes {
            let (wide, high) = (scaled(wide, scale), scaled(high, scale));
            let between = if panes.is_empty() { 0 } else { gap };
            // Three panes of `MAX_SIDE` and their gaps are far below a `u32`.
            if is_across {
                panes.push(PixelRect::new(width + between, 0, wide, high));
                width += between + wide;
                height = height.max(high);
            } else {
                panes.push(PixelRect::new(0, height + between, wide, high));
                height += between + high;
                width = width.max(wide);
            }
        }
        Self {
            scale,
            width,
            height,
            panes,
        }
    }

    /// The largest that `fit` sends as it is, at most the size the panes have.
    fn fitting(
        sizes: &[(u32, u32)],
        is_across: bool,
        fit: impl Fn(u32, u32) -> (u32, u32),
    ) -> Self {
        let mut scale = 1.0_f64;
        loop {
            let arranged = Self::at(sizes, is_across, scale);
            let (width, height) = fit(arranged.width, arranged.height);
            // Sides that are a pixel at least do not get smaller for ever, and are sent as they are.
            if (width, height) == (arranged.width, arranged.height) || scale < 1e-4 {
                return arranged;
            }
            let fits = f64::from(width) / f64::from(arranged.width);
            let fits = fits.min(f64::from(height) / f64::from(arranged.height));
            // What rounding adds is taken off by the next time round.
            scale *= fits.min(0.99);
        }
    }
}

#[cfg(test)]
mod tests;

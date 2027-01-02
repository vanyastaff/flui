//! What a window answers about itself: [`Screenshot`], the capture `window.screenshot` and
//! `window.rendered_screenshot` describe, [`Environment`], what `window.environment` says its
//! widgets are built in, and [`Windows`], the list `window.list` answers. The pixels never travel
//! inside a JSON line: a capture announces a [`BlobRef`], and the bytes follow as a frame of their
//! own ([`Frame::Payload`](crate::framing::Frame::Payload), ADR-0238 §2).

use std::fmt;

use crate::framing::BlobId;
use crate::geometry::LogicalRect;
use crate::tree::WindowId;

mod environment;

pub use environment::{Environment, MotionPolicy, TextSizing};

vocabulary! {
    /// Where a capture's pixels came from.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum CaptureSource {
        /// The working image of the last presented frame.
        Presented => "presented",
        /// The committed layer tree rendered again offscreen: the headless source, and the
        /// fallback when a surface cannot be copied.
        Rendered => "rendered",
        /// The OS's own screenshot of the window, through a lane.
        Os => "os",
    }
}

/// `window.screenshot` and `window.rendered_screenshot`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ScreenshotParams {
    /// The window.
    pub window: WindowId,
    /// Only this part of it, in the window's surface; the whole surface when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub region: Option<LogicalRect>,
}

impl ScreenshotParams {
    /// The whole of `window`.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self {
            window,
            region: None,
        }
    }
}

/// A binary payload that follows the result line.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BlobRef {
    /// The frame's number on this connection.
    pub id: BlobId,
    /// Its length.
    pub bytes: u64,
    /// Its media type, such as [`Screenshot::MEDIA`].
    pub media: String,
}

impl BlobRef {
    /// Blob `id` of `bytes` bytes of `media`.
    #[must_use]
    pub fn new(id: BlobId, bytes: u64, media: impl Into<String>) -> Self {
        Self {
            id,
            bytes,
            media: media.into(),
        }
    }
}

/// A capture's pixels: rows of 8-bit sRGB RGBA from the top, four bytes a pixel, with no padding.
/// They are never in the JSON: a connection sends them as they are, in the payload
/// [`Screenshot::blob`] announces.
#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub struct Pixels(Vec<u8>);

impl Pixels {
    /// The pixels in `rgba`.
    #[must_use]
    pub const fn rgba8(rgba: Vec<u8>) -> Self {
        Self(rgba)
    }

    /// The rows; empty in an answer whose payload was left behind.
    #[must_use]
    pub fn as_rgba8(&self) -> &[u8] {
        &self.0
    }

    /// The rows, given up.
    #[must_use]
    pub fn into_rgba8(self) -> Vec<u8> {
        self.0
    }
}

/// Pixels are named by how many bytes they are: a log line of them would be megabytes.
impl fmt::Debug for Pixels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pixels({} bytes)", self.0.len())
    }
}

/// What a screenshot answers; the pixels are the blob.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Screenshot {
    /// Where the pixels came from: `rendered` whenever they were not the presented texture.
    pub source: CaptureSource,
    /// Width in device pixels.
    pub width: u32,
    /// Height in device pixels.
    pub height: u32,
    /// Device pixels per logical pixel.
    pub scale: f64,
    /// The frame the pixels are of, when known.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub frame: Option<u64>,
    /// The region captured, when not the whole surface: the part of the one asked for that is
    /// inside the window.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub region: Option<LogicalRect>,
    /// The pixels as a connection sends them: [`Self::MEDIA`], in the payload behind the answer.
    pub blob: BlobRef,
    /// The pixels themselves, where the answer did not cross a wire or its reader put the payload
    /// back.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub pixels: Pixels,
}

impl Screenshot {
    /// The media type of the payload a connection sends: the rows of [`Pixels`], `width` times
    /// `height` times 4 bytes. An app sends no image format, since writing one is a client's to do:
    /// it would put an encoder into every app, and a client would decode what it wants to compare
    /// or scale.
    pub const MEDIA: &'static str = "image/x-rgba8";

    /// A screenshot of `width` by `height` device pixels at `scale` from
    /// `source`, whose `pixels` a connection announces as it sends them ([`Self::announced`]).
    #[must_use]
    pub fn new(source: CaptureSource, width: u32, height: u32, scale: f64, pixels: Pixels) -> Self {
        Self {
            source,
            width,
            height,
            scale,
            frame: None,
            region: None,
            // Payload 0 is one no connection has sent.
            blob: BlobRef::new(BlobId::new(0), 0, Self::MEDIA),
            pixels,
        }
    }

    /// Attaches the frame epoch the pixels came from.
    #[must_use]
    pub const fn frame(mut self, frame: Option<u64>) -> Self {
        self.frame = frame;
        self
    }

    /// The answer as a connection writes it, and the payload `id` it announces: the pixels, which
    /// the answer lets go of.
    #[must_use]
    pub fn announced(mut self, id: BlobId) -> (Self, Vec<u8>) {
        let Pixels(rows) = std::mem::take(&mut self.pixels);
        self.blob = BlobRef::new(id, rows.len() as u64, Self::MEDIA);
        (self, rows)
    }

    /// Attaches the captured logical region.
    #[must_use]
    pub const fn region(mut self, region: Option<LogicalRect>) -> Self {
        self.region = region;
        self
    }
}

/// What `window.list` answers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Windows {
    /// The app's windows with content, in the order they opened.
    pub windows: Vec<WindowId>,
    /// Whether the app has yet to show its first window, as one that has just started does. An app whose
    /// windows are closed has none and is not starting.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub starting: bool,
}

impl Windows {
    /// `windows` of an app that has shown one.
    #[must_use]
    pub fn new(windows: Vec<WindowId>) -> Self {
        Self {
            windows,
            starting: false,
        }
    }

    /// The answer of an app that has shown no window since it started.
    #[must_use]
    pub const fn starting() -> Self {
        Self {
            windows: Vec::new(),
            starting: true,
        }
    }
}

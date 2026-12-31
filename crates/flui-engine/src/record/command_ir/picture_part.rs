//! A part of a picture that shows in several places of the draw order.

use flui_foundation::geometry::Rect;

use super::GroupClip;

/// A picture of the frame that a [`FilterOp`](super::FilterOp) draws and later parts show again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PictureId(pub(crate) u32);

/// What a clip leaves of a picture drawn before it, over what is drawn so far. The picture is held until its
/// last part shows (`record::content_place`).
#[derive(Clone, Debug)]
pub(crate) struct PicturePart {
    pub(crate) of: PictureId,
    pub(crate) clip: Option<GroupClip>,
    /// The pixels the picture can show on.
    pub(crate) output: Rect<f64>,
    /// What the picture is drawn from ([`FilterOp::content_bounds`](super::FilterOp::content_bounds)).
    pub(crate) content: Rect<f64>,
}

//! `BackdropFilterLayer` — filters what is already painted behind it: frosted glass.

use std::{borrow::Cow, fmt, hash, sync::Arc};

use flui_foundation::geometry::Rect;
use flui_foundation::inspect::SharedObject;
use flui_painting::paint::{BlendMode, GlassLens, ImageFilter};

use super::LayerFilter;
use crate::track::{BlurTrack, LensTrack, TrackTime};

#[derive(Debug)]
struct BackdropGroupMarker;

/// Identity of backdrop filters that sample one shared backdrop.
///
/// Filters carrying the same key within one compositing surface read the
/// backdrop as it was when the first of them was reached, so overlapping
/// panes do not filter each other's output, and the backdrop is captured
/// once. The key is an identity, not a label: clones compare equal, two
/// separately created keys never do.
///
/// ```
/// use flui_layer::BackdropGroupKey;
///
/// let key = BackdropGroupKey::new();
/// assert_eq!(key, key.clone());
/// assert_ne!(key, BackdropGroupKey::new());
/// ```
#[derive(Clone)]
pub struct BackdropGroupKey(Arc<BackdropGroupMarker>);

impl BackdropGroupKey {
    /// Creates a new group identity.
    #[must_use]
    pub fn new() -> Self {
        Self(Arc::new(BackdropGroupMarker))
    }

    /// The group as a description names it: the same for clones of this key.
    pub(crate) fn shared(&self) -> SharedObject<'_> {
        SharedObject::arc("BackdropGroup", &self.0)
    }
}

impl Default for BackdropGroupKey {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for BackdropGroupKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BackdropGroupKey(..)")
    }
}

impl PartialEq for BackdropGroupKey {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for BackdropGroupKey {}

impl hash::Hash for BackdropGroupKey {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

/// Layer that applies an image filter to backdrop content
///
/// # Architecture
///
/// ```text
/// Backdrop Content → Capture Texture → Apply Filter → Render Child → Composite
/// ```
///
/// # Rendering Process
///
/// 1. Capture current framebuffer content in specified bounds
/// 2. Apply image filter (blur, color adjustments, etc.) via GPU
/// 3. Render filtered backdrop to framebuffer
/// 4. Render child content on top (if present)
/// 5. Composite with blend mode
///
/// # Example
///
/// ```rust
/// use flui_layer::BackdropFilterLayer;
/// use flui_foundation::geometry::Rect;
/// use flui_painting::paint::{BlendMode, FilterLength, ImageFilter};
///
/// // Create frosted glass effect
/// let frosted_glass = BackdropFilterLayer::new(
///     ImageFilter::blur(FilterLength::new(10.0)),
///     BlendMode::SrcOver,
///     Rect::from_xywh(0.0, 0.0, 400.0, 300.0),
/// );
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BackdropFilterLayer {
    /// Image filter to apply to backdrop
    filter: LayerFilter,

    /// Blend mode for compositing
    blend_mode: BlendMode,

    /// Bounds for backdrop capture (pre-computed for performance)
    bounds: Rect<f64>,

    /// The shared backdrop this filter samples, if it belongs to a group.
    group: Option<BackdropGroupKey>,

    /// How the box bends what it shows, if it is a pane of glass.
    lens: Option<LensTrack>,
}

impl BackdropFilterLayer {
    /// Filters what is already painted behind `bounds` with `filter`, still or moving,
    /// compositing with `blend_mode`.
    #[must_use]
    pub fn new(filter: impl Into<LayerFilter>, blend_mode: BlendMode, bounds: Rect<f64>) -> Self {
        Self {
            filter: filter.into(),
            blend_mode,
            bounds,
            group: None,
            lens: None,
        }
    }

    /// Samples the backdrop shared by `group` instead of the live one.
    #[must_use]
    pub fn with_group(mut self, group: Option<BackdropGroupKey>) -> Self {
        self.group = group;
        self
    }

    /// Shows the filtered backdrop through a pane of glass as large as the bounds, and only inside
    /// its corners, instead of all over them. It is drawn over what is there, whatever the blend mode. A lens that
    /// moves is a [`LensTrack`].
    #[must_use]
    pub fn with_lens(mut self, lens: Option<impl Into<LensTrack>>) -> Self {
        self.lens = lens.map(Into::into);
        self
    }

    /// The pane the filtered backdrop is seen through at `at`, if any, with every number stated.
    #[must_use]
    pub fn lens_at(&self, at: TrackTime) -> Option<GlassLens> {
        Some(self.lens.as_ref()?.mix_at(at).over(self.bounds))
    }

    /// The motion of the pane the filtered backdrop is seen through, a still one for a lens that does
    /// not move.
    #[must_use]
    pub const fn lens(&self) -> Option<&LensTrack> {
        self.lens.as_ref()
    }

    /// The shared backdrop group this filter samples, if any.
    #[must_use]
    pub fn group(&self) -> Option<&BackdropGroupKey> {
        self.group.as_ref()
    }

    /// The filter applied to the backdrop, for one that moves the
    /// [strongest](LayerFilter::widest) of its motion.
    #[must_use]
    pub fn filter(&self) -> &ImageFilter {
        self.filter.widest()
    }

    /// The filter applied to the backdrop at `at` ([`LayerFilter::at`]).
    #[must_use]
    pub fn filter_at(&self, at: TrackTime) -> Cow<'_, ImageFilter> {
        self.filter.at(at)
    }

    /// The track the filter follows, `None` for one that does not move.
    #[must_use]
    pub const fn track(&self) -> Option<&BlurTrack> {
        self.filter.track()
    }

    /// The first time from which the filter and the lens rest, `None` where neither moves.
    #[must_use]
    pub fn settles_at(&self) -> Option<TrackTime> {
        let lens = self.lens.as_ref().filter(|lens| !lens.is_still());
        let lens = lens.map(LensTrack::settles_at);
        lens.max(self.track().map(BlurTrack::settles_at))
    }

    /// Whether it shows otherwise at `to` than at `from`.
    #[must_use]
    pub fn moves_between(&self, from: TrackTime, to: TrackTime) -> bool {
        (self.lens.as_ref()).is_some_and(|lens| lens.moves_between(from, to))
            || self.filter_at(from) != self.filter_at(to)
    }

    /// How the filtered backdrop composites.
    #[must_use]
    pub fn blend_mode(&self) -> BlendMode {
        self.blend_mode
    }

    /// The rectangle of backdrop captured and filtered.
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        self.bounds
    }
}

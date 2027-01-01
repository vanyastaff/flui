//! [`EffectLayer`]: a layer a retained scene's content may open, which is every
//! layer but a picture. [`EffectReach`]: what it does with the ink inside it.

use flui_foundation::geometry::Offset;
use flui_painting::paint::{ImageFilter, LocalReach};

use super::{
    AnnotatedRegionLayer, BackdropFilterLayer, ClipPathLayer, ClipRRectLayer, ClipRectLayer,
    ClipSuperellipseLayer, ColorFilterLayer, CrossingLayer, FollowerLayer, ImageFilterLayer, Layer,
    LeaderLayer, MeshMotionLayer, MeshSurfaceLayer, OffsetLayer, OpacityLayer, OverPopupsLayer,
    PictureLayer, PictureMotionLayer, PopupLayer, ShaderMaskLayer, TransformLayer,
};

/// A container layer: the clip, transform, filter, link or annotation a
/// boundary's content applies to the entries under it
/// ([`ContentBuilder::push_effect`](crate::ContentBuilder::push_effect)).
///
/// It holds any [`Layer`] but a [`Picture`](Layer::Picture): what a content
/// draws is a [`Chunk`](crate::Chunk) of recorded commands, so an effect that
/// drew would be a second way to draw that every reader of the stream would
/// have to answer.
///
/// ```rust
/// use flui_layer::{EffectLayer, Layer, OpacityLayer, PictureLayer};
///
/// let opacity = EffectLayer::from(OpacityLayer::new(0.5));
/// assert_eq!(opacity.as_layer().kind_name(), "Opacity");
///
/// let picture = Layer::from(PictureLayer::default());
/// assert!(EffectLayer::try_from(picture).is_err());
/// ```
#[derive(Debug, Clone)]
pub struct EffectLayer(Layer);

const _: () = assert!(std::mem::size_of::<EffectLayer>() <= 64);

impl EffectLayer {
    /// The layer it opens.
    #[must_use]
    pub fn as_layer(&self) -> &Layer {
        &self.0
    }

    /// The layer it opens, by value.
    #[must_use]
    pub fn into_layer(self) -> Layer {
        self.0
    }
}

/// What an effect layer does with the ink drawn inside it, whatever the clips and the maps around
/// it are (ADR-0447 §6).
///
/// It is the coarse form of the links a scene builds for the layer. A walk that has not placed a
/// layer in a scene reads it to tell whether a clip that hides a node's ink also hides what the
/// node's effects show of it. The classes widen in the order they are declared.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a walk that met a class it does not know would leave out ink that shows"
)]
pub enum EffectReach {
    /// Shows it where it is.
    Ink,
    /// Shows it within this reach of the box around it, and any of it may tell in any pixel
    /// there.
    Near(LocalReach),
    /// Shows it where this class does not bound: where a map puts it, over the device box around
    /// it, or across all its clips show.
    Moved,
    /// Changes every pixel the clips above it allow, with or without ink.
    Everywhere,
}

impl Layer {
    /// What this layer does with the ink drawn inside it.
    ///
    /// ```
    /// use flui_layer::{EffectReach, ImageFilterLayer, Layer, OpacityLayer};
    /// use flui_painting::paint::{FilterLength, ImageFilter};
    ///
    /// let blur = ImageFilter::blur(FilterLength::new(4.0));
    /// let reach = blur.local_reach().expect("a blur with decal edges has a bound");
    /// let blurred = Layer::from(ImageFilterLayer::new(blur));
    /// assert_eq!(blurred.effect_reach(), EffectReach::Near(reach));
    /// assert_eq!(Layer::from(OpacityLayer::new(0.5)).effect_reach(), EffectReach::Ink);
    /// ```
    #[must_use]
    pub fn effect_reach(&self) -> EffectReach {
        let reach = match self {
            Self::Picture(_)
            | Self::ClipRect(_)
            | Self::ClipRRect(_)
            | Self::ClipPath(_)
            | Self::ClipSuperellipse(_)
            | Self::Crossing(_)
            | Self::MeshMotion(_)
            | Self::PictureMotion(_)
            | Self::Offset(_)
            | Self::Leader(_)
            | Self::AnnotatedRegion(_) => EffectReach::Ink,
            // A popup shows its ink on another surface, outside every clip here, and what goes over
            // popups shows there too.
            Self::Transform(_) | Self::Follower(_) | Self::Popup(_) | Self::OverPopups(_) => {
                EffectReach::Moved
            }
            Self::Opacity(opacity) => {
                if opacity.composite().reaches_past_its_content() {
                    EffectReach::Everywhere
                } else {
                    EffectReach::Ink
                }
            }
            Self::ColorFilter(filter) => {
                if filter.color_filter().modifies_transparent_black() {
                    EffectReach::Everywhere
                } else {
                    EffectReach::Ink
                }
            }
            Self::ImageFilter(filter) => EffectReach::of_filter(filter.filter()),
            Self::ShaderMask(_) | Self::BackdropFilter(_) | Self::MeshSurface(_) => {
                EffectReach::Everywhere
            }
        };
        match reach {
            EffectReach::Ink | EffectReach::Near(_) if self.local_translation() != Offset::ZERO => {
                EffectReach::Moved
            }
            _ => reach,
        }
    }
}

impl EffectReach {
    fn of_filter(filter: &ImageFilter) -> Self {
        if filter.modifies_transparent_black() {
            return Self::Everywhere;
        }
        if places_its_input(filter) {
            return Self::Moved;
        }
        match filter.local_reach() {
            // Every stage draws each pixel from the one at its place.
            Some(reach) if reach.pixels() == 0.0 => Self::Ink,
            Some(reach) => Self::Near(reach),
            None => Self::Moved,
        }
    }
}

/// Whether a stage of `filter` draws its input somewhere else, or over all of the device box around
/// it.
fn places_its_input(filter: &ImageFilter) -> bool {
    match filter {
        ImageFilter::Transform { .. } | ImageFilter::Program { .. } => true,
        ImageFilter::Compose(stages) => stages.iter().any(places_its_input),
        ImageFilter::Blur { .. }
        | ImageFilter::Dilate { .. }
        | ImageFilter::Erode { .. }
        | ImageFilter::Matrix(_)
        | ImageFilter::ColorAdjust(_)
        | ImageFilter::ColorLut(_) => false,
    }
}

impl From<EffectLayer> for Layer {
    fn from(effect: EffectLayer) -> Self {
        effect.0
    }
}

/// A picture is no effect: the error hands it back.
impl TryFrom<Layer> for EffectLayer {
    type Error = PictureLayer;

    fn try_from(layer: Layer) -> Result<Self, Self::Error> {
        match layer {
            Layer::Picture(picture) => Err(picture),
            Layer::ClipRect(_)
            | Layer::ClipRRect(_)
            | Layer::ClipPath(_)
            | Layer::ClipSuperellipse(_)
            | Layer::Offset(_)
            | Layer::Transform(_)
            | Layer::Opacity(_)
            | Layer::ColorFilter(_)
            | Layer::Crossing(_)
            | Layer::MeshMotion(_)
            | Layer::PictureMotion(_)
            | Layer::ImageFilter(_)
            | Layer::ShaderMask(_)
            | Layer::BackdropFilter(_)
            | Layer::Leader(_)
            | Layer::Follower(_)
            | Layer::AnnotatedRegion(_)
            | Layer::MeshSurface(_)
            | Layer::Popup(_)
            | Layer::OverPopups(_) => Ok(Self(layer)),
        }
    }
}

macro_rules! effect_from_impls {
    ($($ty:ty),* $(,)?) => {
        $(
            impl From<$ty> for EffectLayer {
                fn from(layer: $ty) -> Self {
                    Self(Layer::from(layer))
                }
            }
        )*
    };
}

effect_from_impls!(
    ClipRectLayer,
    ClipRRectLayer,
    ClipPathLayer,
    ClipSuperellipseLayer,
    OffsetLayer,
    TransformLayer,
    OpacityLayer,
    ColorFilterLayer,
    CrossingLayer,
    MeshMotionLayer,
    PictureMotionLayer,
    ImageFilterLayer,
    ShaderMaskLayer,
    BackdropFilterLayer,
    LeaderLayer,
    FollowerLayer,
    AnnotatedRegionLayer,
    MeshSurfaceLayer,
    PopupLayer,
    OverPopupsLayer,
);

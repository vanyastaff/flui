//! What a node's own effects do with the reach of its ink (ADR-0447 §6).
//!
//! A composited-layer update replaces these effects without a paint, so the walk reads of them
//! what no such update changes: the class of the widest, and the step of a filter's reach. A
//! patch that would change either is refused, and the boundary is painted.

use flui_layer::{EffectLayer, EffectReach};
use flui_painting::paint::ReachStep;

use super::reach::Cull;

/// What a node's own effects do with the ink inside them, the widest class of theirs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum OwnReach {
    /// They show it where it is.
    Ink,
    /// They show it at most this far from the box around it.
    Near(ReachStep),
    /// They show it anywhere.
    Moved,
    /// They change all their clips show, with or without ink.
    Everywhere,
}

impl OwnReach {
    /// Of the layers a node's own effects are drawn as.
    pub(super) fn of(layers: &[EffectLayer]) -> Self {
        layers.iter().fold(Self::Ink, |widest, layer| {
            widest.widened(match layer.as_layer().effect_reach() {
                EffectReach::Ink => Self::Ink,
                EffectReach::Near(reach) => Self::Near(reach.step()),
                EffectReach::Moved => Self::Moved,
                EffectReach::Everywhere => Self::Everywhere,
            })
        })
    }

    fn widened(self, other: Self) -> Self {
        match (self, other) {
            (Self::Everywhere, _) | (_, Self::Everywhere) => Self::Everywhere,
            // A step bounds one filter, and a node states no more than one.
            (Self::Moved | Self::Near(_), Self::Moved | Self::Near(_)) => Self::Moved,
            (Self::Ink, reach) | (reach, Self::Ink) => reach,
        }
    }

    /// What stays visible inside the effects, of what `outside` left: ink a clip hides may show
    /// inside it once an effect moves or spreads it.
    pub(super) fn inside(self, outside: Cull) -> Cull {
        match self {
            Self::Ink => outside,
            Self::Near(_) | Self::Moved | Self::Everywhere => outside.under_transform(),
        }
    }
}

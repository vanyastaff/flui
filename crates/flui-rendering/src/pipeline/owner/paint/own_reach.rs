//! What a node's own effects do with the reach of its ink (ADR-0447 §6).
//!
//! A composited-layer update replaces these effects without a paint, so the walk reads of them
//! what no such update changes: the class of the widest, and the step of a filter's reach. A
//! patch that would change either is refused, and the boundary is painted.

use flui_layer::{Effect, EffectReach, Layer};
use flui_painting::paint::ReachStep;

use super::reach::{Cull, Edge};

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
    pub(super) fn of(layers: &[Effect]) -> Self {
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
}

/// The part of a node's own effects its walk reads.
#[derive(Clone, Copy, Debug)]
pub(super) struct OwnEffects {
    pub(super) reach: OwnReach,
    /// Whether a transform is among them: no paint below it knows how wide a device pixel is
    /// there, since an update replaces the matrix without one.
    scales: bool,
}

impl OwnEffects {
    pub(super) const NONE: Self = Self {
        reach: OwnReach::Ink,
        scales: false,
    };

    /// Of the layers a node's own effects are drawn as.
    pub(super) fn of(layers: &[Effect]) -> Self {
        if layers.is_empty() {
            return Self::NONE;
        }
        Self {
            reach: OwnReach::of(layers),
            scales: layers
                .iter()
                .any(|layer| matches!(layer.as_layer(), Layer::Transform(_))),
        }
    }

    /// The clips and the edge inside the effects, of `cull` and `edge` around them: ink a clip
    /// hides may show inside it once an effect moves or spreads it.
    pub(super) fn inside(self, cull: Cull, edge: Edge) -> (Cull, Edge) {
        let cull = match self.reach {
            OwnReach::Ink => cull,
            OwnReach::Near(_) | OwnReach::Moved | OwnReach::Everywhere => cull.under_transform(),
        };
        (cull, if self.scales { Edge::UNMEASURED } else { edge })
    }
}

//! The serialized form of a path.

use flui_foundation::geometry::Offset;

use super::shape::ShapeHint;
use super::{Path, PathCommand};
use crate::paint::PathFillType;

/// The serialized form of a [`Path`]: its elements, fill type, the shape its constructor
/// made and how far that shape was moved since (zero when absent, as from a writer that
/// predates it).
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct PathRepr {
    commands: Vec<PathCommand>,
    fill_type: PathFillType,
    hint: ShapeHint,
    #[serde(default)]
    offset: Offset<f64>,
}

impl From<Path> for PathRepr {
    fn from(path: Path) -> Self {
        Self {
            commands: path.commands().collect::<Vec<PathCommand>>(),
            fill_type: path.fill_type,
            hint: path.hint,
            offset: path.offset,
        }
    }
}

/// Deserialization replays the elements through the public builders, so input no builder
/// could have produced (a contour that starts without a `MoveTo`, a `Close` with no open
/// contour) is normalized the way the builders normalize it instead of reaching kurbo's
/// `BezPath` invariants. A path the builders made replays to the same elements.
impl From<PathRepr> for Path {
    fn from(repr: PathRepr) -> Self {
        let mut path = Self::with_fill_type(repr.fill_type);
        for command in repr.commands {
            match command {
                PathCommand::MoveTo(p) => path.move_to(p),
                PathCommand::LineTo(p) => path.line_to(p),
                PathCommand::QuadraticTo(c, p) => path.quadratic_bezier_to(c, p),
                PathCommand::CubicTo(c1, c2, p) => path.cubic_to(c1, c2, p),
                PathCommand::Close => path.close(),
            }
        }
        // A hint may select a different renderer, so only retain it when its constructor,
        // moved by the offset the serialized path still had pending, reproduces the
        // submitted elements exactly. A path whose move was already applied to built curves
        // carries them rounded in other steps, and its hint is dropped: the geometry is kept.
        let hinted = match repr.hint {
            ShapeHint::None => None,
            ShapeHint::Rect(rect) => Some(Self::rectangle(rect)),
            ShapeHint::Oval(rect) => Some(Self::oval(rect)),
            ShapeHint::RRect(rrect) => Some(Self::from_rrect(rrect)),
            ShapeHint::RSuperellipse(rse) => Some(Self::from_rsuperellipse(rse)),
        };
        let hinted = hinted.map(|hinted| hinted.translate(repr.offset));
        if let Some(hinted) = hinted
            && path.geometry() == hinted.geometry()
        {
            path.hint = hinted.shape();
        }
        path
    }
}

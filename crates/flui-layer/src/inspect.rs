//! Each layer's own fields, as the retained scene's [`InspectTree`] reports an effect
//! (ADR-0242; the tree is `scene::inspect`).
//!
//! Its rect is the rectangle the layer defines in its own coordinates, for the variants that
//! define one. Every variant reports the parameters that change what it paints: a typed value
//! where the inspect model has one, and otherwise (a filter, shader, annotation, or a clip shape
//! that is not a rectangle) its `Debug` text. A clip layer also reports how it rasterises its
//! edge, and a picture a fingerprint of its commands next to their count, so a changed drawing
//! reads apart. A backdrop filter names its group as a [`SharedObject`] object, `BackdropGroup#1`,
//! numbered in the order the snapshot meets the groups, and an annotated region its payload the
//! same way next to the payload's `Debug` text.
//!
//! [`InspectTree`]: flui_foundation::inspect::InspectTree

use flui_foundation::geometry::Offset;
use flui_foundation::inspect::{DebugField, Fields, Inspect, Level, SharedObject, Unit, Value};

use crate::track::TrackTime;
use crate::{Layer, LeaderPart, MovingPicture};

impl Inspect for Layer {
    fn kind(&self) -> &'static str {
        self.kind_name()
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        match self {
            Layer::Offset(layer) => {
                out.field("offset", &layer.offset()).unit(Unit::LogicalPx);
            }
            Layer::Transform(layer) => {
                out.field("transform", &layer.transform());
            }
            Layer::Opacity(layer) => {
                out.field("alpha", &layer.alpha()).unit(Unit::Fraction);
                out.field("blend", &layer.composite().blend());
                out.field("isolated", &layer.composite().is_isolated());
                out.field("offset", &layer.offset()).unit(Unit::LogicalPx);
            }
            Layer::ClipRect(layer) => {
                out.field("clip_rect", &layer.clip_rect())
                    .unit(Unit::LogicalPx);
                out.field("clip_behavior", &layer.clip_behavior());
            }
            Layer::ClipRRect(layer) => {
                #[expect(deprecated, reason = "a rounded rectangle has no typed value")]
                out.value(
                    "clip_rrect",
                    Value::Debug(DebugField::new(&layer.clip_rrect())),
                );
                out.field("clip_behavior", &layer.clip_behavior());
            }
            Layer::ClipPath(layer) => {
                #[expect(deprecated, reason = "a path has no typed value")]
                out.value(
                    "clip_path",
                    Value::Debug(DebugField::new(layer.clip_path())),
                );
                out.field("clip_behavior", &layer.clip_behavior());
            }
            Layer::ClipSuperellipse(layer) => {
                #[expect(deprecated, reason = "a superellipse has no typed value")]
                out.value(
                    "clip_superellipse",
                    Value::Debug(DebugField::new(&layer.clip_superellipse())),
                );
                out.field("clip_behavior", &layer.clip_behavior());
            }
            Layer::Picture(layer) => {
                out.field("commands", &layer.picture().len());
                out.field("content", &layer.picture().fingerprint())
                    .level(Level::Detail);
            }
            Layer::ColorFilter(layer) => {
                #[expect(deprecated, reason = "ColorFilter is a composite with no typed value")]
                out.value(
                    "color_filter",
                    Value::Debug(DebugField::new(&layer.color_filter())),
                );
            }
            Layer::ImageFilter(layer) => {
                #[expect(deprecated, reason = "ImageFilter is a composite with no typed value")]
                out.value(
                    "filter",
                    Value::Debug(DebugField::new(&layer.filter_at(TrackTime::REST))),
                );
                out.field("offset", &layer.offset()).unit(Unit::LogicalPx);
            }
            Layer::ShaderMask(layer) => {
                #[expect(deprecated, reason = "a shader is a composite with no typed value")]
                out.value("shader", Value::Debug(DebugField::new(layer.shader())));
                out.field("blend_mode", &layer.blend_mode());
            }
            Layer::BackdropFilter(layer) => {
                #[expect(deprecated, reason = "ImageFilter is a composite with no typed value")]
                out.value(
                    "filter",
                    Value::Debug(DebugField::new(&layer.filter_at(TrackTime::REST))),
                );
                out.field("blend_mode", &layer.blend_mode());
                out.value(
                    "group",
                    layer
                        .group()
                        .map_or(Value::None, |key| Value::Shared(key.shared())),
                );
                if let Some(lens) = layer.lens_at(TrackTime::REST) {
                    #[expect(deprecated, reason = "a lens is a composite with no typed value")]
                    out.value("lens", Value::Debug(DebugField::new(&lens)));
                }
            }
            Layer::Leader(layer) => {
                out.field("link", &layer.link());
                out.field("offset", &layer.offset()).unit(Unit::LogicalPx);
                out.field("size", &layer.size()).unit(Unit::LogicalPx);
                if let Some(parts) = layer.parts() {
                    out.field("start", &parts.start.rect).unit(Unit::LogicalPx);
                    out.field("start_direction", &parts.start.direction);
                    out.field("end", &parts.end.rect).unit(Unit::LogicalPx);
                    out.field("end_direction", &parts.end.direction);
                }
            }
            Layer::Follower(layer) => {
                out.field("link", &layer.link());
                out.field("target_offset", &layer.target_offset())
                    .unit(Unit::LogicalPx);
                out.field("show_when_unlinked", &layer.show_when_unlinked());
                out.field("leader_part", &layer.leader_part())
                    .default(&LeaderPart::Whole);
                out.field("leader_anchor", &layer.leader_anchor())
                    .unit(Unit::Fraction);
                out.field("follower_anchor", &layer.follower_anchor())
                    .unit(Unit::Fraction);
                out.field("leader_clip", &layer.leader_clip());
                out.field("origin", &layer.origin())
                    .unit(Unit::LogicalPx)
                    .default(&Offset::ZERO);
                out.field("size", &layer.size()).unit(Unit::LogicalPx);
            }
            Layer::AnnotatedRegion(layer) => {
                // The payload is type-erased: it reports its `Debug` text, and which value it is
                // by a number that regions sharing one `Arc` share.
                let value = layer.value();
                #[expect(
                    deprecated,
                    reason = "the region payload is type-erased: only its `Debug` text is known"
                )]
                out.value("value", Value::Debug(DebugField::new(value)));
                out.value(
                    "instance",
                    Value::Shared(SharedObject::arc(value.type_name(), value.erased())),
                );
                out.field("sized_by_parent", &layer.is_sized_by_parent());
            }
            Layer::MeshSurface(layer) => {
                out.field("surface", &layer.id().get().get());
                out.field("bounds", &layer.bounds()).unit(Unit::LogicalPx);
                out.field("viewport", &layer.viewport())
                    .unit(Unit::LogicalPx);
                let [across, down] = layer.zoom();
                out.field("zoom_across", &across);
                out.field("zoom_down", &down);
            }
            Layer::MeshMotion(layer) => {
                let rest = layer.track().rest();
                out.field("columns", &rest.columns());
                out.field("rows", &rest.rows());
                out.field("moving", &!layer.track().is_still());
            }
            Layer::PictureMotion(layer) => match layer.picture() {
                MovingPicture::Decoration(moving) => {
                    out.field("rect", &moving.rect()).unit(Unit::LogicalPx);
                    out.field("moving", &!moving.track().is_still());
                }
                MovingPicture::Line { .. } => {
                    out.field("rect", &layer.reach()).unit(Unit::LogicalPx);
                    out.field("moving", &true);
                }
            },
            Layer::OverPopups(_) => {}
            Layer::Crossing(layer) => {
                if !layer.is_space() {
                    out.field("parts", &layer.parts().len());
                }
            }
            Layer::Popup(layer) => {
                out.field("popup", &layer.id().get());
                out.field("page", &layer.page()).unit(Unit::LogicalPx);
            }
        }
    }
}

//! `layout.explain` (ADR-0582): where an element of the last frame stands and by whose doing, as
//! `flui-rendering` reads it ([`PipelineOwner::standing`]), written for the protocol: a render
//! object as its name, its kind, the measures it is configured with and the line that made it.
//!
//! [`PipelineOwner::standing`]: flui_rendering::PipelineOwner::standing

use flui_foundation::RenderId;
use flui_foundation::inspect::{Level, OwnedValue, SnapshotQuery, snapshot};
use flui_protocol::layout::{
    ExplainParams, Gap, GapPart, LayoutPart, LayoutReading, RelativePlacement, Shift, Spacing,
};
use flui_protocol::method;
use flui_protocol::overlay::SourceLocation;
use flui_protocol::tree::{ElementRef, WindowId};
use flui_rendering::PipelineOwner;
use flui_rendering::standing;
use rustc_hash::FxHashMap;

use super::agent::{AgentError, IssuedHandles};
use super::agent_inspect::{handle_of, rect_to_wire};
use super::agent_lease::hold;
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::presentation::PresentationState;

impl Serve for method::LayoutExplain {
    type Hold = hold::Nothing;

    fn record(reading: &LayoutReading, issued: &mut IssuedHandles) {
        for spacing in [&reading.row, &reading.column].into_iter().flatten() {
            for gap in &spacing.gaps {
                for element in [gap.after, gap.before].into_iter().flatten() {
                    issued.record(element.element);
                }
            }
        }
    }

    fn serve(
        ctx: &mut ServeContext<'_, LayoutReading>,
        params: ExplainParams,
    ) -> Answer<LayoutReading> {
        // How a render object paints and describes itself is app code.
        ctx.if_panics.set(AgentError::InspectPanicked);
        let issued = [Some(params.element), params.to]
            .map(|element| element.is_some_and(|element| ctx.was_issued(element.element)));
        Answer::Now(explain(ctx.state, ctx.window, &params, issued))
    }
}

/// Where the last frame of `state`'s window shows what `params` name; `issued` says of each of the two
/// whether an answer reported it.
fn explain(
    state: &PresentationState,
    window: WindowId,
    params: &ExplainParams,
    issued: [bool; 2],
) -> Result<LayoutReading, AgentError> {
    if params.to.is_some_and(|to| to.window != window) {
        return Err(AgentError::InvalidArgument {
            reason: "`to` is an element of another window",
        });
    }
    let version = state
        .scene
        .current_version()
        .map_err(|_| AgentError::TreeBusy("drawing a frame"))?;
    state
        .pipeline()
        .try_with_layout(|pipeline| {
            let owner = pipeline.semantics_owner().ok_or(AgentError::NoTreeYet)?;
            let render_of = |element: ElementRef, issued| {
                let element = element.element;
                owner
                    .render_object_of(element)
                    .ok_or(AgentError::NodeNotFound { element, issued })
            };
            let of = render_of(params.element, issued[0])?;
            let to = params.to.map(|to| render_of(to, issued[1])).transpose()?;
            let standing = pipeline.standing(&version, of, to).map_err(|missing| {
                let element = match params.to {
                    Some(to) if missing != of => to,
                    _ => params.element,
                };
                AgentError::NotShown {
                    element: element.element,
                }
            })?;
            let mut writer = Writer {
                pipeline,
                window,
                parts: FxHashMap::default(),
            };
            let mut reading = LayoutReading::new(
                state.last_frame_number(),
                params.element,
                rect(standing.rect),
            );
            reading.placed = standing
                .placement
                .as_ref()
                .map(|relative_placement| writer.relative_placement(relative_placement));
            reading.row = standing.row.as_ref().map(|row| writer.spacing(row));
            reading.column = standing
                .column
                .as_ref()
                .map(|column| writer.spacing(column));
            Ok(reading)
        })
        .ok_or(AgentError::RenderTreeBusy)?
}

/// Writes the parts of one answer.
struct Writer<'a> {
    pipeline: &'a PipelineOwner,
    window: WindowId,
    /// The objects written so far: the padding of a list's row is named once for each gap.
    parts: FxHashMap<RenderId, LayoutPart>,
}

impl Writer<'_> {
    fn part(&mut self, id: RenderId) -> LayoutPart {
        let pipeline = self.pipeline;
        self.parts
            .entry(id)
            .or_insert_with(|| part_of(pipeline, id))
            .clone()
    }

    fn relative_placement(&mut self, placement: &standing::RelativePlacement) -> RelativePlacement {
        let mut wire = RelativePlacement::new(
            (self.part(placement.content), rect(placement.rect)),
            (self.part(placement.against), rect(placement.around)),
        );
        wire.insets.top = hundredths(placement.insets.top);
        wire.insets.right = hundredths(placement.insets.right);
        wire.insets.bottom = hundredths(placement.insets.bottom);
        wire.insets.left = hundredths(placement.insets.left);
        wire.right = hundredths(placement.off_centre.dx);
        wire.down = hundredths(placement.off_centre.dy);
        wire.shifts = largest(&placement.shifts, |shift| {
            shift.offset.dx.abs().max(shift.offset.dy.abs())
        })
        .map(|shift| {
            Shift::new(
                self.part(shift.by),
                hundredths(shift.offset.dx),
                hundredths(shift.offset.dy),
            )
        })
        .collect();
        wire.letters_below = placement.letters_below.map(hundredths);
        wire
    }

    fn spacing(&mut self, spacing: &standing::Spacing) -> Spacing {
        let gaps = spacing
            .gaps
            .iter()
            .zip(spacing.items.windows(2))
            .map(|(gap, sides)| {
                let parts = largest(&gap.parts, |part| part.size.abs())
                    .map(|part| GapPart::new(self.part(part.by), hundredths(part.size)))
                    .collect();
                let mut wire = Gap::new(hundredths(gap.size), parts);
                wire.after = self.element(sides[0]);
                wire.before = self.element(sides[1]);
                wire
            })
            .collect();
        Spacing::new(
            self.part(spacing.parent),
            gaps,
            u32::try_from(spacing.at).unwrap_or(u32::MAX),
            spacing.usual.map(hundredths),
        )
    }

    /// The element an agent reads that `render` contributes, or the nearest one above it.
    fn element(&self, render: Option<RenderId>) -> Option<ElementRef> {
        let element = flui_semantics::element_id_of(render?);
        let read = self.pipeline.semantics_owner()?.read_element_at(element)?;
        Some(ElementRef::new(self.window, read))
    }
}

/// The [`LayoutPart::MAX_TERMS`] largest of `terms` by `size`, in their order.
fn largest<T>(terms: &[T], size: impl Fn(&T) -> f64) -> impl Iterator<Item = &T> {
    let mut places: Vec<usize> = (0..terms.len()).collect();
    places.sort_by(|&a, &b| size(&terms[b]).total_cmp(&size(&terms[a])));
    places.truncate(LayoutPart::MAX_TERMS);
    places.sort_unstable();
    places.into_iter().map(|place| &terms[place])
}

/// The render object `id` as an answer names it.
pub(super) fn part_of(pipeline: &PipelineOwner, id: RenderId) -> LayoutPart {
    let node = pipeline.render_tree().get(id);
    let mut part = LayoutPart::new(
        handle_of(flui_foundation::inspect::Link::Render(id.name())),
        node.map_or("<gone>", |node| node.kind()),
    );
    part.made_at = node
        .and_then(|node| node.creation_site().location())
        .map(|at| SourceLocation::new(at.file().to_owned(), at.line(), at.column()));
    let query = SnapshotQuery {
        root: Some(id.into()),
        max_depth: Some(0),
        level: Level::Summary,
        ..SnapshotQuery::default()
    };
    if let Ok(described) = snapshot(&pipeline.inspect(), query) {
        for field in described.fields.iter().filter(|field| !field.is_default()) {
            let Some(value) = measure(&field.value) else {
                continue;
            };
            let set = format!("{}={value}", field.name);
            let after = if part.set.is_empty() { "" } else { " " };
            if part.set.len() + after.len() + set.len() > LayoutPart::MAX_SET {
                break;
            }
            part.set.push_str(after);
            part.set.push_str(&set);
        }
    }
    part
}

/// `value` as text where it is a measure or a choice, which is what puts a thing somewhere. A count is
/// neither: a caret's place in a field tells how long the password in it is. A text the
/// application shows is neither, and neither is what only a `Debug` impl describes.
fn measure(value: &OwnedValue) -> Option<String> {
    match value {
        OwnedValue::EdgeInsets(insets) => Some(insets_as_text(*insets)),
        OwnedValue::Bool(_)
        | OwnedValue::Float(_)
        | OwnedValue::Variant { .. }
        | OwnedValue::Size(_)
        | OwnedValue::Offset(_) => Some(value.to_string()),
        _ => None,
    }
}

/// `insets` by the names of their edges, those that keep nothing left out: `left 16 right 4`. Four bare
/// numbers leave a reader to guess their order.
fn insets_as_text(insets: flui_foundation::geometry::EdgeInsets) -> String {
    let edges = [
        ("left", insets.left),
        ("right", insets.right),
        ("top", insets.top),
        ("bottom", insets.bottom),
    ];
    let kept: Vec<String> = edges
        .iter()
        .filter(|(_, size)| *size != 0.0)
        .map(|(edge, size)| format!("{edge} {size}"))
        .collect();
    match &kept[..] {
        [] => "0".to_owned(),
        _ if edges.iter().all(|(_, size)| *size == insets.left) => insets.left.to_string(),
        _ => kept.join(" "),
    }
}

/// `rect` on the wire, to a hundredth of a pixel.
fn rect(rect: flui_foundation::geometry::Rect) -> flui_protocol::geometry::LogicalRect {
    let mut wire = rect_to_wire(rect);
    for edge in [&mut wire.x, &mut wire.y, &mut wire.width, &mut wire.height] {
        *edge = hundredths(*edge);
    }
    wire
}

/// `distance` to a hundredth of a pixel; the rest is the rounding of text widths. Never `-0`.
pub(super) fn hundredths(distance: f64) -> f64 {
    (distance * 100.0).round() / 100.0 + 0.0
}

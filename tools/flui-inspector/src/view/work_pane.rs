//! The time line of the window's work: what its owners did as nested bars on one axis of time,
//! and over them what the raster and the GPU did of each frame.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use flui::foundation::TextDirection;
use flui::geometry::{Offset, Point, Rect, Size};
use flui::interaction::{
    FocusNode, Key, KeyEvent, KeyEventResult, KeyState, NamedKey, PointerDispatch, PointerEvent,
    PointerEventExt, ScrollUnit, TapUpDetails,
};
use flui::painting::paint::Paint;
use flui::painting::typography::{TextOverflow, TextSpan, TextStyle};
use flui::painting::{CustomPaintContext, CustomPainter, TextConstraints, TextPainter};
use flui::prelude::*;
use flui::view::SignalError;
use flui::widgets::{DragSlot, Focus, FocusRing};
use flui_driver::protocol::timeline::WorkKind;
use flui_driver::time_line::Lane;

use super::Notice;
use super::timeline_pane::Inks;
use crate::desk::Desk;
use crate::work::{
    AXIS, LANES, Mark, OWNERS_TOP, ROW, Sheet, Shown, Take, row_of, short, told_time, top_of,
};

/// How much longer or shorter a pixel stands for after one notch of a wheel or one press of a
/// key.
const ZOOM: f64 = 1.25;

/// How far a touchpad scrolls for one notch of a wheel, in logical pixels.
const NOTCH: f64 = 53.0;

/// How far an arrow key moves the chart.
const STEP: f64 = 80.0;

/// The narrowest bar that has its name written on it.
const NAMED: f64 = 48.0;

/// The pane of the time line.
#[derive(Clone, PartialEq, StatefulView)]
pub(super) struct WorkPane {
    pub(super) desk: Desk,
}

pub(super) struct WorkPaneState {
    /// What a person chose to see; `None` follows the end of the time line.
    shown: Signal<Kept>,
    pointed: Signal<Option<Mark>>,
    chosen: Signal<Option<Mark>>,
    /// How wide the chart was laid out last, for a control that is no part of it.
    width: Rc<Cell<f64>>,
    /// Has the keys move the chart.
    focus: Rc<FocusNode>,
}

impl StatefulView for WorkPane {
    type State = WorkPaneState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> WorkPaneState {
        WorkPaneState {
            shown: ctx.signal(None),
            pointed: ctx.signal(None),
            chosen: ctx.signal(None),
            width: Rc::new(Cell::new(1000.0)),
            focus: FocusNode::with_debug_label("Time line"),
        }
    }
}

impl ViewState<WorkPane> for WorkPaneState {
    fn build(&self, view: &WorkPane, ctx: &dyn BuildContext) -> impl IntoView {
        let desk = &view.desk;
        let sheet = desk.sheet.get(ctx);
        let body: BoxedView = match sheet.filter(|sheet| sheet.span_us().is_some()) {
            Some(sheet) => Column::new((
                Expanded::new(self.chart(desk, &sheet, ctx)),
                Divider::new().height(1.0),
                self.told(&sheet, ctx),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .boxed(),
            None => Notice::new(
                "Record, and what the window's owners do appears here: every build, layout and \
                 paint, and the raster and the GPU's work of each frame.",
            )
            .boxed(),
        };
        Column::new((
            self.controls(desk, ctx),
            Divider::new().height(1.0),
            Expanded::new(body),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}

/// What a person chose to see of one recording: the times of another start anew. `None` follows
/// the end of the time line.
type Kept = Option<(Take, Shown)>;

/// What `kept` says to show of the recording `take`.
fn of_take(kept: Kept, take: Take) -> Option<Shown> {
    kept.filter(|(of, _)| *of == take).map(|(_, shown)| shown)
}

/// What the chart is told to show by a key or a control.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Move {
    Zoom(f64),
    By(f64, f64),
    Whole,
    Follow,
}

/// The chart's signals, as its callbacks hold them.
#[derive(Clone)]
struct Hands {
    desk: Desk,
    shown: Signal<Kept>,
    pointed: Signal<Option<Mark>>,
    chosen: Signal<Option<Mark>>,
    /// How wide the chart was laid out last.
    width: Rc<Cell<f64>>,
}

impl Hands {
    /// The sheet that is drawn and what of it is shown on a chart `width` wide.
    fn drawn(
        &self,
        ctx: &EventContext<'_>,
        width: f64,
    ) -> Result<Option<(Sheet, Shown)>, SignalError> {
        let Some(sheet) = self.desk.sheet.peek(ctx, Clone::clone)? else {
            return Ok(None);
        };
        let Some(span) = sheet.span_us() else {
            return Ok(None);
        };
        let shown = self.shown.peek(ctx, |kept| of_take(*kept, sheet.take))?;
        let shown = shown
            .or_else(|| sheet.followed(width))
            .unwrap_or_else(|| Shown::whole_of(span, width));
        Ok(Some((sheet, shown)))
    }

    /// Shows what `to` asks for on a chart `width` wide, around `x`.
    fn show(
        &self,
        ctx: &mut EventContext<'_>,
        to: Move,
        x: f64,
        width: f64,
    ) -> Result<(), SignalError> {
        let Some((sheet, shown)) = self.drawn(ctx, width)? else {
            return Ok(());
        };
        let next = match to {
            Move::Zoom(times) => Some(shown.zoomed(x, times)),
            Move::By(dx, dy) => Some(shown.moved(dx, dy, sheet.depth())),
            Move::Whole => sheet.span_us().map(|span| Shown::whole_of(span, width)),
            Move::Follow => None,
        };
        let kept = next.map(|next| (sheet.take, next));
        if self.shown.set_if_changed(ctx, kept)? {
            // What was under the pointer moved from under it; the next move of it points anew.
            self.pointed.set_if_changed(ctx, None)?;
        }
        Ok(())
    }

    /// Chooses the whole of the segment after the chosen one, or before it when not `on`, and
    /// shows that segment on a chart `width` wide.
    fn step(&self, ctx: &mut EventContext<'_>, on: bool, width: f64) -> Result<(), SignalError> {
        let Some(sheet) = self.desk.sheet.peek(ctx, Clone::clone)? else {
            return Ok(());
        };
        let chosen = self.chosen.peek(ctx, |chosen| *chosen)?;
        let Some(next) = sheet.frame_beside(chosen, on) else {
            return Ok(());
        };
        self.chosen.set(ctx, Some(next))?;
        if let Some(shown) = sheet.segment_shown(next, width) {
            self.shown.set(ctx, Some((sheet.take, shown)))?;
            // The line under the chart tells the frame that was gone to, not what the pointer
            // rested on before.
            self.pointed.set_if_changed(ctx, None)?;
        }
        Ok(())
    }

    /// The bar at `at` of a chart `width` wide.
    fn mark_at(
        &self,
        ctx: &EventContext<'_>,
        at: Offset,
        width: f64,
    ) -> Result<Option<Mark>, SignalError> {
        Ok(self
            .drawn(ctx, width)?
            .and_then(|(sheet, shown)| sheet.mark_at(&shown, at.dx, at.dy)))
    }
}

impl WorkPaneState {
    fn hands(&self, desk: &Desk) -> Hands {
        Hands {
            desk: desk.clone(),
            shown: self.shown,
            pointed: self.pointed,
            chosen: self.chosen,
            width: Rc::clone(&self.width),
        }
    }

    /// Whether the app records, and what of the time line is shown.
    fn controls(&self, desk: &Desk, ctx: &dyn BuildContext) -> Padding {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let records = desk.records.get(ctx);
        let sheet = desk.sheet.get(ctx);
        let kept = self.shown.get(ctx);
        let follows = sheet
            .as_ref()
            .is_none_or(|sheet| of_take(kept, sheet.take).is_none());
        let (state, color) = match (desk.no_sheet.get(ctx), &sheet) {
            (Some(why), _) => (why.to_string(), colors.error),
            (None, Some(sheet)) => {
                let events: usize = sheet
                    .segments
                    .iter()
                    .map(|segment| segment.bars.len())
                    .sum();
                let lost = match sheet.dropped {
                    0 => String::new(),
                    dropped => format!(", {dropped} entries were gone before they were read"),
                };
                let state = format!("{} segments, {events} events{lost}", sheet.segments.len());
                (state, colors.on_surface_variant)
            }
            (None, None) => (String::new(), colors.on_surface_variant),
        };
        let record = {
            let desk = desk.clone();
            FilterChip::new(Text::new("Record"))
                .identifier("record")
                .selected(records)
                .on_selected(move |ctx, records| desk.record(ctx, records))
        };
        let follow = {
            let hands = self.hands(desk);
            FilterChip::new(Text::new("Follow"))
                .identifier("follow-work")
                .selected(follows)
                .on_selected(move |ctx, follows| {
                    let to = if follows {
                        Move::Follow
                    } else {
                        Move::By(0.0, 0.0)
                    };
                    // What is followed is fitted to the chart's width, so holding it where it is
                    // takes the same width.
                    hands.show(ctx, to, 0.0, hands.width.get())
                })
        };
        Padding::symmetric(12.0, 6.0).child(
            Row::new((
                record,
                follow,
                Expanded::new(
                    Text::new(state)
                        .max_lines(1)
                        .overflow(TextOverflow::Ellipsis)
                        .style(TextStyle::new().with_font_size(13.0).with_color(color)),
                ),
            ))
            .spacing(8.0)
            .cross_axis_alignment(CrossAxisAlignment::Center),
        )
    }

    /// The chart, and what a pointer and the keys do to it.
    fn chart(&self, desk: &Desk, sheet: &Sheet, ctx: &dyn BuildContext) -> LayoutBuilder {
        // Read here and not as the chart is laid out: this pane is built again when one changes.
        let (shown, pointed, chosen) = (
            of_take(self.shown.get(ctx), sheet.take),
            self.pointed.get(ctx),
            self.chosen.get(ctx),
        );
        let focus = Rc::clone(&self.focus);
        let hands = self.hands(desk);
        let sheet = sheet.clone();
        LayoutBuilder::new(move |ctx, room| {
            let (width, height) = (room.max_width, room.max_height);
            hands.width.set(width);
            let inks = Inks::of(&Theme::of(ctx).color_scheme);
            let text = Theme::of(ctx).color_scheme.on_surface;
            let span = sheet.span_us().unwrap_or_default();
            let drawn = shown
                .or_else(|| sheet.followed(width))
                .unwrap_or_else(|| Shown::whole_of(span, width));
            let bars = Bars {
                sheet: sheet.clone(),
                shown: drawn,
                pointed,
                chosen,
                inks,
                text,
            };
            let value = chosen
                .and_then(|mark| sheet.told_of(mark))
                .map_or_else(String::new, |told| {
                    format!("{}, {}, {}", told.what, told_time(told.spent_us), told.of)
                });
            let painted = CustomPaint::new()
                .painter(bars)
                .size(Size::new(width, height));
            let keys = hands.clone();

            Semantics::new()
                .label("Time line")
                .identifier("work")
                .value(value)
                .child(
                    Focus::new(FocusRing::new(under_a_pointer(
                        &hands, &focus, width, painted,
                    )))
                    .focus_node(Rc::clone(&focus))
                    .on_key_event(move |ctx, event| press(&keys, ctx, event, width)),
                )
        })
    }

    /// What the chosen bar is, or the one under the pointer.
    fn told(&self, sheet: &Sheet, ctx: &dyn BuildContext) -> Padding {
        let colors = Theme::of(ctx).color_scheme;
        // A bar that was pointed at in a segment that is kept no longer hides nothing.
        let told_of = |mark: Option<Mark>| mark.and_then(|mark| sheet.told_of(mark));
        let told = told_of(self.pointed.get(ctx)).or_else(|| told_of(self.chosen.get(ctx)));
        let line = match told {
            Some(told) => {
                let at = told
                    .created_at
                    .map_or_else(String::new, |at| format!("  ·  {at}"));
                format!(
                    "{}  ·  {}  ·  {}{at}",
                    told.what,
                    told_time(told.spent_us),
                    told.of
                )
            }
            None => "Point at a bar to see what it is; a wheel zooms, a drag moves.".to_owned(),
        };
        Padding::symmetric(12.0, 6.0).child(
            Semantics::new().identifier("work-told").child(
                Text::new(line)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis)
                    .style(
                        TextStyle::new()
                            .with_font_size(13.0)
                            .with_color(colors.on_surface),
                    ),
            ),
        )
    }
}

/// `painted`, which is `width` wide, and what a pointer does to it.
fn under_a_pointer<D: IntoView>(
    hands: &Hands,
    focus: &Rc<FocusNode>,
    width: f64,
    painted: D,
) -> impl IntoView + use<D> {
    let hover = {
        let hands = hands.clone();
        move |ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
            let mark = match dispatch.local.position() {
                Some(at) => hands.mark_at(ctx, at, width)?,
                None => None,
            };
            hands.pointed.set_if_changed(ctx, mark).map(|_| ())
        }
    };
    let leave = {
        let hands = hands.clone();
        move |ctx: &mut EventContext<'_>, _, _| hands.pointed.set_if_changed(ctx, None).map(|_| ())
    };
    let wheel = {
        let hands = hands.clone();
        move |ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
            let PointerEvent::Scroll(scroll) = dispatch.local else {
                return Ok(());
            };
            // A notch of a wheel is a key's step; a touchpad sends many small distances, which
            // add up to the same over the same travel.
            let notches = match scroll.delta.unit() {
                ScrollUnit::Pixels => scroll.delta.y() / NOTCH,
                _ => scroll.delta.y(),
            };
            if notches == 0.0 || !notches.is_finite() {
                return Ok(());
            }
            let x = dispatch.local.position().map_or(width / 2.0, |at| at.dx);
            // Scrolling down shows more, as in a map.
            let times = ZOOM.powf(notches.clamp(-4.0, 4.0));
            hands.show(ctx, Move::Zoom(times), x, width)
        }
    };
    let pick = {
        let (hands, focus) = (hands.clone(), Rc::clone(focus));
        move |ctx: &mut EventContext<'_>, details: TapUpDetails| {
            let _ = focus.request_focus();
            let mark = hands.mark_at(ctx, details.local_position, width)?;
            hands.chosen.set_if_changed(ctx, mark).map(|_| ())
        }
    };
    let drag = {
        let hands = hands.clone();
        DragSlot::pan().on_update(move |ctx, details| {
            hands.show(
                ctx,
                Move::By(details.delta.dx, details.delta.dy),
                0.0,
                width,
            )
        })
    };
    MouseRegion::new().on_exit(leave).child(
        Listener::new()
            .on_pointer_hover(hover)
            .on_pointer_signal(wheel)
            .child(
                GestureDetector::new()
                    .on_tap_up(pick)
                    .drag(drag)
                    .child(painted),
            ),
    )
}

/// Moves the chart as a key asks.
fn press(
    hands: &Hands,
    ctx: &mut EventContext<'_>,
    event: &KeyEvent,
    width: f64,
) -> KeyEventResult {
    if !matches!(event.state, KeyState::Down(_)) || !event.modifiers.without_locks().is_empty() {
        return KeyEventResult::Ignored;
    }
    let to = match &event.key {
        Key::Named(NamedKey::ArrowLeft) => Move::By(STEP, 0.0),
        Key::Named(NamedKey::ArrowRight) => Move::By(-STEP, 0.0),
        Key::Named(NamedKey::ArrowUp) => Move::By(0.0, ROW),
        Key::Named(NamedKey::ArrowDown) => Move::By(0.0, -ROW),
        Key::Named(NamedKey::Home) => Move::Whole,
        Key::Named(NamedKey::End) => Move::Follow,
        Key::Named(key @ (NamedKey::PageDown | NamedKey::PageUp)) => {
            // Refused only once the pane has gone, and what it is of with it.
            let _ = hands.step(ctx, *key == NamedKey::PageDown, width);
            return KeyEventResult::Handled;
        }
        Key::Character(key) if matches!(key.as_str(), "+" | "=") => Move::Zoom(1.0 / ZOOM),
        Key::Character(key) if key.as_str() == "-" => Move::Zoom(ZOOM),
        _ => return KeyEventResult::Ignored,
    };
    // Refused only once the pane has gone, and what it is of with it.
    let _ = hands.show(ctx, to, width / 2.0, width);
    KeyEventResult::Handled
}

/// Draws the time line.
#[derive(Debug, PartialEq)]
struct Bars {
    sheet: Sheet,
    shown: Shown,
    pointed: Option<Mark>,
    chosen: Option<Mark>,
    inks: Inks,
    /// What names are written in.
    text: Color,
}

impl CustomPainter for Bars {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let shown = &self.shown;
        let (from, to) = (shown.us_at(0.0), shown.us_at(size.width));
        let segments = self.sheet.between(from, to);
        let rows = ((size.height - OWNERS_TOP) / ROW).ceil().max(0.0) as usize + 1;
        let first_row = (shown.top / ROW) as usize;

        // A row or a mark that is moved past the chart's edge is not drawn over what is beside it.
        ctx.canvas().save();
        ctx.canvas()
            .clip_rect(Rect::from_ltwh(0.0, 0.0, size.width, size.height));

        // The owners' rows, under the lanes that stay.
        ctx.canvas().save();
        ctx.canvas().clip_rect(Rect::from_ltwh(
            0.0,
            OWNERS_TOP,
            size.width,
            (size.height - OWNERS_TOP).max(0.0),
        ));
        // Where the last bar of each row ended: one that would be drawn into the same pixel adds
        // nothing a person could see, and a time line has a quarter of a million of them.
        let mut ended = vec![f64::NEG_INFINITY; rows];
        let mut names = Vec::new();
        for segment in segments {
            for bar in &segment.bars {
                let row = row_of(bar);
                let Some(place) = row.checked_sub(first_row).filter(|&place| place < rows) else {
                    continue;
                };
                let left = shown.x_of(bar.began_us as f64);
                let right = shown.x_of(bar.ended_us()).max(left + 1.0);
                if right < 0.0 || left > size.width || right <= ended[place] + 0.5 {
                    continue;
                }
                ended[place] = right;
                let at = Rect::from_ltrb(
                    left,
                    top_of(row, shown) + 1.0,
                    right,
                    top_of(row, shown) + ROW,
                );
                ctx.canvas()
                    .draw_rect(at, &Paint::fill(self.ink_of(bar.kind)));
                if right - left >= NAMED {
                    names.push((at, short(self.sheet.name_of(bar.subject))));
                }
            }
        }
        for (at, name) in names {
            self.write(ctx, &name, at, size.width);
        }
        ctx.canvas().restore();

        for (place, &lane) in LANES.iter().enumerate() {
            let top = AXIS + place as f64 * ROW;
            let ink = match lane {
                Lane::Raster => self.inks.raster,
                Lane::Gpu => self.inks.gpu,
                _ => self.inks.rest,
            };
            let mut ended = f64::NEG_INFINITY;
            for step in segments.iter().flat_map(|segment| &segment.steps) {
                if step.lane != lane {
                    continue;
                }
                let left = shown.x_of(step.began_us as f64);
                let right = shown
                    .x_of((step.began_us + step.spent_us) as f64)
                    .max(left + 1.0);
                if right < 0.0 || left > size.width || right <= ended + 0.5 {
                    continue;
                }
                ended = right;
                let at = Rect::from_ltrb(left, top + 1.0, right, top + ROW);
                ctx.canvas().draw_rect(at, &Paint::fill(ink));
                if right - left >= NAMED {
                    self.write(ctx, &step.name, at, size.width);
                }
            }
        }

        // What the rows over the owners' are, where nothing is drawn in them, and how long the
        // whole chart stands for.
        for (place, &lane) in LANES.iter().enumerate() {
            let name = match lane {
                Lane::Raster => "raster",
                Lane::Gpu => "GPU",
                _ => continue,
            };
            let top = AXIS + place as f64 * ROW;
            let at = Rect::from_ltrb(size.width - 56.0, top, size.width, top + ROW);
            self.write_faint(ctx, name, at, size.width);
        }
        let across = told_time(size.width * shown.us_per_px);
        let at = Rect::from_ltrb(size.width - 96.0, 0.0, size.width, AXIS);
        self.write_faint(ctx, &format!("{across} across"), at, size.width);

        // Where each segment began, and the number of its frame.
        let line = Paint::stroke(self.inks.line.with_opacity(0.4), 1.0);
        let mut named_until = f64::NEG_INFINITY;
        for segment in segments {
            let Some(began) = segment.bars.iter().map(|bar| bar.began_us).min() else {
                continue;
            };
            let x = shown.x_of(began as f64);
            if x < 0.0 || x > size.width {
                continue;
            }
            ctx.canvas()
                .draw_line(Point::new(x, 0.0), Point::new(x, AXIS), &line);
            if let Some(frame) = segment.frame
                && x >= named_until
            {
                let at = Rect::from_ltrb(x, 0.0, x + 64.0, AXIS);
                self.write(ctx, &format!("frame {frame}"), at, size.width);
                named_until = x + 72.0;
            }
        }

        for (mark, ink) in [(self.chosen, self.inks.late), (self.pointed, self.text)] {
            if let Some(at) = mark.and_then(|mark| self.place_of(mark)) {
                ctx.canvas().draw_rect(at, &Paint::stroke(ink, 1.5));
            }
        }
        ctx.canvas().restore();
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

impl Bars {
    const fn ink_of(&self, kind: WorkKind) -> Color {
        match kind {
            WorkKind::Build => self.inks.build,
            WorkKind::Layout => self.inks.layout,
            WorkKind::Paint => self.inks.paint,
            _ => self.inks.rest,
        }
    }

    /// Where `mark` is drawn; `None` once its segment is kept no longer.
    fn place_of(&self, mark: Mark) -> Option<Rect> {
        let (began, spent) = self.sheet.span_of(mark)?;
        let top = if let Some(lane) = mark.lane {
            AXIS + LANES.iter().position(|&one| one == lane)? as f64 * ROW
        } else {
            // A row that is moved under the lanes is covered by them.
            Some(top_of(self.sheet.row_of_mark(mark)?, &self.shown))
                .filter(|&top| top >= OWNERS_TOP)?
        };
        let left = self.shown.x_of(began);
        let right = self.shown.x_of(began + spent).max(left + 1.0);
        Some(Rect::from_ltrb(left, top + 1.0, right, top + ROW))
    }

    /// Writes `name` on the bar `at`, as much of it as the bar has room for on a chart `width`
    /// wide.
    fn write(&self, ctx: &mut CustomPaintContext<'_>, name: &str, at: Rect, width: f64) {
        write_in(ctx, name, at, width, self.text);
    }

    /// As [`Self::write`], for what names a part of the chart and is none of its bars.
    fn write_faint(&self, ctx: &mut CustomPaintContext<'_>, name: &str, at: Rect, width: f64) {
        write_in(ctx, name, at, width, self.inks.line);
    }
}

/// Writes `name` in `ink` on `at`, as much of it as there is room for on a chart `width` wide.
fn write_in(ctx: &mut CustomPaintContext<'_>, name: &str, at: Rect, width: f64, ink: Color) {
    const MARGIN: f64 = 3.0;
    let left = at.left().max(0.0) + MARGIN;
    let room = at.right().min(width) - MARGIN - left;
    if room < 16.0 {
        return;
    }
    let style = TextStyle::new().with_font_size(11.0).with_color(ink);
    let mut written = TextPainter::new()
        .with_text(TextSpan::styled(name, style))
        .with_text_direction(TextDirection::Ltr)
        .with_max_lines(Some(1))
        .with_overflow(TextOverflow::Ellipsis);
    let is_shaped = ctx.text().is_ok_and(|mut text| {
        text.measurement()
            .layout(&mut written, TextConstraints::of_width(0.0, room))
            .is_ok()
    });
    if is_shaped {
        let top = at.top() + (at.height() - written.size().height) / 2.0;
        written.paint(ctx.canvas(), Offset::new(left, top));
    }
}

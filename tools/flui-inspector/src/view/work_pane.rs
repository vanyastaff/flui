//! The time line of the window's work: what its owners did as nested bars on one axis of time,
//! and over them what the raster and the GPU did of each frame.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

use flui::foundation::TextDirection;
use flui::geometry::{Offset, Point, RRect, Rect, Size};
use flui::interaction::{
    FocusNode, Key, KeyEvent, KeyEventResult, KeyState, NamedKey, PointerDispatch, PointerEvent,
    PointerEventExt, ScrollUnit, TapUpDetails,
};
use flui::painting::paint::Paint;
use flui::painting::typography::{TextOverflow, TextSpan, TextStyle};
use flui::painting::{CustomPaintContext, CustomPainter, TextConstraints, TextPainter};
use flui::prelude::*;
use flui::view::{SignalError, ValueKey};
use flui::widgets::{DragSlot, Focus, FocusRing};
use flui_driver::protocol::perf::short_type_name;
use flui_driver::protocol::timeline::WorkKind;
use flui_driver::time_line::{Bar, Breakdown, Segment, Share};

use super::Notice;
use super::along::leap;
use super::ledger_pane::{self, Ledger, Table};
use super::skin::{self, Toggle, line};
use super::timeline_pane::Inks;
use crate::desk::Desk;
use crate::ledger::Extent;
use crate::look::ChosenItem;
use crate::saving::SaveStatus;
use crate::tracks::Track;
use crate::work::{
    AXIS, Mark, ROW, Sheet, Take, VisiblePart, row_of, tick_us, told_tick, told_time,
};

/// How much longer or shorter a pixel stands for after one notch of a wheel or one press of a
/// key.
const ZOOM: f64 = 1.25;

/// How far a touchpad scrolls for one notch of a wheel, in logical pixels.
const NOTCH: f64 = 53.0;

/// How far an arrow key moves the chart.
const STEP: f64 = 80.0;

/// The narrowest bar that has its name written on it.
pub(super) const NAMED: f64 = 34.0;

/// How wide a tint has to be for the line at its beginning.
const NARROW: f64 = 3.0;

/// The narrowest bar that has its time written after its name.
const TIMED: f64 = 150.0;

/// How wide the names of the rows are.
const NAMES: f64 = 116.0;

/// How tall the details under the chart are at the least.
const DETAILS: f64 = 164.0;

/// How many of the heaviest pieces of work are listed.
const HEAVIEST: usize = 7;

/// The pane of the time line.
#[derive(Clone, PartialEq, StatefulView)]
pub(super) struct WorkPane {
    pub(super) desk: Desk,
}

pub(super) struct WorkPaneState {
    /// What a person chose to see; `None` follows the end of the time line.
    visible_part: Signal<Kept<VisiblePart>>,
    pointed: Signal<Option<Mark>>,
    chosen: Signal<Kept<Mark>>,
    spent: Spent,
    /// How wide the chart was laid out last, for a control that is no part of it.
    width: Rc<Cell<f64>>,
    /// Has the keys move the chart.
    focus: Rc<FocusNode>,
    /// What stands under the chart.
    table: Signal<Table>,
    /// What a person left its rows at.
    table_view_state: ledger_pane::TableViewState,
    /// The segments on the chart, as they were told last.
    extent: LastExtent,
}

impl StatefulView for WorkPane {
    type State = WorkPaneState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> WorkPaneState {
        WorkPaneState {
            visible_part: ctx.signal(None),
            pointed: ctx.signal(None),
            chosen: ctx.signal(None),
            spent: Rc::default(),
            width: Rc::new(Cell::new(1000.0)),
            focus: FocusNode::with_debug_label("Time line"),
            table: ctx.signal(Table::Frame),
            table_view_state: ledger_pane::TableViewState::new(ctx),
            extent: Rc::default(),
        }
    }
}

impl ViewState<WorkPane> for WorkPaneState {
    fn build(&self, view: &WorkPane, ctx: &dyn BuildContext) -> impl IntoView {
        let desk = &view.desk;
        let sheet = desk.sheet.get(ctx);
        let sheet_state = sheet
            .as_ref()
            .map(|sheet| self.sheet_state(sheet, desk, ctx));
        let drawn = sheet.as_ref().filter(|sheet| sheet.span_us().is_some());
        let body: BoxedView = match drawn.zip(sheet_state) {
            Some((sheet, sheet_state)) => {
                let table = self.table.get(ctx);
                let mut parts = vec![
                    Expanded::new(self.tracks(desk, sheet, sheet_state, ctx)).boxed(),
                    Divider::new().height(1.0).boxed(),
                    self.tables(desk, sheet, sheet_state, table, ctx).boxed(),
                ];
                parts.push(match table {
                    Table::Frame => self.details(sheet, sheet_state).boxed(),
                    _ => Expanded::new(self.ledger(desk, sheet, sheet_state, table)).boxed(),
                });
                Column::new(parts)
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .boxed()
            }
            None if sheet.as_ref().is_some_and(Sheet::is_saved) => {
                Notice::new("The app did nothing while this was recorded.").boxed()
            }
            None => Notice::new(
                "Record, and what the window's owners do appears here: every build, layout and \
                 paint, and the raster and the GPU's work of each frame.",
            )
            .boxed(),
        };
        Column::new((
            self.controls(desk, sheet.as_ref(), sheet_state, ctx),
            Divider::new().height(1.0),
            Expanded::new(body),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}

/// What a person does to the chart is done to one recording and since one choice of a frame in the
/// strip over it, or of none: after another it begins anew.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Since {
    take: Take,
    choice: u64,
}

/// What a person did, and since when.
type Kept<T> = Option<(Since, T)>;

/// Where the person is in a sheet.
#[derive(Debug, Clone, Copy)]
struct Place {
    since: Since,
    /// Whether a frame is chosen in the strip, also one that the recording does not hold or does
    /// not know the number of yet.
    has_frame: bool,
    /// The whole of the frame that is chosen in the strip, while the recording holds it.
    frame: Option<Mark>,
}

impl Place {
    /// Where the person is in `sheet` with `chosen_item` chosen, their choice numbered `choice`.
    fn of(sheet: &Sheet, chosen_item: Option<&ChosenItem>, choice: u64) -> Self {
        let frame = match chosen_item {
            Some(ChosenItem::Frame(chosen)) if chosen.stage == sheet.take.stage => {
                sheet.whole_of_frame(chosen.frame.number)
            }
            _ => None,
        };
        let since = Since {
            take: sheet.take,
            choice,
        };
        let has_frame = matches!(chosen_item, Some(ChosenItem::Frame(_)));
        Self {
            since,
            has_frame,
            frame,
        }
    }

    /// Where the person is in `sheet`; what reads it is built again when a frame is chosen.
    fn read(sheet: &Sheet, desk: &Desk, ctx: &dyn BuildContext) -> Self {
        let (chosen_item, choice) = (desk.look.chosen_item, desk.look.choices.get(ctx));
        chosen_item.with(ctx, |chosen_item| {
            Self::of(sheet, chosen_item.as_ref(), choice)
        })
    }

    /// What was `kept`, if it was since the same choice.
    fn holds<T>(self, kept: Kept<T>) -> Option<T> {
        kept.filter(|(since, _)| *since == self.since)
            .map(|(_, kept)| kept)
    }

    /// What a chart `width` wide shows of `sheet`: what the person moved to, or else the frame
    /// chosen in the strip, or else the last one that did something, or all of a file.
    fn visible_part(
        self,
        sheet: &Sheet,
        kept: Kept<VisiblePart>,
        width: f64,
    ) -> Option<VisiblePart> {
        self.holds(kept)
            .or_else(|| sheet.segment_shown(self.frame?, width))
            .or_else(|| sheet.followed(width).filter(|_| !sheet.is_saved()))
            .or_else(|| Some(VisiblePart::whole_of(sheet.span_us()?, width)))
    }
}

/// What of a sheet a person moved to, points at and chose, as this build of the pane reads it.
#[derive(Clone, Copy)]
struct SheetState {
    place: Place,
    visible_part: Kept<VisiblePart>,
    pointed: Option<Mark>,
    /// The bar that was clicked, or else the whole of the frame that is chosen in the strip.
    chosen: Option<Mark>,
}

impl SheetState {
    /// Whether the chart goes on with the app.
    fn follows(self) -> bool {
        !self.place.has_frame && self.place.holds(self.visible_part).is_none()
    }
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
pub(super) struct Hands {
    desk: Desk,
    visible_part: Signal<Kept<VisiblePart>>,
    pointed: Signal<Option<Mark>>,
    chosen: Signal<Kept<Mark>>,
    /// How wide the chart was laid out last.
    width: Rc<Cell<f64>>,
}

impl Hands {
    /// The sheet that is drawn, where the person is in it and what of it is shown on a chart
    /// `width` wide.
    fn drawn(
        &self,
        ctx: &EventContext<'_>,
        width: f64,
    ) -> Result<Option<(Sheet, Place, VisiblePart)>, SignalError> {
        let Some(sheet) = self.desk.sheet.peek(ctx, Clone::clone)? else {
            return Ok(None);
        };
        let chosen_item = self.desk.look.chosen_item;
        let choice = self.desk.look.choices.peek(ctx, |choices| *choices)?;
        let place = chosen_item.peek(ctx, |chosen_item| {
            Place::of(&sheet, chosen_item.as_ref(), choice)
        })?;
        let kept = self.visible_part.peek(ctx, |kept| *kept)?;
        let visible_part = place.visible_part(&sheet, kept, width);
        Ok(visible_part.map(|visible_part| (sheet, place, visible_part)))
    }

    /// Shows what `to` asks for on a chart `width` wide, around `x`.
    fn show(
        &self,
        ctx: &mut EventContext<'_>,
        to: Move,
        x: f64,
        width: f64,
    ) -> Result<(), SignalError> {
        let Some((sheet, place, visible_part)) = self.drawn(ctx, width)? else {
            return Ok(());
        };
        let held = |visible_part: VisiblePart| match sheet.span_us() {
            Some(span) => visible_part.held_to(span, width),
            None => visible_part,
        };
        let next = match to {
            Move::Zoom(times) => Some(held(visible_part.zoomed(x, times))),
            Move::By(dx, dy) => Some(held(visible_part.moved(dx, dy, sheet.depth()))),
            Move::Whole => sheet
                .span_us()
                .map(|span| VisiblePart::whole_of(span, width)),
            Move::Follow => None,
        };
        if to == Move::Follow && place.has_frame {
            self.desk.look.choose(ctx, None)?;
        }
        let kept = next.map(|next| (place.since, next));
        if self.visible_part.set_if_changed(ctx, kept)? {
            // What was under the pointer moved from under it; the next move of it points anew.
            self.pointed.set_if_changed(ctx, None)?;
        }
        Ok(())
    }

    /// Chooses the whole of the segment after the chosen one, or before it when not `on`, and
    /// shows that segment on a chart `width` wide.
    fn step(&self, ctx: &mut EventContext<'_>, on: bool, width: f64) -> Result<(), SignalError> {
        let Some((sheet, place, _)) = self.drawn(ctx, width)? else {
            return Ok(());
        };
        let chosen = self.chosen.peek(ctx, |chosen| *chosen)?;
        let chosen = place.holds(chosen).or(place.frame);
        let Some(next) = sheet.frame_beside(chosen, on) else {
            return Ok(());
        };
        self.chosen.set(ctx, Some((place.since, next)))?;
        if let Some(visible_part) = sheet.segment_shown(next, width) {
            self.visible_part
                .set(ctx, Some((place.since, visible_part)))?;
            // The details tell the frame that was gone to, not what the pointer rested on before.
            self.pointed.set_if_changed(ctx, None)?;
        }
        Ok(())
    }

    /// Chooses the bar at `at` of a chart `width` wide, or none where there is none.
    fn choose_at(
        &self,
        ctx: &mut EventContext<'_>,
        at: Offset,
        width: f64,
    ) -> Result<(), SignalError> {
        let chosen = self
            .drawn(ctx, width)?
            .and_then(|(sheet, place, visible_part)| {
                Some((place.since, sheet.mark_at(&visible_part, at.dx, at.dy)?))
            });
        self.chosen.set_if_changed(ctx, chosen).map(|_| ())
    }

    /// Shows the segment `mark` is of.
    fn go_to(&self, ctx: &mut EventContext<'_>, mark: Mark) -> Result<(), SignalError> {
        let width = self.width.get();
        let Some((sheet, place, _)) = self.drawn(ctx, width)? else {
            return Ok(());
        };
        if let Some(visible_part) = sheet.segment_shown(mark, width) {
            self.visible_part
                .set(ctx, Some((place.since, visible_part)))?;
        }
        Ok(())
    }

    /// Chooses `mark`, and leaves the chart where it is.
    pub(super) fn choose(&self, ctx: &mut EventContext<'_>, mark: Mark) -> Result<(), SignalError> {
        let drawn = self.drawn(ctx, self.width.get())?;
        let chosen = drawn.map(|(_, place, _)| (place.since, mark));
        self.chosen.set_if_changed(ctx, chosen).map(|_| ())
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
            .and_then(|(sheet, _, visible_part)| sheet.mark_at(&visible_part, at.dx, at.dy)))
    }
}

impl WorkPaneState {
    fn hands(&self, desk: &Desk) -> Hands {
        Hands {
            desk: desk.clone(),
            visible_part: self.visible_part,
            pointed: self.pointed,
            chosen: self.chosen,
            width: Rc::clone(&self.width),
        }
    }

    /// Reads what of `sheet` the person moved to, points at and chose.
    fn sheet_state(&self, sheet: &Sheet, desk: &Desk, ctx: &dyn BuildContext) -> SheetState {
        let place = Place::read(sheet, desk, ctx);
        SheetState {
            place,
            visible_part: self.visible_part.get(ctx),
            pointed: self.pointed.get(ctx),
            chosen: place.holds(self.chosen.get(ctx)).or(place.frame),
        }
    }

    /// Whether the app records, and what of the time line is shown.
    fn controls(
        &self,
        desk: &Desk,
        sheet: Option<&Sheet>,
        sheet_state: Option<SheetState>,
        ctx: &dyn BuildContext,
    ) -> Padding {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let records = desk.records.get(ctx);
        let follows = sheet_state.is_none_or(SheetState::follows);
        let (state, color) = match (desk.no_sheet.get(ctx), sheet) {
            (Some(why), _) => (why.to_string(), colors.error),
            (None, Some(sheet)) => {
                let events: usize = sheet
                    .segments
                    .iter()
                    .map(|segment| segment.bars.len())
                    .sum();
                let mut lost = match sheet.read.dropped() {
                    0 => String::new(),
                    dropped => format!(", {dropped} entries were gone before they were read"),
                };
                if sheet.read.untold() > 0 {
                    let _ = write!(
                        lost,
                        ", {} events were lost on the way",
                        sheet.read.untold()
                    );
                }
                let inputs = match sheet.tracks.inputs().len() {
                    0 => String::new(),
                    inputs => format!(", {inputs} inputs"),
                };
                let segments = sheet.segments.len();
                let state = format!("{segments} segments, {events} events{inputs}{lost}");
                (state, colors.on_surface_variant)
            }
            (None, None) => (String::new(), colors.on_surface_variant),
        };
        let record = {
            let desk = desk.clone();
            Toggle::new(Text::new("Record"))
                .mark(colors.error)
                .identifier("record")
                .selected(records)
                .on_selected(move |ctx, records| desk.record(ctx, records))
        };
        let follow = {
            let hands = self.hands(desk);
            Toggle::new(Text::new("Follow"))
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
        let is_saved = sheet.is_some_and(Sheet::is_saved);
        // What a file shows is recorded and written already.
        let mut parts: Vec<BoxedView> = Vec::new();
        if !is_saved {
            parts.extend([record.boxed(), follow.boxed()]);
        }
        let line = |text: String, color| {
            Text::new(text)
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis)
                .style(TextStyle::new().with_font_size(13.0).with_color(color))
        };
        parts.push(Expanded::new(line(state, color)).boxed());
        if let Some(sheet) = sheet.filter(|_| !is_saved) {
            let save_status = desk.saving.save_status.get(ctx);
            let is_underway = save_status == SaveStatus::Underway;
            let told = match save_status {
                SaveStatus::Done(take, Err(why)) if take == sheet.take => Some((why, colors.error)),
                // That one is on the screen no more, and in no file either.
                SaveStatus::Done(_, Err(why)) => {
                    Some((format!("The recording before: {why}").into(), colors.error))
                }
                SaveStatus::Done(take, Ok(place)) if take == sheet.take => {
                    Some((place, colors.on_surface_variant))
                }
                SaveStatus::Done(..) | SaveStatus::Nothing | SaveStatus::Underway => None,
            };
            if let Some((told, color)) = told {
                parts.push(Flexible::new(line(told.to_string(), color)).boxed());
            }
            let (saving, sheet) = (Rc::clone(&desk.saving), sheet.clone());
            let save = sheet.span_us().is_some() && !is_underway;
            let save = save.then_some(move |ctx: &mut EventContext<'_>| saving.save(ctx, &sheet));
            parts.push(leap("Save", colors, save));
        }
        Padding::symmetric(12.0, 6.0).child(
            Row::new(parts)
                .spacing(8.0)
                .cross_axis_alignment(CrossAxisAlignment::Center),
        )
    }

    /// The chart, and what a pointer and the keys do to it.
    fn chart(&self, desk: &Desk, sheet: &Sheet, sheet_state: SheetState) -> LayoutBuilder {
        let focus = Rc::clone(&self.focus);
        let hands = self.hands(desk);
        let period_us = sheet.period_us();
        let sheet = sheet.clone();
        LayoutBuilder::new(move |ctx, room| {
            let (width, height) = (room.max_width, room.max_height);
            hands.width.set(width);
            let inks = Inks::of(&Theme::of(ctx).color_scheme);
            let text = Theme::of(ctx).color_scheme.on_surface;
            let Some(drawn) =
                sheet_state
                    .place
                    .visible_part(&sheet, sheet_state.visible_part, width)
            else {
                return SizedBox::shrink().boxed();
            };
            let bars = Bars {
                period_us,
                sheet: sheet.clone(),
                visible_part: drawn,
                pointed: sheet_state.pointed,
                chosen: sheet_state.chosen,
                inks,
                text,
            };
            let value = sheet_state
                .chosen
                .and_then(|mark| sheet.told_of(mark))
                .map_or_else(String::new, |told| {
                    format!("{}, {}, {}", told.what, told.value, told.of)
                });
            let painted = CustomPaint::new()
                .painter(bars)
                .size(Size::new(width, height));
            let keys = hands.clone();

            let read = Semantics::new()
                .label("Time line")
                .identifier("work")
                .value(value)
                .child(
                    Focus::new(FocusRing::new(under_a_pointer(
                        &hands, &focus, width, painted,
                    )))
                    .focus_node(Rc::clone(&focus))
                    .on_key_event(move |ctx, event| press(&keys, ctx, event, width)),
                );
            read.boxed()
        })
    }

    /// The chart with the names of its rows at its left.
    fn tracks(
        &self,
        desk: &Desk,
        sheet: &Sheet,
        sheet_state: SheetState,
        ctx: &dyn BuildContext,
    ) -> impl IntoView + use<> {
        let colors = Theme::of(ctx).color_scheme;
        let inks = Inks::of(&colors);
        let name = |mark: Color, name: &'static str| {
            SizedBox::height(ROW).child(
                Padding::symmetric(12.0, 0.0).child(
                    Row::new((
                        ColoredBox::new(mark).child(SizedBox::square(8.0)),
                        Text::new(name).max_lines(1).style(
                            TextStyle::new()
                                .with_font_size(skin::TEXT)
                                .with_color(colors.on_surface),
                        ),
                    ))
                    .spacing(8.0)
                    .cross_axis_alignment(CrossAxisAlignment::Center),
                ),
            )
        };
        let mut names = vec![SizedBox::height(AXIS)];
        names.extend(sheet.tracks.rows().map(|track| {
            let ink = match track {
                Track::Input => inks.input,
                Track::Engine(lane) => inks.of_lane(lane),
                Track::Memory(_) => inks.line,
            };
            name(ink, track.name())
        }));
        names.push(name(inks.build, "Work"));
        Row::new((
            ColoredBox::new(colors.surface_container)
                .child(SizedBox::width(NAMES).child(Column::new(names))),
            VerticalDivider::new().width(1.0),
            Expanded::new(self.chart(desk, sheet, sheet_state)),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }

    /// Which table stands under the chart, and the way to the frame of the bar that is chosen.
    fn tables(
        &self,
        desk: &Desk,
        sheet: &Sheet,
        sheet_state: SheetState,
        table: Table,
        ctx: &dyn BuildContext,
    ) -> ColoredBox {
        let colors = Theme::of(ctx).color_scheme;
        let mut parts: Vec<BoxedView> = Vec::new();
        for each in Table::ALL {
            let (shown, table_view_state) = (self.table, self.table_view_state.clone());
            parts.push(
                Toggle::new(Text::new(each.name()))
                    .identifier(format!("table-{}", each.name()))
                    .selected(each == table)
                    .on_selected(move |ctx, _| {
                        table_view_state.leave();
                        shown.set_if_changed(ctx, each).map(|_| ())
                    })
                    .boxed(),
            );
        }
        // The card of the frame tells it in full.
        let told = sheet_state.chosen.filter(|_| table != Table::Frame);
        if let Some((mark, told)) = told.and_then(|mark| Some((mark, sheet.told_of(mark)?))) {
            let said = format!("{}, {}, {}", told.what, told.value, told.of);
            let said = Align::new(Alignment::CENTER_RIGHT).child(line(said, colors.on_surface));
            parts.push(Expanded::new(said).boxed());
            // An input that nothing answered has no frame to go to.
            let goes = sheet.segment_of(mark).map(|_| self.hands(desk));
            parts.push(
                Padding::symmetric(8.0, 0.0)
                    .child(leap(
                        "Go to its frame",
                        &colors,
                        goes.map(|hands| move |ctx: &mut EventContext<'_>| hands.go_to(ctx, mark)),
                    ))
                    .boxed(),
            );
        }
        ColoredBox::new(colors.surface_container).child(
            Padding::symmetric(12.0, 4.0).child(
                Row::new(parts)
                    .spacing(4.0)
                    .cross_axis_alignment(CrossAxisAlignment::Center),
            ),
        )
    }

    /// The `table` of what is on the chart.
    fn ledger(
        &self,
        desk: &Desk,
        sheet: &Sheet,
        sheet_state: SheetState,
        table: Table,
    ) -> LayoutBuilder {
        let (sheet, hands) = (sheet.clone(), self.hands(desk));
        let (table_view_state, last) = (self.table_view_state.clone(), Rc::clone(&self.extent));
        // As wide as the chart over it and the names of its rows, and laid out with it.
        LayoutBuilder::new(move |_ctx, room| {
            let width = room.max_width - NAMES - 1.0;
            let Some(visible_part) =
                sheet_state
                    .place
                    .visible_part(&sheet, sheet_state.visible_part, width)
            else {
                return SizedBox::shrink().boxed();
            };
            Ledger {
                extent: extent_on(&sheet, visible_part, width, &last),
                sheet: sheet.clone(),
                table: ValueKey::new(table),
                chosen: sheet_state.chosen,
                hands: hands.clone(),
                table_view_state: table_view_state.clone(),
            }
            .boxed()
        })
    }

    /// What the chosen bar is, or the one under the pointer, and what the time of its frame went to.
    fn details(&self, sheet: &Sheet, sheet_state: SheetState) -> LayoutBuilder {
        let (sheet, spent) = (sheet.clone(), Rc::clone(&self.spent));
        // As wide as the chart over them and the names of its rows, and laid out with it.
        LayoutBuilder::new(move |ctx, room| {
            let width = room.max_width - NAMES - 1.0;
            details_of(&sheet, sheet_state, width, &spent, ctx)
        })
    }
}

/// The segments that were on the chart last: a pointer that moves over it has them told again.
type LastExtent = Rc<RefCell<Option<(Sheet, VisiblePart, f64, Extent)>>>;

/// The segments of `sheet` on a chart `width` wide that shows `visible_part`.
fn extent_on(sheet: &Sheet, visible_part: VisiblePart, width: f64, last: &LastExtent) -> Extent {
    let mut last = last.borrow_mut();
    match &*last {
        Some((of, was, wide, extent))
            if (*was, *wide) == (visible_part, width)
                && Arc::ptr_eq(&of.segments, &sheet.segments) =>
        {
            extent.clone()
        }
        _ => {
            let extent = Extent::of(sheet, &visible_part, width);
            *last = Some((sheet.clone(), visible_part, width, extent.clone()));
            extent
        }
    }
}

/// What was told of a segment last, so that a bar pointed at after another of the same one is
/// told without going through them all again.
type Spent = Rc<RefCell<Option<(Arc<Segment>, Rc<Breakdown>)>>>;

/// What the time of `segment` went to.
fn spent_on(segment: &Arc<Segment>, last: &Spent) -> Rc<Breakdown> {
    let mut last = last.borrow_mut();
    match &*last {
        Some((told, spent)) if Arc::ptr_eq(told, segment) => Rc::clone(spent),
        _ => {
            let spent = Rc::new(segment.breakdown());
            *last = Some((Arc::clone(segment), Rc::clone(&spent)));
            spent
        }
    }
}

/// The details under a chart `width` wide.
fn details_of(
    sheet: &Sheet,
    sheet_state: SheetState,
    width: f64,
    last: &Spent,
    ctx: &dyn BuildContext,
) -> ColoredBox {
    let colors = Theme::of(ctx).color_scheme;
    // A bar that was pointed at in a segment that is kept no longer hides nothing.
    let told_of = |mark: Option<Mark>| {
        let mark = mark?;
        Some((mark, sheet.told_of(mark)?))
    };
    let told = told_of(sheet_state.pointed).or_else(|| told_of(sheet_state.chosen));
    let of = told.as_ref().and_then(|(mark, _)| sheet.segment_of(*mark));
    // With nothing pointed at or chosen, the last frame on the chart; an input that nothing
    // answered has none.
    let segment = match (&told, sheet_state.place.holds(sheet_state.visible_part)) {
        (Some(_), _) => of,
        (None, Some(shown)) => sheet.last_shown(&shown, width),
        (None, None) => sheet.last_with_work(),
    };
    let frame = segment.and_then(|segment| segment.frame);
    let spent = segment.map_or_else(Rc::default, |segment| spent_on(segment, last));
    let text = |text: String, size: f64, color: Color| {
        Text::new(text)
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis)
            .style(TextStyle::new().with_font_size(size).with_color(color))
    };
    let quiet = colors.on_surface_variant;
    let lines = match told {
        Some((_, told)) => {
            let mut lines = vec![
                text(told.what, 14.0, colors.on_surface),
                text(told.value, 20.0, colors.on_surface),
                text(told.of, skin::NOTE, quiet),
            ];
            lines.extend(
                told.created_at
                    .map(|at| text(at, skin::NOTE, colors.primary)),
            );
            lines
        }
        None => vec![
            text(
                "Point at a bar to see what it is".to_owned(),
                14.0,
                colors.on_surface,
            ),
            text("A wheel zooms, a drag moves.".to_owned(), skin::NOTE, quiet),
            text(
                "Page Up and Page Down go by frame.".to_owned(),
                skin::NOTE,
                quiet,
            ),
        ],
    };
    let card = Semantics::new().identifier("work-told").child(
        Column::new(lines)
            .spacing(6.0)
            .cross_axis_alignment(CrossAxisAlignment::Start),
    );
    let pane = |child: BoxedView| Padding::symmetric(16.0, 12.0).child(child);
    ColoredBox::new(colors.surface_container).child(
        ConstrainedBox::new(BoxConstraints::UNCONSTRAINED.with_min_height(DETAILS)).child(
            IntrinsicHeight::new().child(
                Row::new((
                    Expanded::new(pane(card.boxed())).flex(3),
                    VerticalDivider::new().width(1.0),
                    Expanded::new(pane(split_of(&spent, &colors))).flex(3),
                    VerticalDivider::new().width(1.0),
                    Expanded::new(pane(
                        heaviest_of(sheet, frame, &spent.shares, &colors).boxed(),
                    ))
                    .flex(5),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Stretch),
            ),
        ),
    )
}

/// A time at the end of its line.
fn time(us: f64, color: Color) -> SizedBox {
    SizedBox::width(68.0)
        .child(Align::new(Alignment::CENTER_RIGHT).child(line(told_time(us), color)))
}

/// What the time of a frame went to, each kind of work as long as it took.
pub(super) fn split_of(spent: &Breakdown, colors: &ColorScheme) -> BoxedView {
    let inks = Inks::of(colors);
    let parts = [
        ("Build", spent.build_us, inks.build),
        ("Layout", spent.layout_us, inks.layout),
        ("Paint", spent.paint_us, inks.paint),
        ("Semantics", spent.semantics_us, inks.semantics),
        ("Scene", spent.scene_us, inks.scene),
        ("Rest", spent.rest_us, inks.rest),
        ("Raster", spent.raster_us, inks.raster),
        ("GPU", spent.gpu_us, inks.gpu),
    ];
    let longest = parts.iter().map(|part| part.1).fold(1.0, f64::max);
    let rows = parts.map(|(name, us, ink)| {
        let bar = FractionallySizedBox::new()
            .width_factor((us / longest).clamp(0.0, 1.0))
            .alignment(Alignment::CENTER_LEFT)
            .child(SizedBox::height(8.0).child(ColoredBox::new(ink)));
        Row::new((
            SizedBox::width(60.0).child(line(name, colors.on_surface)),
            Expanded::new(bar),
            time(us, colors.on_surface),
        ))
        .spacing(8.0)
        .cross_axis_alignment(CrossAxisAlignment::Center)
    });
    Column::new(Vec::from(rows)).spacing(7.0).boxed()
}

/// The first of `shares`, which took the most of the time of `frame` by themselves.
fn heaviest_of(
    sheet: &Sheet,
    frame: Option<u64>,
    shares: &[Share],
    colors: &ColorScheme,
) -> Column {
    let inks = Inks::of(colors);
    let quiet = colors.on_surface_variant;
    let heading = match frame {
        Some(frame) => format!("Heaviest in frame {frame}"),
        None => "Heaviest in the frame".to_owned(),
    };
    let head = |name: &'static str| {
        SizedBox::width(68.0).child(Align::new(Alignment::CENTER_RIGHT).child(line(name, quiet)))
    };
    let mut rows = vec![
        Row::new((
            Expanded::new(line(heading, quiet)),
            head("Times"),
            head("Own"),
            head("Total"),
        ))
        .spacing(8.0)
        .boxed(),
    ];
    for share in shares.iter().take(HEAVIEST) {
        let ink = inks.of_kind(share.kind);
        rows.push(
            Row::new((
                ColoredBox::new(ink).child(SizedBox::square(8.0)),
                Expanded::new(line(
                    short_type_name(sheet.name_of(share.subject)),
                    colors.on_surface,
                )),
                SizedBox::width(68.0).child(
                    Align::new(Alignment::CENTER_RIGHT)
                        .child(line(share.times.to_string(), colors.on_surface)),
                ),
                time(share.own_us, colors.on_surface),
                time(share.spent_us, colors.on_surface),
            ))
            .spacing(8.0)
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .boxed(),
        );
    }
    Column::new(rows).spacing(7.0)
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
            hands.choose_at(ctx, details.local_position, width)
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
pub(super) struct Bars {
    /// How long the display shows a frame, where the app knows it.
    period_us: Option<f64>,
    pub(super) sheet: Sheet,
    pub(super) visible_part: VisiblePart,
    pointed: Option<Mark>,
    chosen: Option<Mark>,
    pub(super) inks: Inks,
    /// What names are written in.
    pub(super) text: Color,
}

impl CustomPainter for Bars {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let visible_part = &self.visible_part;
        let (from, to) = (visible_part.us_at(0.0), visible_part.us_at(size.width));
        let segments = self.sheet.between(from, to);
        let owners_top = self.sheet.owners_top();
        let rows = ((size.height - owners_top) / ROW).ceil().max(0.0) as usize + 1;
        let first_row = (visible_part.top / ROW) as usize;

        // A row or a mark that is moved past the chart's edge is not drawn over what is beside it.
        ctx.canvas().save();
        ctx.canvas()
            .clip_rect(Rect::from_ltwh(0.0, 0.0, size.width, size.height));

        self.draw_ruler(ctx);
        self.draw_late(ctx, segments);

        // The owners' rows, under the lanes that stay.
        ctx.canvas().save();
        ctx.canvas().clip_rect(Rect::from_ltwh(
            0.0,
            owners_top,
            size.width,
            (size.height - owners_top).max(0.0),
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
                let left = visible_part.x_of(bar.began_us as f64);
                let right = visible_part.x_of(bar.ended_us()).max(left + 1.0);
                if right < 0.0 || left > size.width || right <= ended[place] + 0.5 {
                    continue;
                }
                ended[place] = right;
                let at = Rect::from_ltrb(
                    left,
                    self.sheet.top_of(row, visible_part) + 1.0,
                    right,
                    self.sheet.top_of(row, visible_part) + ROW,
                );
                draw_bar(ctx, at, self.inks.of_kind(bar.kind));
                if right - left >= NAMED {
                    names.push((at, self.name_on(segment, bar, at.width())));
                }
            }
        }
        for (at, name) in names {
            self.write(ctx, &name, at, size.width);
        }
        ctx.canvas().restore();

        self.draw_tracks(ctx, segments);

        for (mark, ink) in [(self.pointed, self.inks.line), (self.chosen, self.text)] {
            if let Some(at) = mark.and_then(|mark| self.place_of(mark)) {
                let outline = RRect::from_rect_circular(at, ROUND);
                ctx.canvas().draw_rrect(outline, &Paint::stroke(ink, 2.0));
            }
        }
        ctx.canvas().restore();
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

impl Bars {
    /// What is written on `bar` of `segment`, which is `width` wide.
    fn name_on(&self, segment: &Segment, bar: &Bar, width: f64) -> String {
        let name = match (bar.kind, segment.frame) {
            (WorkKind::Phase, Some(frame)) => format!("frame {frame}"),
            _ => short_type_name(self.sheet.name_of(bar.subject)),
        };
        timed(&name, bar.spent_us, width)
    }

    /// Draws the times over the chart and a line down from each.
    fn draw_ruler(&self, ctx: &mut CustomPaintContext<'_>) {
        let (size, visible_part) = (ctx.size(), &self.visible_part);
        let tick = tick_us(visible_part.us_per_px);
        let first = (visible_part.us_at(0.0) / tick).ceil();
        let line = Paint::stroke(self.inks.grid, 1.0);
        ctx.canvas()
            .draw_line(Point::new(0.0, AXIS), Point::new(size.width, AXIS), &line);
        // At least 90 pixels apart, so no more of them than the chart has room for.
        let count = (size.width / 90.0) as usize + 1;
        for place in 0..count {
            let us = (first + place as f64) * tick;
            let x = visible_part.x_of(us);
            if x > size.width {
                break;
            }
            ctx.canvas()
                .draw_line(Point::new(x, 0.0), Point::new(x, size.height), &line);
            let at = Rect::from_ltrb(x, 0.0, x + 90.0, AXIS);
            let name = told_tick(us, tick);
            write_in(ctx, &name, at, size.width, self.inks.line);
        }
    }

    /// Tints what the owners' work of each of `segments` took past the time the display gives it.
    fn draw_late(&self, ctx: &mut CustomPaintContext<'_>, segments: &[Arc<Segment>]) {
        let Some(period) = self.period_us else {
            return;
        };
        let (size, visible_part) = (ctx.size(), &self.visible_part);
        // Where the last tint ended: many late frames in a pixel are tinted once.
        let mut tinted = 0.0;
        for segment in segments {
            let whole = segment.bars.iter().rfind(|bar| bar.kind == WorkKind::Phase);
            let Some(whole) = whole.filter(|whole| whole.spent_us > period) else {
                continue;
            };
            let left = visible_part
                .x_of(whole.began_us as f64 + period)
                .max(tinted);
            let right = visible_part.x_of(whole.ended_us()).min(size.width).ceil();
            if right <= left {
                continue;
            }
            tinted = right;
            let at = Rect::from_ltrb(left, AXIS, right, size.height);
            let tint = Paint::fill(self.inks.late.with_opacity(0.14));
            ctx.canvas().draw_rect(at, &tint);
            if right - left >= NARROW {
                let line = Paint::stroke(self.inks.late, 1.0);
                ctx.canvas().draw_line(
                    Point::new(left, AXIS),
                    Point::new(left, size.height),
                    &line,
                );
            }
        }
    }

    /// Where `mark` is drawn; `None` once it is kept no longer.
    fn place_of(&self, mark: Mark) -> Option<Rect> {
        let (began, spent, top) = self.sheet.place_of(mark, &self.visible_part)?;
        let left = self.visible_part.x_of(began);
        let right = self.visible_part.x_of(began + spent).max(left + 1.0);
        Some(Rect::from_ltrb(left, top + 1.0, right, top + ROW))
    }

    /// Writes `name` on the bar `at`, as much of it as the bar has room for on a chart `width`
    /// wide.
    fn write(&self, ctx: &mut CustomPaintContext<'_>, name: &str, at: Rect, width: f64) {
        write_in(ctx, name, at, width, self.inks.on_bar);
    }
}

/// Writes `name` in `ink` on `at`, as much of it as there is room for on a chart `width` wide.
pub(super) fn write_in(
    ctx: &mut CustomPaintContext<'_>,
    name: &str,
    at: Rect,
    width: f64,
    ink: Color,
) {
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

/// How round the corners of a bar are.
const ROUND: f64 = 3.0;

/// Draws a bar of `ink` at `at`, round where it is wide enough to show it.
pub(super) fn draw_bar(ctx: &mut CustomPaintContext<'_>, at: Rect, ink: Color) {
    let paint = Paint::fill(ink);
    if at.width() > 2.0 * ROUND {
        let bar = RRect::from_rect_circular(at, ROUND);
        ctx.canvas().draw_rrect(bar, &paint);
    } else {
        ctx.canvas().draw_rect(at, &paint);
    }
}

/// `name`, and how long it took where a bar `width` wide has room for both.
pub(super) fn timed(name: &str, us: f64, width: f64) -> String {
    if width >= TIMED {
        format!("{name}  {}", told_time(us))
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use flui_driver::protocol::tree::WindowId;

    use super::*;
    use crate::tree::Stage;
    use crate::work::MarkTarget;

    /// The recording learns the number of a frame a little after the strip has it, and lets the
    /// oldest frames go: neither is the person choosing again.
    #[test]
    fn what_a_person_did_stays_while_the_recording_learns_and_lets_go() {
        let window = WindowId::nth(1).expect("a window");
        let take = Take::next(Stage { run: None, window });
        let mark = Mark {
            take,
            what: MarkTarget::Bar { segment: 1, bar: 0 },
        };
        let place = |choice, frame| Place {
            since: Since { take, choice },
            has_frame: true,
            frame,
        };
        let kept = |place: Place| Some((place.since, "moved"));
        let (unheld, held) = (place(1, None), place(1, Some(mark)));
        assert_eq!(held.holds(kept(unheld)), Some("moved"), "learned");
        assert_eq!(unheld.holds(kept(held)), Some("moved"), "let go");
        assert_eq!(place(2, Some(mark)).holds(kept(held)), None, "chosen again");
    }
}

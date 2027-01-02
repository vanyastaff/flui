//! The app's last frames as a strip of bars: how long each took, which came late, and which an
//! input led to. A click on one tells the rest of it.

use std::any::Any;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use flui::geometry::{Point, Rect, Size};
use flui::interaction::FocusNode;
use flui::painting::paint::Paint;
use flui::painting::typography::{TextOverflow, TextStyle};
use flui::painting::{CustomPaintContext, CustomPainter};
use flui::prelude::*;
use flui::semantics::NumericRange;
use flui::view::SignalError;
use flui::widgets::ExcludeSemantics;
use flui_driver::protocol::events::FrameWork;
use flui_driver::protocol::timeline::WorkKind;
use flui_driver::time_line::Lane;

use super::Notice;
use super::along::{Along, leap, strip};
use crate::desk::Desk;
use crate::facts::frame::{ms, rest_us, summary};
use crate::ledger::Did;
use crate::look::{ChosenItem, Way};
use crate::timeline::{ChosenFrame, Frame, KEPT, Strip, raster_work_us};

/// How high the marks over the bars are, and those under them.
const MARKS: f64 = 8.0;

/// How wide a frame is at most, with the gap before the next one.
const WIDEST: f64 = 7.0;

/// How long a frame is that reaches half the height where the display's rate is not known.
const USUAL_PERIOD_US: u64 = 16_667;

/// The colours of the strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Inks {
    pub(super) build: Color,
    pub(super) layout: Color,
    pub(super) paint: Color,
    pub(super) semantics: Color,
    pub(super) scene: Color,
    pub(super) rest: Color,
    /// The raster's work, drawn above the frame's own: it may have run beside the next frame's.
    pub(super) raster: Color,
    pub(super) gpu: Color,
    /// An input and the wait for its picture.
    pub(super) input: Color,
    pub(super) late: Color,
    /// The lines behind what is drawn.
    pub(super) grid: Color,
    /// What is written on a bar.
    pub(super) on_bar: Color,
    /// The marks of the inputs and the line of the display.
    pub(super) line: Color,
    /// The ground under the frame that is chosen.
    pub(super) chosen: Color,
    /// The ground under the frame that is pointed at.
    pub(super) pointed: Color,
}

impl Inks {
    /// The phases, the raster and the GPU are told apart on the light surface and
    /// on the dark one; the order they are stacked in tells them apart where two hues are alike.
    pub(super) fn of(colors: &ColorScheme) -> Self {
        let (build, layout, paint, semantics, scene, raster, gpu, input) = match colors.brightness {
            Brightness::Light => (
                0xFF7D_B4F8,
                0xFFF3_AE69,
                0xFF67_CDA2,
                0xFFE3_C653,
                0xFF6F_C9D9,
                0xFFBF_A6F5,
                0xFFF0_9BBE,
                0xFFB9_CF6B,
            ),
            Brightness::Dark => (
                0xFF69_ABFA,
                0xFFF2_A65A,
                0xFF56_C596,
                0xFFE2_C04A,
                0xFF5B_C0D2,
                0xFFB7_9BF5,
                0xFFEE_8DB5,
                0xFFAF_C95E,
            ),
        };
        Self {
            build: Color::from_argb(build),
            layout: Color::from_argb(layout),
            paint: Color::from_argb(paint),
            semantics: Color::from_argb(semantics),
            scene: Color::from_argb(scene),
            rest: colors.outline,
            raster: Color::from_argb(raster),
            gpu: Color::from_argb(gpu),
            input: Color::from_argb(input),
            late: colors.error,
            grid: colors.outline_variant,
            on_bar: Color::from_argb(0xFF10_1317),
            line: colors.on_surface_variant,
            chosen: colors.primary.with_opacity(0.3),
            pointed: colors.primary.with_opacity(0.12),
        }
    }

    /// The colour of what a row of the heaviest is about.
    pub(super) const fn of_did(&self, did: Did) -> Color {
        match did {
            Did::Work(kind) => self.of_kind(kind),
            Did::Step(lane) => self.of_lane(lane),
        }
    }

    /// The colour of a step of `lane`.
    pub(super) const fn of_lane(&self, lane: Lane) -> Color {
        match lane {
            Lane::Raster => self.raster,
            Lane::Gpu => self.gpu,
            _ => self.rest,
        }
    }

    /// The colour of a piece of work of `kind`.
    pub(super) const fn of_kind(&self, kind: WorkKind) -> Color {
        match kind {
            WorkKind::Build => self.build,
            WorkKind::Layout => self.layout,
            WorkKind::Paint => self.paint,
            WorkKind::Semantics => self.semantics,
            WorkKind::Scene => self.scene,
            _ => self.rest,
        }
    }
}

/// The pane of the frames.
#[derive(Clone, PartialEq, StatefulView)]
pub(super) struct TimelinePane {
    pub(super) desk: Desk,
}

pub(super) struct TimelinePaneState {
    /// The number of the frame under the pointer.
    pointed: Signal<Option<u64>>,
    /// Has the arrow keys go through the frames.
    focus: Rc<FocusNode>,
}

impl StatefulView for TimelinePane {
    type State = TimelinePaneState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> TimelinePaneState {
        TimelinePaneState {
            pointed: ctx.signal(None),
            focus: FocusNode::with_debug_label("Frames"),
        }
    }
}

impl ViewState<TimelinePane> for TimelinePaneState {
    fn build(&self, view: &TimelinePane, ctx: &dyn BuildContext) -> impl IntoView {
        let holds = |is_held: bool| {
            let desk = view.desk.clone();
            move |ctx: &mut EventContext<'_>, _, _| desk.hold_strip(ctx, is_held)
        };
        // Around the pane and not the bars, which come and go: a region that goes is not left.
        MouseRegion::new()
            .on_enter(holds(true))
            .on_exit(holds(false))
            .child(self.frames(&view.desk, ctx))
    }
}

impl TimelinePaneState {
    fn frames(&self, desk: &Desk, ctx: &dyn BuildContext) -> BoxedView {
        let strip = desk.strip.get(ctx);
        let Some(strip) = strip.filter(|strip| !strip.frames.is_empty()) else {
            return SizedBox::height(Frames::HEIGHT + 24.0)
                .child(Notice::new(
                    "The app's frames appear here as it shows them.",
                ))
                .boxed();
        };
        let chosen = desk.look.chosen_item.with(ctx, |chosen_item| {
            Frames::chosen_of(&strip, chosen_item.as_ref())
        });
        let frames = Frames {
            desk: desk.clone(),
            strip,
            chosen,
            pointed: self.pointed,
            focus: Rc::clone(&self.focus),
        };
        Padding::symmetric(12.0, 6.0)
            .child(
                Column::new((Legend(frames.clone()), frames))
                    .spacing(4.0)
                    .cross_axis_alignment(CrossAxisAlignment::Stretch),
            )
            .boxed()
    }
}

/// The bars of the frames, to point at, to choose from and to go through with the arrow keys.
#[derive(Clone, StatelessView)]
struct Frames {
    desk: Desk,
    /// The frames, of which there is one at least.
    strip: Strip,
    /// The chosen one, which may be kept in the strip no longer.
    chosen: Option<ChosenFrame>,
    /// The number of the one under the pointer.
    pointed: Signal<Option<u64>>,
    focus: Rc<FocusNode>,
}

impl PartialEq for Frames {
    fn eq(&self, other: &Self) -> bool {
        // The rest is the pane's own, and the same for as long as it stands.
        self.desk == other.desk && self.strip == other.strip && self.chosen == other.chosen
    }
}

impl Frames {
    /// The frame that is `chosen`, if it is one of the window `strip` is of.
    fn chosen_of(strip: &Strip, chosen_item: Option<&ChosenItem>) -> Option<ChosenFrame> {
        match chosen_item {
            Some(ChosenItem::Frame(chosen)) if chosen.stage == strip.stage => Some(chosen.clone()),
            _ => None,
        }
    }

    /// The frames with the one that is chosen by now.
    fn now(&self, ctx: &EventContext<'_>) -> Result<Self, SignalError> {
        let chosen_item = self.desk.look.chosen_item;
        Ok(Self {
            chosen: chosen_item.peek(ctx, |chosen_item| {
                Self::chosen_of(&self.strip, chosen_item.as_ref())
            })?,
            ..self.clone()
        })
    }

    /// The place of the last frame.
    fn last(&self) -> usize {
        self.strip.frames.len().saturating_sub(1)
    }

    /// The frame a reader of the screen is told of: the chosen one, or the last one.
    fn current(&self) -> &Arc<Frame> {
        match &self.chosen {
            Some(chosen) => self.strip.told_of(chosen).unwrap_or(&chosen.frame),
            None => &self.strip.frames[self.last()],
        }
    }

    /// The frames before the one that is told of, and those after it: the arrow keys and the
    /// buttons go on from it. One that is kept no longer was before them all.
    fn around(&self) -> (Range<usize>, Range<usize>) {
        let count = self.strip.frames.len();
        match &self.chosen {
            None => (0..self.last(), count..count),
            Some(chosen) => match self.strip.place_of(chosen.frame.number) {
                Some(place) => (0..place, place + 1..count),
                None => (0..0, 0..count),
            },
        }
    }

    fn choose(&self, ctx: &mut EventContext<'_>, place: usize) -> Result<(), SignalError> {
        let chosen = self.strip.choose(place.min(self.last()));
        self.desk.look.choose(ctx, chosen.map(ChosenItem::Frame))
    }

    /// The place of the frame next to the one that is told of, if there is one.
    fn beside(&self, way: Way) -> Option<usize> {
        let (mut before, mut after) = self.around();
        match way {
            Way::Back => before.next_back(),
            Way::On => after.next(),
        }
    }

    /// The place of the last late frame before the one that is told of, or of the first one after
    /// it.
    fn next_late(&self, way: Way) -> Option<usize> {
        let (before, mut after) = self.around();
        let is_late = |&place: &usize| self.strip.frames[place].is_late();
        match way {
            // With nothing chosen the last frame itself is not gone by yet.
            Way::Back if self.chosen.is_none() => (0..=self.last()).rev().find(is_late),
            Way::Back => before.rev().find(is_late),
            Way::On => after.find(is_late),
        }
    }

    /// Goes to the next late frame `way`.
    fn go_to_late(&self, ctx: &mut EventContext<'_>, way: Way) -> Result<(), SignalError> {
        let frames = self.now(ctx)?;
        let place = frames.next_late(way);
        place.map_or(Ok(()), |place| frames.choose(ctx, place))
    }
}

impl Along for Frames {
    const LABEL: &'static str = "Frames";
    const IDENTIFIER: &'static str = "frames";
    /// With the marks over the bars and under them.
    const HEIGHT: f64 = 72.0;

    fn told(&self) -> String {
        summary(self.current())
    }

    fn numbers(&self) -> Option<NumericRange> {
        let number = |place: usize| {
            let frame = self.strip.frames.get(place)?;
            Some(as_number(frame.number))
        };
        let (first, last) = (number(0)?, number(self.last())?);
        // The chosen one may be kept no longer.
        let told = as_number(self.current().number).clamp(first, last);
        NumericRange::try_new(told, first, last, 1.0).ok()
    }

    fn has_next(&self, way: Way) -> bool {
        self.beside(way).is_some()
    }

    fn step(&self, ctx: &mut EventContext<'_>, way: Way) -> Result<(), SignalError> {
        let frames = self.now(ctx)?;
        let place = frames.beside(way);
        place.map_or(Ok(()), |place| frames.choose(ctx, place))
    }

    fn go_to_end(&self, ctx: &mut EventContext<'_>, way: Way) -> Result<(), SignalError> {
        let place = match way {
            Way::Back => 0,
            Way::On => self.last(),
        };
        self.choose(ctx, place)
    }

    fn go_to_number(&self, ctx: &mut EventContext<'_>, number: f64) -> Result<(), SignalError> {
        let frames = &self.strip.frames;
        let place = frames.partition_point(|frame| as_number(frame.number) <= number);
        self.choose(ctx, place.saturating_sub(1))
    }

    fn go_to_point(
        &self,
        ctx: &mut EventContext<'_>,
        x: f64,
        width: f64,
    ) -> Result<(), SignalError> {
        let frame_spacing = FrameSpacing::new(width, self.strip.frames.len());
        self.choose(ctx, frame_spacing.nearest_to(x))
    }

    fn point_at(
        &self,
        ctx: &mut EventContext<'_>,
        x: Option<f64>,
        width: f64,
    ) -> Result<(), SignalError> {
        let frame_spacing = FrameSpacing::new(width, self.strip.frames.len());
        let place = x.and_then(|x| frame_spacing.place_at(x));
        let frame = place.and_then(|place| self.strip.frames.get(place));
        self.pointed
            .set_if_changed(ctx, frame.map(|frame| frame.number))?;
        Ok(())
    }
}

impl StatelessView for Frames {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let inks = Inks::of(&Theme::of(ctx).color_scheme);
        let pointed = self.pointed.get(ctx);
        let (kept, chosen) = (self.strip.clone(), self.chosen.clone());
        strip(self, &self.focus, move |_width| Bars {
            strip: kept.clone(),
            chosen: chosen.as_ref().map(|chosen| chosen.frame.number),
            pointed,
            inks,
        })
    }
}

/// The number of a frame, as assistive technology is told it.
#[expect(
    clippy::cast_precision_loss,
    reason = "an app would show frames for two million years at 120 a second"
)]
const fn as_number(frame: u64) -> f64 {
    frame as f64
}

/// Where the frames are drawn: the last one at the right end, each as wide as the others.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FrameSpacing {
    width: f64,
    count: usize,
    /// From one frame to the next.
    pitch: f64,
}

impl FrameSpacing {
    /// `count` frames in a room of `width`, wide enough for as many as are kept where it can be.
    fn new(width: f64, count: usize) -> Self {
        Self {
            width,
            count,
            pitch: (width / places(KEPT)).floor().clamp(1.0, WIDEST),
        }
    }

    /// The left end of the frame at `place`.
    fn left(self, place: usize) -> f64 {
        self.width - places(self.count - place) * self.pitch
    }

    /// The place of the frame that is drawn at `x`.
    fn place_at(self, x: f64) -> Option<usize> {
        let from_the_end = ((self.width - x) / self.pitch).ceil();
        (1..=self.count)
            .find(|&back| places(back) >= from_the_end)
            .filter(|_| x < self.width)
            .map(|back| self.count - back)
    }

    /// The place of the frame that is the nearest to `x`.
    fn nearest_to(self, x: f64) -> usize {
        self.place_at(x)
            .unwrap_or(if x < self.width { 0 } else { self.count - 1 })
    }
}

/// `count`, which is [`KEPT`] at most, as a length is reckoned from it.
#[expect(clippy::cast_precision_loss, reason = "a few hundred")]
const fn places(count: usize) -> f64 {
    count as f64
}

/// Draws the frames.
#[derive(Debug, PartialEq)]
struct Bars {
    strip: Strip,
    chosen: Option<u64>,
    pointed: Option<u64>,
    inks: Inks,
}

impl CustomPainter for Bars {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let frame_spacing = FrameSpacing::new(size.width, self.strip.frames.len());
        let scale = Scale {
            floor: size.height - MARKS,
            height: size.height - 2.0 * MARKS,
            full_us: self
                .strip
                .period_us()
                .unwrap_or(USUAL_PERIOD_US)
                .saturating_mul(2),
        };
        if let Some(period) = self.strip.period_us() {
            let y = scale.top_of(period);
            let line = Paint::stroke(self.inks.line.with_opacity(0.6), 1.0);
            let mut x = 0.0;
            while x < size.width {
                let to = Point::new((x + DASH).min(size.width), y);
                ctx.canvas().draw_line(Point::new(x, y), to, &line);
                x += DASH + DASH_GAP;
            }
        }
        for (place, frame) in self.strip.frames.iter().enumerate() {
            let left = frame_spacing.left(place);
            if left >= 0.0 {
                self.draw(ctx, frame, left, frame_spacing.pitch, scale);
            }
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

/// How long a dash of the display's line is, and the gap after it.
const DASH: f64 = 6.0;
const DASH_GAP: f64 = 4.0;

/// How high a time is drawn: a bar twice as long as the display shows a frame is cut off at the
/// top, and its frame says how long it was.
#[derive(Debug, Clone, Copy)]
struct Scale {
    floor: f64,
    height: f64,
    full_us: u64,
}

impl Scale {
    /// Where a bar of `us` microseconds has its top.
    #[expect(clippy::cast_precision_loss, reason = "a length on the screen")]
    fn top_of(self, us: u64) -> f64 {
        let part = us as f64 / self.full_us.max(1) as f64;
        self.floor - part.min(1.0) * self.height
    }
}

impl Bars {
    /// Draws `frame` from `left`, `pitch` wide with the gap after it.
    fn draw(
        &self,
        ctx: &mut CustomPaintContext<'_>,
        frame: &Frame,
        left: f64,
        pitch: f64,
        scale: Scale,
    ) {
        let inks = &self.inks;
        let height = ctx.size().height;
        let ground = if self.chosen == Some(frame.number) {
            Some(inks.chosen)
        } else if self.pointed == Some(frame.number) {
            Some(inks.pointed)
        } else {
            None
        };
        if let Some(ground) = ground {
            // Seen also where a frame is a pixel wide.
            let wide = pitch.max(3.0);
            let at = Rect::from_ltwh(left - (wide - pitch) / 2.0, 0.0, wide, height);
            ctx.canvas().draw_rect(at, &Paint::fill(ground));
        }
        let wide = (pitch - 1.0).max(1.0);
        // One that never reached the screen is there, and pale.
        let shade = |color: Color| {
            if frame.presented {
                color
            } else {
                color.with_opacity(0.4)
            }
        };
        let mut below = 0_u64;
        for (part_us, ink) in parts(frame, inks) {
            let above = below.saturating_add(part_us);
            let (bottom, top) = (scale.top_of(below), scale.top_of(above));
            below = above;
            if bottom > top {
                let part = Rect::from_ltwh(left, top, wide, bottom - top);
                ctx.canvas().draw_rect(part, &Paint::fill(shade(ink)));
            }
        }
        // What took no time to speak of is a frame still.
        if scale.floor - scale.top_of(below) < 1.0 {
            let trace = Rect::from_ltwh(left, scale.floor - 1.0, wide, 1.0);
            ctx.canvas()
                .draw_rect(trace, &Paint::fill(shade(inks.rest)));
        }
        let middle = left + wide / 2.0;
        if frame.is_late() {
            let mark = Point::new(middle, MARKS / 2.0);
            ctx.canvas().draw_circle(mark, 2.0, &Paint::fill(inks.late));
        }
        if frame.has_input() {
            let mark = Point::new(middle, height - MARKS / 2.0);
            ctx.canvas().draw_circle(mark, 1.5, &Paint::fill(inks.line));
        }
    }
}

/// The parts of `frame` from the first to the last, each with its colour: its own work, then its
/// raster's without the present, then what the GPU took.
fn parts(frame: &Frame, inks: &Inks) -> [(u64, Color); 6] {
    let work = frame.work;
    let own = |part: fn(FrameWork) -> u64| work.map_or(0, part);
    [
        (own(|work| work.build_us), inks.build),
        (own(|work| work.layout_us), inks.layout),
        (own(|work| work.paint_us), inks.paint),
        (own(rest_us), inks.rest),
        (frame.raster.map_or(0, raster_work_us), inks.raster),
        (frame.gpu_us.unwrap_or(0), inks.gpu),
    ]
}

/// What the colours and the marks mean, the frame that is pointed at or chosen in words, and the
/// way from one late frame to the next.
#[derive(Clone, PartialEq, StatelessView)]
struct Legend(Frames);

impl StatelessView for Legend {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let Self(frames) = self;
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let inks = Inks::of(colors);
        let small = |color| TextStyle::new().with_font_size(12.0).with_color(color);
        let mut parts: Vec<BoxedView> = Vec::new();
        let marks = [
            ("Build", inks.build, Size::new(8.0, 8.0)),
            ("Layout", inks.layout, Size::new(8.0, 8.0)),
            ("Paint", inks.paint, Size::new(8.0, 8.0)),
            ("Rest", inks.rest, Size::new(8.0, 8.0)),
            ("Raster", inks.raster, Size::new(8.0, 8.0)),
            ("GPU", inks.gpu, Size::new(8.0, 8.0)),
            ("Late", inks.late, Size::new(4.0, 4.0)),
            ("Input", inks.line, Size::new(3.0, 3.0)),
        ];
        let explained = |color, mark: Size, name: String| {
            let mark = ColoredBox::new(color).child(SizedBox::new(mark.width, mark.height));
            Row::new((
                mark,
                Text::new(name).style(small(colors.on_surface_variant)),
            ))
            .spacing(4.0)
            .main_axis_size(MainAxisSize::Min)
            .boxed()
        };
        for (name, color, mark) in marks {
            parts.push(explained(color, mark, name.to_owned()));
        }
        if let Some(period) = frames.strip.period_us() {
            let line = Size::new(DASH, 1.0);
            parts.push(explained(
                inks.line,
                line,
                format!("{} a frame", ms(period)),
            ));
        }
        let pointed = frames.pointed.get(ctx).and_then(|number| {
            let place = frames.strip.place_of(number)?;
            frames.strip.frames.get(place)
        });
        let chosen = frames.chosen.is_some().then(|| frames.current());
        let told = pointed.or(chosen);
        let late = frames.strip.frames.iter().filter(|frame| frame.is_late());
        // The strip tells of a frame itself.
        let is_said = told.is_some();
        let told = match told {
            Some(frame) => summary(frame),
            None => format!("{} of {} late", late.count(), frames.strip.frames.len()),
        };
        let told = Text::new(told)
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis)
            .style(small(colors.on_surface));
        let told = ExcludeSemantics::new().excluding(is_said).child(told);
        parts.push(Expanded::new(Align::new(Alignment::CENTER_RIGHT).child(told)).boxed());
        for (way, name) in [(Way::Back, "Previous late"), (Way::On, "Next late")] {
            let go = frames.next_late(way).map(|_| {
                let frames = frames.clone();
                move |ctx: &mut EventContext<'_>| frames.go_to_late(ctx, way)
            });
            parts.push(leap(name, colors, go));
        }
        Row::new(parts)
            .spacing(12.0)
            .cross_axis_alignment(CrossAxisAlignment::Center)
    }
}

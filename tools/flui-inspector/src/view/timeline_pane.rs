//! The app's last frames as a strip of bars: how long each took, which came late, and which an
//! input led to. A click on one tells the rest of it.

use std::any::Any;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use flui::geometry::{Offset, Point, Rect, Size};
use flui::interaction::{
    FocusNode, Key, KeyEvent, KeyEventResult, KeyState, NamedKey, PointerDispatch, PointerEventExt,
    TapUpDetails,
};
use flui::painting::paint::Paint;
use flui::painting::typography::{TextOverflow, TextStyle};
use flui::painting::{CustomPaintContext, CustomPainter};
use flui::prelude::*;
use flui::semantics::NumericRange;
use flui::view::SignalError;
use flui::widgets::{DragSlot, ExcludeSemantics, Focus, FocusRing};
use flui_driver::protocol::events::FrameWork;

use super::Notice;
use crate::desk::{Chosen, Desk};
use crate::facts::frame::{ms, rest_us, summary};
use crate::timeline::{ChosenFrame, Frame, KEPT, Strip};

/// How high the bars are, with the marks over and under them.
const BARS: f64 = 72.0;

/// How high the marks over the bars are, and those under them.
const MARKS: f64 = 8.0;

/// How wide a frame is at most, with the gap before the next one.
const WIDEST: f64 = 7.0;

/// How long a frame is that reaches half the height where the display's rate is not known.
const USUAL_PERIOD_US: u64 = 16_667;

/// The colours of the strip.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Inks {
    build: Color,
    layout: Color,
    paint: Color,
    rest: Color,
    late: Color,
    /// The marks of the inputs and the line of the display.
    line: Color,
    /// The ground under the frame that is chosen.
    chosen: Color,
    /// The ground under the frame that is pointed at.
    pointed: Color,
}

impl Inks {
    /// The three phases are told apart in every kind of colour vision, on the light surface and
    /// on the dark one.
    fn of(colors: &ColorScheme) -> Self {
        let (build, layout, paint) = match colors.brightness {
            Brightness::Light => (0xFF25_7DE0, 0xFFF4_7230, 0xFF00_B894),
            Brightness::Dark => (0xFF33_8CED, 0xFFE7_6624, 0xFF00_A888),
        };
        Self {
            build: Color::from_argb(build),
            layout: Color::from_argb(layout),
            paint: Color::from_argb(paint),
            rest: colors.outline,
            late: colors.error,
            line: colors.on_surface_variant,
            chosen: colors.primary.with_opacity(0.3),
            pointed: colors.primary.with_opacity(0.12),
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
            return SizedBox::height(BARS + 24.0)
                .child(Notice::new(
                    "The app's frames appear here as it shows them.",
                ))
                .boxed();
        };
        let chosen = desk.chosen.with(ctx, |chosen| match chosen {
            Some(Chosen::Frame(chosen)) if chosen.stage == strip.stage => Some(chosen.clone()),
            _ => None,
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
    /// The place of the last frame.
    fn last(&self) -> usize {
        self.strip.frames.len().saturating_sub(1)
    }

    /// The frame a reader of the screen is told of: the chosen one, or the last one.
    fn told(&self) -> &Arc<Frame> {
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
        self.desk.choose(ctx, chosen.map(Chosen::Frame))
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

    /// Goes to the frame that `event` means, if it means one.
    fn press(&self, ctx: &mut EventContext<'_>, event: &KeyEvent) -> KeyEventResult {
        if !matches!(event.state, KeyState::Down(_)) || !event.modifiers.is_empty() {
            return KeyEventResult::Ignored;
        }
        let place = match event.key {
            Key::Named(NamedKey::ArrowLeft) => self.beside(Way::Back),
            Key::Named(NamedKey::ArrowRight) => self.beside(Way::On),
            Key::Named(NamedKey::Home) => Some(0),
            Key::Named(NamedKey::End) => Some(self.last()),
            _ => return KeyEventResult::Ignored,
        };
        if let Some(place) = place {
            // Refused only once the pane has gone, and its frames with it.
            let _ = self.choose(ctx, place);
        }
        KeyEventResult::Handled
    }

    /// The bars as wide as `spread` has them, and what a pointer does to them.
    fn bars(&self, spread: Spread, inks: Inks, pointed: Option<u64>) -> impl IntoView + use<> {
        let hover = {
            let frames = self.clone();
            move |ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
                let at = dispatch.local.position();
                let place = at.and_then(|at| spread.place_at(at.dx));
                let frame = place.and_then(|place| frames.strip.frames.get(place));
                frames
                    .pointed
                    .set_if_changed(ctx, frame.map(|frame| frame.number))?;
                Ok::<_, SignalError>(())
            }
        };
        let pointed_at = self.pointed;
        let leave = move |ctx: &mut EventContext<'_>, _, _| pointed_at.set_if_changed(ctx, None);
        let choose = {
            let frames = self.clone();
            move |ctx: &mut EventContext<'_>, at: Offset| {
                let _ = frames.focus.request_focus();
                frames.choose(ctx, spread.nearest_to(at.dx))
            }
        };
        let (tap, start, update) = (choose.clone(), choose.clone(), choose);
        let bars = CustomPaint::new()
            .painter(Bars {
                strip: self.strip.clone(),
                chosen: self.chosen.as_ref().map(|chosen| chosen.frame.number),
                pointed,
                inks,
            })
            .size(Size::new(spread.width, BARS));
        MouseRegion::new().on_exit(leave).child(
            Listener::new().on_pointer_hover(hover).child(
                GestureDetector::new()
                    .on_tap_up(move |ctx, details: TapUpDetails| tap(ctx, details.local_position))
                    .drag(
                        DragSlot::horizontal()
                            .on_start(move |ctx, details| start(ctx, details.local_position))
                            .on_update(move |ctx, details| update(ctx, details.local_position)),
                    )
                    .child(RepaintBoundary::new().child(bars)),
            ),
        )
    }
}

/// Which way the late frames are gone through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Back,
    On,
}

impl StatelessView for Frames {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let inks = Inks::of(&Theme::of(ctx).color_scheme);
        let pointed = self.pointed.get(ctx);
        let count = self.strip.frames.len();
        let frames = self.clone();
        let bars = LayoutBuilder::new(move |_ctx, room| {
            let spread = Spread::new(room.max_width, count);
            frames.bars(spread, inks, pointed)
        });
        let mut semantics = Semantics::new()
            .label("Frames")
            .identifier("frames")
            .value(summary(self.told()));
        let step = |place: usize| {
            let frames = self.clone();
            move |ctx: &mut EventContext<'_>| frames.choose(ctx, place)
        };
        if let Some(place) = self.beside(Way::Back) {
            semantics = semantics.on_decrement(step(place));
        }
        if let Some(place) = self.beside(Way::On) {
            semantics = semantics.on_increment(step(place));
        }
        if let Some(range) = self.numbers() {
            let frames = self.clone();
            semantics = semantics
                .numeric_range(range)
                .on_set_numeric_value(move |ctx, number| {
                    let place = frames
                        .strip
                        .frames
                        .partition_point(|frame| as_number(frame.number) <= number);
                    frames.choose(ctx, place.saturating_sub(1))
                });
        }
        let keys = self.clone();
        semantics.child(
            Focus::new(FocusRing::new(bars))
                .focus_node(Rc::clone(&self.focus))
                .on_key_event(move |ctx, event| keys.press(ctx, event)),
        )
    }
}

impl Frames {
    /// The numbers of the frames as a reader of the screen steps through them.
    fn numbers(&self) -> Option<NumericRange> {
        let number = |place: usize| {
            self.strip
                .frames
                .get(place)
                .map(|frame| as_number(frame.number))
        };
        let (first, last) = (number(0)?, number(self.last())?);
        let told = as_number(self.told().number).clamp(first, last);
        NumericRange::try_new(told, first, last, 1.0).ok()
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
struct Spread {
    width: f64,
    count: usize,
    /// From one frame to the next.
    pitch: f64,
}

impl Spread {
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
        let spread = Spread::new(size.width, self.strip.frames.len());
        let scale = Scale {
            floor: size.height - MARKS,
            height: size.height - 2.0 * MARKS,
            full_us: period_us(&self.strip)
                .unwrap_or(USUAL_PERIOD_US)
                .saturating_mul(2),
        };
        if let Some(period) = period_us(&self.strip) {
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
            let left = spread.left(place);
            if left >= 0.0 {
                self.draw(ctx, frame, left, spread.pitch, scale);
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
        for (part_us, ink) in frame
            .work
            .map_or([(0, inks.rest); 4], |work| parts(work, inks))
        {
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

/// The parts of `work` from the first to the last, each with its colour.
fn parts(work: FrameWork, inks: &Inks) -> [(u64, Color); 4] {
    [
        (work.build_us, inks.build),
        (work.layout_us, inks.layout),
        (work.paint_us, inks.paint),
        (rest_us(work), inks.rest),
    ]
}

/// How long the display shows a frame, as the last frame that knows it says.
fn period_us(strip: &Strip) -> Option<u64> {
    let mut last = strip.frames.iter().rev();
    last.find_map(|frame| frame.work?.period_us)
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
        if let Some(period) = period_us(&frames.strip) {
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
        let chosen = frames.chosen.is_some().then(|| frames.told());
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
            let place = frames.next_late(way);
            let ink = if place.is_some() {
                colors.primary
            } else {
                colors.on_surface_variant
            };
            let mut button = RawButton::new(Text::new(name).style(small(ink))).identifier(name);
            if let Some(place) = place {
                let frames = frames.clone();
                button = button.on_pressed(move |ctx| frames.choose(ctx, place));
            }
            parts.push(button.boxed());
        }
        Row::new(parts)
            .spacing(12.0)
            .cross_axis_alignment(CrossAxisAlignment::Center)
    }
}

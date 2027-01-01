//! The colour a [`DefaultTextStyle`] or an [`IconTheme`] reads at paint (ADR-0423 §4): a change of
//! its source repaints the text and the icons that name no colour, and builds, lays out and shapes
//! nothing.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::ConstantAnimation;
use flui_foundation::geometry::Size;
use flui_objects::{MainAxisSize, RenderParagraph};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_painting::typography::{InlineSpan, TextOverflow, TextSpan, TextStyle};
use flui_painting::{PaintRecord, PaintSource, PaintValue, RecordField};
use flui_testing::scenario::Tester;
use flui_view::prelude::*;
use flui_widgets::{
    AnimatedDefaultTextStyle, AnimatedIcon, AnimatedIconData, Column, DefaultTextLimits,
    DefaultTextStyle, Icon, IconCommand, IconData, IconPath, IconTheme, IconThemeData, SizedBox,
    Text,
};

use flui_testing::fixture::Constrain;

type Ink = Rc<PaintSource<(Color,)>>;

const INK: Color = Color::rgb(10, 20, 30);
const NEXT: Color = Color::rgb(200, 100, 50);

/// A square that fills its icon.
const SQUARE: AnimatedIconData = AnimatedIconData::from_static(
    24.0,
    &[0.0, 1.0],
    &[],
    &[IconPath::new(
        &[1.0, 1.0],
        &[
            IconCommand::move_to(&[[0.0, 0.0], [0.0, 0.0]]),
            IconCommand::line_to(&[[24.0, 0.0], [24.0, 0.0]]),
            IconCommand::line_to(&[[24.0, 24.0], [24.0, 24.0]]),
            IconCommand::close(),
        ],
    )],
    false,
);

fn live(ink: &Ink) -> PaintValue<Color> {
    PaintValue::live(Rc::clone(ink), RecordField::<0>)
}

/// The colour of each run of text and of each icon, in the order they are drawn.
fn colors(t: &mut Tester) -> Vec<Color> {
    let commands = t.frame().draw_list();
    let mut colors = Vec::new();
    for command in &commands {
        match &command.op {
            DrawOp::Paragraph {
                paragraph, fill, ..
            } => colors.extend(
                paragraph
                    .runs()
                    .map(|run| run.fill().unwrap_or(fill).color().expect("one colour")),
            ),
            DrawOp::Path { paint, .. } => colors.push(paint.color),
            _ => {}
        }
    }
    colors
}

/// Mounts `view` over a source of [`INK`] and gives the colour of each run of text and of each icon
/// it draws, then the same once the source holds [`NEXT`], holding that the change built and laid
/// out nothing.
fn repainted(view: impl FnOnce(PaintValue<Color>) -> BoxedView) -> [Vec<Color>; 2] {
    let ink: Ink = PaintRecord::source((INK,), ());
    let space = Constrain::loose(Size::new(400.0, 400.0)).child(view(live(&ink)));
    let mut t = Tester::mount(space);
    let before = colors(&mut t);
    let step = t.measure(|t| {
        ink.replace_record((NEXT,));
        ink.notify();
        t.pump();
    });
    let report = step.report().expect("the window is open");
    assert_eq!(report.build.builds_run, 0, "nothing is built");
    assert_eq!(report.pipeline.nodes_laid_out, 0, "nothing is laid out");
    let after = colors(&mut t);
    t.finish();
    [before, after]
}

fn column(children: Vec<BoxedView>) -> Column {
    Column::new(children).main_axis_size(MainAxisSize::Min)
}

/// The text that names no colour takes the live one; a run, a span or an inner default style that
/// names one keeps it, and an inner style without one leaves the text black, as it does a fixed
/// colour.
///
/// Red-check: the default style keeps a fill beside its live colour.
/// ```diff
/// src/text/default_text_style.rs
/// -        self.ambient.style = self.ambient.style.with_fill(None);
/// +        self.ambient.style = self.ambient.style.with_color(Color::RED);
/// ```
#[test]
pub(crate) fn text_that_names_no_colour_repaints_in_the_live_one() {
    let named = |color: Color| TextStyle::new().with_color(color);
    let [before, after] = repainted(|ink| {
        let children = vec![
            Text::new("plain").boxed(),
            Text::new("own").style(named(Color::GREEN)).boxed(),
            Text::rich(TextSpan::styled("span", named(Color::BLUE))).boxed(),
            DefaultTextStyle::new(TextStyle::new(), Text::new("inner")).boxed(),
        ];
        DefaultTextStyle::new(named(Color::RED).with_font_size(20.0), column(children))
            .live_color(ink)
            .boxed()
    });
    assert_eq!(before, [INK, Color::GREEN, Color::BLUE, Color::BLACK]);
    assert_eq!(after, [NEXT, Color::GREEN, Color::BLUE, Color::BLACK]);
}

/// The style that animates carries the live colour, which applies at once.
#[test]
pub(crate) fn an_animated_style_carries_the_live_colour() {
    let [before, after] = repainted(|ink| {
        AnimatedDefaultTextStyle::new(TextStyle::new().with_color(Color::RED), Text::new("title"))
            .live_color(ink)
            .boxed()
    });
    assert_eq!((before, after), (vec![INK], vec![NEXT]));
}

/// Both kinds of icon take the theme's live colour, a glyph with the theme's opacity in it, and one
/// that names its colour keeps it.
///
/// Red-check: an icon of paths hears its progress alone.
/// ```diff
/// src/icon/animated_icon.rs
/// -            Some(color) => Rc::new(EitherOf(progress, color)),
/// +            Some(_) => progress,
/// ```
///
/// Red-check: a glyph's live colour loses the theme's opacity.
/// ```diff
/// src/icon/icon.rs
/// -            icon.set_live_color(self.live_color.clone(), self.opacity);
/// +            icon.set_live_color(self.live_color.clone(), 1.0);
/// ```
#[test]
pub(crate) fn icons_that_name_no_colour_repaint_in_the_live_one() {
    let glyph = || Icon::new(IconData::new(0xe88a).with_font_family("Material Icons"));
    let paths = || AnimatedIcon::new(SQUARE, ConstantAnimation::new(0.0));
    let [before, after] = repainted(|ink| {
        let children = vec![
            glyph().boxed(),
            glyph().color(Color::GREEN).boxed(),
            paths().boxed(),
            paths().color(Color::BLUE).boxed(),
        ];
        let theme = IconThemeData::default().color(ink).opacity(0.5);
        IconTheme::new(theme, column(children)).boxed()
    });
    let half = |color: Color| color.with_opacity(0.5);
    assert_eq!(before, [half(INK), half(Color::GREEN), INK, Color::BLUE]);
    assert_eq!(after, [half(NEXT), half(Color::GREEN), NEXT, Color::BLUE]);
}

/// A colour of the style that the live one replaces is in no run: a change of it animates nothing.
///
/// Red-check: the animated style keeps its fill beside the live colour.
/// ```diff
/// src/text/animated_default_text_style.rs
/// -        self.style = self.style.with_fill(None);
/// ```
#[test]
pub(crate) fn a_replaced_colour_of_an_animated_style_does_not_animate() {
    let ink: Ink = PaintRecord::source((INK,), ());
    let title = |ignored: Color| {
        let style = TextStyle::new().with_color(ignored);
        AnimatedDefaultTextStyle::new(style, Text::new("title")).live_color(live(&ink))
    };
    let mut t = Tester::mount(title(Color::RED));
    t.replace_root(title(Color::GREEN));
    t.pump(); // the first tick would anchor a run
    let step = t.measure(|t| t.pump_for(Duration::from_millis(50)));
    let report = step.report().expect("the window is open");
    assert_eq!(report.build.builds_run, 0, "no tick builds the text anew");
    assert_eq!(colors(&mut t), [INK]);
    t.finish();
}

/// A text in a scope that merges `style` over the one around it. A root that makes an equal one
/// again does not build it: it hears of the scope around it as a dependent alone.
#[derive(Clone, PartialEq, StatelessView)]
struct Merged {
    style: TextStyle,
}

impl StatelessView for Merged {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let text = Text::new("one two three four five six seven");
        DefaultTextStyle::merge(ctx, &self.style, text)
    }
}

/// `style` merged into a scope of the size `around` and the live colour `ink`, one line long.
fn merged_into(around: f64, ink: PaintValue<Color>, style: TextStyle) -> BoxedView {
    let scope = DefaultTextStyle::new(TextStyle::new().with_font_size(around), Merged { style })
        .live_color(ink);
    let limits = DefaultTextLimits::new(1, TextOverflow::Ellipsis, scope);
    SizedBox::new(60.0, 60.0).child(limits).boxed()
}

/// The size of the font of the one text.
fn font_size(t: &mut Tester) -> Option<f64> {
    let sizes = t.frame().read_all::<RenderParagraph, _>(|paragraph| {
        let root = paragraph.painter().text().and_then(InlineSpan::style);
        root.and_then(TextStyle::font_size)
    });
    assert_eq!(sizes.len(), 1, "one text");
    sizes[0].1
}

/// A merged scope takes from the one above what its style leaves unset, the live colour among it,
/// and a colour of its own replaces that one.
///
/// Red-check: a merged scope takes nothing from the one above.
/// ```diff
/// src/text/default_text_style.rs
/// -        let mut ambient = ctx.depend_on::<Self, _>(Self::ambient).unwrap_or_default();
/// +        let _ = ctx;
/// +        let mut ambient = AmbientText::default();
/// ```
#[test]
pub(crate) fn a_merged_scope_keeps_what_its_style_leaves_unset() {
    let [before, after] = repainted(|ink| {
        column(vec![
            merged_into(20.0, ink.clone(), TextStyle::new()),
            merged_into(20.0, ink, TextStyle::new().with_color(Color::RED)),
        ])
        .boxed()
    });
    // One line each and its ellipsis, as the limits above cap them.
    assert_eq!(before, [INK, INK, Color::RED, Color::RED]);
    assert_eq!(after, [NEXT, NEXT, Color::RED, Color::RED]);
}

/// A merged scope follows the one above it where nothing else builds it again, and a text under a
/// colour of its own is not built for another live colour above.
///
/// Red-check: a merged scope reads the one above and does not depend on it.
/// ```diff
/// src/text/default_text_style.rs
/// -        let mut ambient = ctx.depend_on::<Self, _>(Self::ambient).unwrap_or_default();
/// +        let mut ambient = AmbientText::default();
/// +        ctx.get_inherited(std::any::TypeId::of::<Self>(), &mut |scope| {
/// +            if let Some(scope) = scope.downcast_ref::<Self>() {
/// +                ambient = scope.ambient();
/// +            }
/// +        });
/// ```
/// Red-check: a merged scope keeps the live colour above beside a colour of its own.
/// ```diff
/// src/text/default_text_style.rs
/// -            ambient.live_color = None;
/// ```
#[test]
pub(crate) fn a_merged_scope_follows_the_one_above() {
    let ink: Ink = PaintRecord::source((INK,), ());
    let other: Ink = PaintRecord::source((NEXT,), ());
    let mut t = Tester::mount(merged_into(10.0, live(&ink), TextStyle::new()));
    assert_eq!(font_size(&mut t), Some(10.0));
    t.replace_root(merged_into(12.0, live(&ink), TextStyle::new()));
    assert_eq!(font_size(&mut t), Some(12.0));
    t.finish();

    let builds = |style: TextStyle| {
        let mut t = Tester::mount(merged_into(10.0, live(&ink), style.clone()));
        let step = t.measure(|t| t.replace_root(merged_into(10.0, live(&other), style)));
        let report = step.report().expect("the window is open");
        let builds = report.build.builds_run;
        t.finish();
        builds
    };
    let follows = builds(TextStyle::new());
    let names_its_own = builds(TextStyle::new().with_color(Color::RED));
    assert_eq!(names_its_own + 1, follows, "the text is not built");
}

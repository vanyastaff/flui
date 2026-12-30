//! [`Localizations`] lookups against a mounted tree. The scope's notification
//! predicate, construction guards and root panic paths stay unit tests in
//! `src/localization/localizations.rs`.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_interaction::focus::FocusNode;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_painting::typography::{TextLanguage, TextSpan, TextStyle};
use flui_painting::{DrawOp, TextConstraints, TextPainter};
use flui_platform::Locale;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_testing::scenario::Tester;
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{
    BoxedLocalizationsDelegate, Directionality, GlobalWidgetsLocalizationsDelegate, Localizations,
};
use flui_widgets::{
    Column, CustomPaint, EditableText, RepaintBoundary, RichText, Semantics, SizedBox, Text,
    TextEditingController,
};

use crate::common::harness::mount;

// `Localizations::of`/`locale_of`'s no-ancestor panic path is
// deliberately not exercised via `mount` + `#[should_panic]`: a panic
// inside `build()` is caught by the framework's build-error boundary
// (an `ErrorView` is substituted) rather than unwinding out to the test
// — the same limitation `tests/theme.rs` documents for `Theme::of`. The
// success and `None` paths below are what a mounted tree can actually
// observe; the root panic paths are unit tests beside the source.

/// A boxed probe closure a [`Capture`] runs against its live
/// `BuildContext` during `build()`.
type ReadFn<T> = Arc<dyn Fn(&dyn BuildContext) -> T + Send + Sync>;

/// Captures whatever a probe closure computes from a live `BuildContext`
/// during `build()`, once. Generic over the captured type so each test
/// below states only what it reads, not a bespoke probe widget.
#[derive(Clone, StatelessView)]
struct Capture<T: Clone + Send + Sync + 'static> {
    read: ReadFn<T>,
    captured: Rc<RefCell<Option<T>>>,
}

impl<T: Clone + Send + Sync + 'static> fmt::Debug for Capture<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Capture").finish_non_exhaustive()
    }
}

impl<T: Clone + Send + Sync + 'static> StatelessView for Capture<T> {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        *self.captured.borrow_mut() = Some((self.read)(ctx));
        SizedBox::shrink()
    }
}

fn capture<T: Clone + Send + Sync + 'static>(
    read: impl Fn(&dyn BuildContext) -> T + Send + Sync + 'static,
) -> (Capture<T>, Rc<RefCell<Option<T>>>) {
    let captured = Rc::new(RefCell::new(None));
    (
        Capture {
            read: Arc::new(read),
            captured: Rc::clone(&captured),
        },
        captured,
    )
}

/// The global delegate is what makes a right-to-left locale's subtree
/// right-to-left: `Localizations` wraps its child in the `Directionality`
/// its widgets resource names, and `GlobalWidgetsLocalizationsDelegate`
/// resolves `ar` to RTL where the default delegate is always LTR.
pub(crate) fn the_global_delegate_makes_an_rtl_locale_subtree_rtl() {
    let (probe, captured) = capture(Directionality::of);
    let _harness = mount(
        Localizations::new(
            Locale::try_new("ar", None::<&str>).expect("valid Arabic locale"),
            vec![BoxedLocalizationsDelegate::new(
                GlobalWidgetsLocalizationsDelegate,
            )],
            probe,
        )
        .boxed(),
    );
    assert_eq!(captured.borrow().clone(), Some(TextDirection::Rtl));
}

/// Counts its builds, and reads the ambient direction in each.
#[derive(Clone, StatelessView)]
struct DirectionReader {
    builds: Rc<Cell<u32>>,
}

impl StatelessView for DirectionReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        let _ = Directionality::of(ctx);
        SizedBox::shrink()
    }
}

/// `child` under the localizations of `locale`.
fn localized(locale: &str, child: &BoxedView) -> Localizations {
    Localizations::new(
        Locale::try_new(locale, None::<&str>).expect("a valid locale"),
        vec![BoxedLocalizationsDelegate::new(
            GlobalWidgetsLocalizationsDelegate,
        )],
        child.clone(),
    )
}

/// The glyphs of every paragraph on the screen.
fn glyphs_drawn(t: &mut Tester) -> Vec<u16> {
    let mut glyphs = Vec::new();
    for command in t.frame().draw_list() {
        if let DrawOp::Paragraph { paragraph, .. } = command.op {
            for run in paragraph.runs() {
                glyphs.extend(run.glyphs().iter().map(|glyph| glyph.id));
            }
        }
    }
    glyphs
}

/// A text and a field are drawn in the forms of the application's locale, and in those of another
/// once it changes: with nothing between, under a `Directionality` of the application's own and
/// with a direction of their own. What reads the direction alone is not built again for that.
pub(crate) fn texts_are_drawn_in_the_language_of_the_locale() {
    // Roboto draws the cedilla of Turkish as a comma in Romanian.
    let cedilla = || TextStyle::new().with_font_family("Roboto");
    let field = || {
        let controller = TextEditingController::with_text("\u{15f}");
        let focus = FocusNode::with_debug_label("a field");
        let field = EditableText::new(controller, focus).text_style(cedilla());
        Semantics::new().label("Name").child(field)
    };
    let span = || TextSpan::styled("\u{15f}", cedilla());
    let ltr = TextDirection::Ltr;
    let cases = [
        ("a Text", Text::new("\u{15f}").style(cedilla()).boxed()),
        ("a RichText", RichText::new(span()).boxed()),
        (
            "a RichText with a direction",
            RichText::new(span()).direction(ltr).boxed(),
        ),
        (
            "a RichText under a Directionality",
            Directionality::new(ltr, RichText::new(span())).boxed(),
        ),
        ("a field", field().boxed()),
        (
            "a field under a Directionality",
            Directionality::new(ltr, field()).boxed(),
        ),
    ];
    for (name, text) in cases {
        let builds = Rc::new(Cell::new(0));
        let reader = DirectionReader {
            builds: Rc::clone(&builds),
        };
        // One child for every locale, so that a text is reached by what it depends on.
        let child = Column::new((reader, text)).boxed();
        let mut t = Tester::mount(localized("tr", &child));
        let turkish = glyphs_drawn(&mut t);
        assert_eq!(turkish.len(), 1, "{name}");
        assert_eq!(builds.get(), 1, "{name}");

        t.replace_root(localized("ro", &child));
        let romanian = glyphs_drawn(&mut t);
        assert_eq!(romanian.len(), 1, "{name}");
        assert_ne!(romanian, turkish, "{name}: the locale turned Romanian");
        assert_eq!(
            builds.get(),
            1,
            "{name}: a language is no news to a direction"
        );

        t.replace_root(localized("ar", &child));
        assert_eq!(
            glyphs_drawn(&mut t),
            turkish,
            "{name}: Arabic names no such form"
        );
        assert_eq!(builds.get(), 2, "{name}: the direction turned");
        t.finish();

        let mut t = Tester::mount(localized("ro", &child));
        assert_eq!(
            glyphs_drawn(&mut t),
            romanian,
            "{name}: mounted in Romanian"
        );
        t.finish();
    }
}

/// What a [`CustomPainter`] writes is in the language of the locale too, at once after a change of
/// it, and a style's own holds. A painter that writes nothing is not called again for a language.
///
/// Red-check: `CustomPaint` tells its painters no language:
///
/// ```diff
/// src/paint/custom_paint.rs
/// -        .language(language)
/// +        .language(language.filter(|_| false))
/// ```
pub(crate) fn a_custom_painter_writes_in_the_language_of_the_locale() {
    #[derive(Debug)]
    struct Letter {
        own: Option<TextLanguage>,
    }

    impl CustomPainter for Letter {
        fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
            let mut style = TextStyle::new().with_font_family("Roboto");
            if let Some(own) = self.own {
                style = style.with_language(own);
            }
            let mut letter = TextPainter::new()
                .with_text(TextSpan::styled("\u{15f}", style))
                .with_text_direction(TextDirection::Ltr);
            ctx.text()
                .expect("a paint lends the text context")
                .measurement()
                .layout(&mut letter, TextConstraints::of_width(0.0, 100.0))
                .expect("one letter lays out");
            letter.paint(ctx.canvas(), Offset::ZERO);
        }

        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
    }

    /// Writes nothing and says so, and counts its paints and how often it is asked, once for each
    /// configuration of its box and once for each paint.
    #[derive(Debug)]
    struct Fill {
        paints: Rc<Cell<u32>>,
        asked: Rc<Cell<u32>>,
    }

    impl CustomPainter for Fill {
        fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
            self.paints.set(self.paints.get() + 1);
            let area = Rect::from_origin_size(Point::ZERO, ctx.size());
            ctx.canvas().draw_rect(area, &Paint::fill(Color::RED));
        }

        fn writes_text(&self) -> bool {
            self.asked.set(self.asked.get() + 1);
            false
        }

        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
    }

    let turkish = "tr".parse::<TextLanguage>().expect("a language");
    let (fills, asked) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let letter = |own| {
        CustomPaint::new()
            .painter(Letter { own })
            .size(Size::new(20.0, 20.0))
    };
    let fill = CustomPaint::new()
        .painter(Fill {
            paints: Rc::clone(&fills),
            asked: Rc::clone(&asked),
        })
        .size(Size::new(20.0, 20.0));
    let child = Column::new((
        letter(None),
        letter(Some(turkish)),
        RepaintBoundary::new().child(fill),
    ))
    .boxed();
    let mut t = Tester::mount(localized("tr", &child));
    let forms = glyphs_drawn(&mut t);
    assert_eq!(forms.len(), 2);
    let cedilla = forms[0];
    assert_eq!(forms[1], cedilla);
    assert_eq!(fills.get(), 1);

    let configured = asked.get();
    t.replace_root(localized("ro", &child));
    let forms = glyphs_drawn(&mut t);
    assert_ne!(forms[0], cedilla, "the locale turned Romanian");
    assert_eq!(forms[1], cedilla, "the style's own language holds");
    assert_eq!(
        fills.get(),
        1,
        "a language is no news to a painter that writes nothing"
    );
    assert_eq!(asked.get(), configured, "its box depends on no locale");
    let comma = forms[0];
    t.finish();

    let mut t = Tester::mount(localized("ro", &child));
    assert_eq!(
        glyphs_drawn(&mut t),
        [comma, cedilla],
        "mounted in Romanian"
    );
    t.finish();
}

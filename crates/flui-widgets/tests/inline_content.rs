//! Widgets among the words of a [`Text`] and a [`RichText`] (ADR-0452 §6 to §8): what
//! [`InlineContentBuilder`] pairs, where the widgets are laid out, read and tapped, and which
//! state outlives a change of the text around them.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::geometry::{Rect, Size};
use flui_objects::{RenderDecoratedBox, RenderParagraph};
use flui_painting::styling::Color;
use flui_painting::typography::{
    FontWeight, InlineSpan, PlaceholderAlignment, PlaceholderSpan, TextOverflow, TextSpan,
    TextStyle,
};
use flui_platform::{Cursor, CursorIcon, SystemPreferences};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::tree::ElementId;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::matcher::exists;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{HeldPointer, Tester, find};
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    ColoredBox, Column, GestureDetector, InlineContent, InlineContentBuilder, RichText, SizedBox,
    Text,
};

/// `text` in a window with room for one line.
fn mounted(text: impl IntoView) -> Tester {
    Tester::mount(Constrain::loose(Size::new(700.0, 400.0)).child(text))
}

/// The box of the paragraph that shows `words` in the window.
fn paragraph_box(t: &mut Tester, words: &str) -> Rect<f64> {
    crate::common::paragraphs::paragraph_with(t, words).rect
}

/// The names assistive technology reads below the window, in reading order.
fn read(t: &mut Tester) -> Vec<String> {
    let tree = t.snapshot();
    nodes_below_window(&tree)
        .into_iter()
        .filter_map(|node| node.name.clone())
        .collect()
}

/// The node that reads `name`.
fn node(t: &mut Tester, name: &str) -> ElementId {
    t.read(&find::text(name)).id
}

/// A widget nested in a styled span is laid out in the text: after the words before it and before
/// the words after it, on their line, through either widget that shows a span tree.
#[test]
fn a_widget_nested_in_a_styled_span_is_laid_out_in_the_text() {
    let content = || {
        let bold = TextStyle::new().with_font_weight(FontWeight::BOLD);
        InlineContentBuilder::new()
            .text("one ")
            .styled(bold, |bold| {
                bold.text("two ")
                    .widget(SizedBox::new(60.0, 20.0).child(ColoredBox::new(Color::GREEN)))
                    .text(" three");
            })
            .text(" four")
            .build()
    };
    for (name, text) in [
        ("Text::rich", Text::rich(content()).boxed()),
        ("RichText", RichText::new(content()).boxed()),
    ] {
        let mut t = mounted(text);
        let host = paragraph_box(&mut t, "one");
        // The widget's character is the plain text's byte 8.
        let read = t
            .frame()
            .read_all::<RenderParagraph, _>(|paragraph: &RenderParagraph| {
                let of = |start, end| {
                    let boxes = paragraph.painter().boxes_for_selection(start, end);
                    boxes.first().map(|text_box| text_box.rect)
                };
                (of(0, 8), of(11, 17))
            });
        let (before, after) = read[0].1;
        let (before, after) = (before.expect("glyphs"), after.expect("glyphs"));
        let chip = t
            .frame()
            .only::<Mounted<RenderDecoratedBox>>()
            .expect("the widget is mounted")
            .rect()
            .expect("the widget is placed");
        assert_eq!((chip.width(), chip.height()), (60.0, 20.0), "{name}");
        let left = chip.left() - host.left();
        assert!(
            left >= before.right() - 0.5 && left + 60.0 <= after.left() + 0.5,
            "{name}: between its words: {before:?}, {chip:?}, {after:?}"
        );
        assert!(
            chip.top() >= host.top() - 0.5 && chip.bottom() <= host.bottom() + 0.5,
            "{name}: on their line: {host:?}, {chip:?}"
        );
        t.finish();
    }
}

/// Text inside an inline widget grows with the system's text scale once, as the same text does
/// anywhere else.
#[test]
fn text_inside_an_inline_widget_is_scaled_once() {
    let line = |inner: &str| {
        Text::rich(
            InlineContentBuilder::new()
                .text("words ")
                .widget(Text::new(inner))
                .build(),
        )
    };
    let mut t = mounted(Column::new((line("nested"), Text::new("Nested"))));
    for scale in [1.0, 2.0] {
        t.platform().set_system_preferences(
            SystemPreferences::default()
                .with_text_scale(scale)
                .expect("supported scale"),
        );
        t.pump();
        let nested = paragraph_box(&mut t, "nested");
        let alone = paragraph_box(&mut t, "Nested");
        assert!(
            (nested.height() - alone.height()).abs() < 0.01,
            "at {scale}: {nested:?} against {alone:?}"
        );
    }
    t.finish();
}

/// A widget's text is read between the words around it, in the order of the sentence, and no
/// object replacement character is.
#[test]
fn an_inline_widget_is_read_where_it_stands() {
    let mut t = mounted(Text::rich(
        InlineContentBuilder::new()
            .text("Signed by ")
            .widget(Text::new("Ada"))
            .text(" and ")
            .widget(Text::new("Grace"))
            .text(" today")
            .build(),
    ));
    assert_eq!(
        read(&mut t),
        ["Signed by ", "Ada", " and ", "Grace", " today"]
    );
    t.finish();
}

/// A widget that publishes no node moves no other's: each text is read at its own widget.
#[test]
fn an_inline_widget_without_semantics_leaves_the_others_nodes_in_place() {
    let mut t = mounted(Text::rich(
        InlineContentBuilder::new()
            .widget(SizedBox::new(10.0, 10.0))
            .text("one ")
            .widget(Text::new("Ada"))
            .text(" two ")
            .widget(SizedBox::new(10.0, 10.0))
            .text(" three ")
            .widget(Text::new("Grace"))
            .build(),
    ));
    assert_eq!(read(&mut t), ["one ", "Ada", " two ", " three ", "Grace"]);
    for name in ["Ada", "Grace"] {
        let laid_out = paragraph_box(&mut t, name);
        let read = t.rect(&find::text(name));
        assert!(
            (read.x - laid_out.left()).abs() < 0.5 && (read.width - laid_out.width()).abs() < 0.5,
            "{name} is read over its own box: {read:?}, {laid_out:?}"
        );
    }
    t.finish();
}

/// The first widget a text gains leaves the node of each piece before it where it was.
#[test]
fn a_first_inline_widget_keeps_the_identity_of_the_regions_before_it() {
    let text = |build: &dyn Fn(&mut InlineContentBuilder)| {
        let mut content = InlineContentBuilder::new();
        content
            .text("see ")
            .span(TextSpan::new("terms").with_link("app://terms"))
            .text(" now");
        build(&mut content);
        Text::rich(content.build()).on_link(|_ctx, _link| {})
    };
    let mut t = mounted(text(&|_content| {}));
    let pieces = ["see ", "terms", " now"];
    let before = pieces.map(|piece| node(&mut t, piece));

    t.replace_root(
        Constrain::loose(Size::new(700.0, 400.0)).child(text(&|content| {
            content.widget(Text::new("Ada")).text(" later");
        })),
    );
    assert_eq!(read(&mut t), ["see ", "terms", " now", "Ada", " later"]);
    assert_eq!(pieces.map(|piece| node(&mut t, piece)), before);
    t.finish();
}

/// An ellipsis that hides a text's only widget leaves the text's nodes as they were, and so does
/// the room that shows it again.
#[test]
fn a_paragraph_keeps_its_regions_when_its_only_inline_widget_is_hidden() {
    let text = |width: f64| {
        let content = InlineContentBuilder::new()
            .text("Words that come ")
            .span(TextSpan::new("before").with_link("app://before"))
            .text(" a name, ")
            .widget(Text::new("Ada"))
            .build();
        let text = Text::rich(content)
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis)
            .on_link(|_ctx, _link| {});
        Constrain::loose(Size::new(width, 100.0)).child(text)
    };
    let pieces = ["Words that come ", "before", " a name, "];
    let mut t = Tester::mount(text(600.0));
    let wide = pieces.map(|piece| node(&mut t, piece));
    assert!(read(&mut t).contains(&"Ada".to_owned()));

    t.replace_root(text(200.0));
    assert!(
        !read(&mut t).contains(&"Ada".to_owned()),
        "precondition: the ellipsis hides the widget"
    );
    assert_eq!(pieces.map(|piece| node(&mut t, piece)), wide);

    t.replace_root(text(600.0));
    assert!(read(&mut t).contains(&"Ada".to_owned()));
    assert_eq!(pieces.map(|piece| node(&mut t, piece)), wide);
    t.finish();
}

/// Counts the taps it takes, and shows them.
#[derive(Clone, StatefulView)]
struct Tapped;

struct TappedState {
    taps: flui_view::Signal<u32>,
}

impl StatefulView for Tapped {
    type State = TappedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> TappedState {
        TappedState {
            taps: ctx.signal(0),
        }
    }
}

impl ViewState<Tapped> for TappedState {
    fn build(&self, _view: &Tapped, ctx: &dyn BuildContext) -> impl IntoView {
        let taps = self.taps;
        GestureDetector::new()
            .on_tap(move |ctx| taps.update(ctx, |taps| *taps += 1))
            .child(Text::new(format!("taps {}", self.taps.get(ctx))))
    }
}

/// An inline widget keeps its state while the words, the styles and the widgets after it change.
#[test]
fn an_inline_widget_keeps_its_state_when_the_text_around_it_changes() {
    type Show = fn(InlineContent) -> BoxedView;
    let shows: [(&str, Show); 2] = [
        ("Text::rich", |content| Text::rich(content).boxed()),
        ("RichText", |content| RichText::new(content).boxed()),
    ];
    for (name, show) in shows {
        let space = |view: BoxedView| Constrain::loose(Size::new(700.0, 400.0)).child(view);
        let first = InlineContentBuilder::new()
            .text("a ")
            .widget(Tapped)
            .build();
        let mut t = Tester::mount(space(show(first)));
        t.tap(&find::text("taps 0"));
        t.expect(&find::text("taps 1"), exists());

        let bold = TextStyle::new().with_font_weight(FontWeight::BOLD);
        let second = InlineContentBuilder::new()
            .text("Many more words ")
            .styled(bold, |bold| {
                bold.text("in bold ").widget(Tapped);
            })
            .text(" and ")
            .widget(Tapped)
            .build();
        t.replace_root(space(show(second)));
        assert_eq!(
            read(&mut t),
            ["Many more words in bold ", "taps 1", " and ", "taps 0"],
            "{name}"
        );
        t.expect_finding(
            flui_protocol::audit::AuditRule::NoKeyboard,
            "its detector stands alone, with no focus of its own",
        );
        t.finish();
    }
}

/// Counts how often it is built.
#[derive(Clone, StatelessView)]
struct Counted {
    label: &'static str,
    builds: Rc<Cell<u32>>,
}

impl StatelessView for Counted {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Text::new(self.label)
    }
}

/// A text is built again when its widgets were built anew, since nothing compares them, and is
/// not when it is handed the content it has.
#[test]
fn a_text_with_inline_children_is_rebuilt_when_its_children_are_built_anew() {
    let builds = Rc::new(Cell::new(0));
    let content = |label: &'static str| {
        InlineContentBuilder::new()
            .text("a ")
            .widget(Counted {
                label,
                builds: Rc::clone(&builds),
            })
            .build()
    };
    let space = |content: InlineContent| {
        Constrain::loose(Size::new(400.0, 100.0)).child(Text::rich(content))
    };
    let first = content("Ada");
    assert_eq!(Text::rich(first.clone()), Text::rich(first.clone()));
    assert_ne!(Text::rich(first.clone()), Text::rich(content("Ada")));

    let mut t = Tester::mount(space(first.clone()));
    assert_eq!(builds.get(), 1);
    t.replace_root(space(first));
    assert_eq!(builds.get(), 1, "the same content builds nothing");
    t.replace_root(space(content("Grace")));
    assert_eq!(builds.get(), 2);
    assert_eq!(read(&mut t), ["a ", "Grace"]);
    t.finish();
}

/// A text with no widgets is compared by its spans, whichever way they were authored.
#[test]
fn a_text_without_inline_children_is_compared_as_before() {
    let span = || TextSpan::new("a ").with_child(TextSpan::new("link").with_link("app://a"));
    assert_eq!(Text::rich(span()), Text::rich(span()));
    assert_eq!(Text::rich(InlineSpan::from(span())), Text::rich(span()));
    assert_ne!(Text::rich(span()), Text::rich(TextSpan::new("a link")));
    let built = || InlineContentBuilder::new().text("a ").text("b").build();
    assert_eq!(built(), built());
    assert_ne!(Text::rich(built()), Text::new("a b"));
}

/// A measured placeholder made by hand has no widget to measure, however it comes in, and the
/// text that shows it does not lay out: the error names both numbers.
#[test]
fn a_measured_placeholder_appended_as_a_span_is_a_layout_error() {
    let by_hand = || {
        TextSpan::with_children(vec![PlaceholderSpan::measured(
            PlaceholderAlignment::Middle,
        )])
    };
    let cases: [(&str, InlineContent, &str); 3] = [
        (
            "span",
            InlineContentBuilder::new()
                .widget(SizedBox::new(10.0, 10.0))
                .span(by_hand())
                .build(),
            "2 measured placeholders, and 1",
        ),
        (
            "nested",
            InlineContentBuilder::new()
                .nested(by_hand(), |inner| {
                    inner.widget(SizedBox::new(10.0, 10.0));
                })
                .build(),
            "2 measured placeholders, and 1",
        ),
        ("From", by_hand().into(), "1 measured placeholders, and 0"),
    ];
    for (name, content, expected) in cases {
        let failure = catch_unwind(AssertUnwindSafe(|| mounted(Text::rich(content)).finish()))
            .expect_err("the frame reports the layout that failed");
        let message = failure
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        assert!(message.contains(expected), "{name}: {message}");
    }
}

/// The links a text's handler was asked to open.
type Opened = Rc<RefCell<Vec<String>>>;

/// `content` in a text that records each link it opens.
fn linked(content: InlineContent, opened: &Opened) -> flui_widgets::LinkedText {
    let opened = Rc::clone(opened);
    Text::rich(content).on_link(move |_ctx, link| opened.borrow_mut().push(link.to_string()))
}

/// The middle of the box of the only `RenderDecoratedBox`, or of the `nth` of several.
fn colored_box(t: &mut Tester, nth: usize) -> LogicalPoint {
    let boxes = t.frame().render_all::<Mounted<RenderDecoratedBox>>();
    let center = boxes[nth].rect().expect("the box is placed").center();
    LogicalPoint::new(center.x, center.y)
}

/// A link around words and widgets is tapped over the words and over a widget, except over a
/// widget that takes the tap itself.
#[test]
fn a_link_around_text_and_a_widget_routes_a_tap_the_widget_does_not_take() {
    let opened = Opened::default();
    let taken = Rc::new(Cell::new(0));
    let count = Rc::clone(&taken);
    let content = InlineContentBuilder::new()
        .text("ask ")
        .nested(TextSpan::new("Ada ").with_link("app://ada"), |link| {
            link.widget(SizedBox::new(30.0, 30.0).child(ColoredBox::new(Color::GREEN)))
                .widget(
                    GestureDetector::new()
                        .on_tap(move |_ctx| count.set(count.get() + 1))
                        .child(SizedBox::new(30.0, 30.0).child(ColoredBox::new(Color::RED))),
                );
        })
        .build();
    let mut t = mounted(linked(content, &opened));

    let words = t.rect(&find::text("Ada "));
    t.perform(&tap_at(LogicalPoint::new(
        words.x + 3.0,
        words.y + words.height - 5.0,
    )));
    assert_eq!(opened.borrow().len(), 1, "a tap on the words");
    let at = colored_box(&mut t, 0);
    t.perform(&tap_at(at));
    assert_eq!(opened.borrow().len(), 2, "a tap on the widget");
    let at = colored_box(&mut t, 1);
    t.perform(&tap_at(at));
    assert_eq!(
        (opened.borrow().len(), taken.get()),
        (2, 1),
        "a tap the widget takes is not the link's"
    );
    let links = t.find_all(&find::role(Role::Link).all());
    assert_eq!(links.len(), 1, "one link to read: {links:?}");
    t.finish();
}

/// A link that holds nothing but a widget is a link: it is tapped, hovered and focused over the
/// widget, and read by the label of its span.
#[test]
fn a_link_that_holds_only_a_widget_is_a_link() {
    let opened = Opened::default();
    let profile = TextSpan::default()
        .with_link("app://ada")
        .with_semantics_label("Ada's profile");
    let content = InlineContentBuilder::new()
        .text("ask ")
        .nested(profile, |link| {
            link.widget(SizedBox::new(30.0, 30.0).child(ColoredBox::new(Color::GREEN)));
        })
        .build();
    let mut t = mounted(linked(content, &opened));
    let at = colored_box(&mut t, 0);

    t.perform(&tap_at(at));
    assert_eq!(*opened.borrow(), ["app://ada"], "tapped");

    let mouse = HeldPointer::mouse();
    mouse.move_to(&mut t, at);
    assert_eq!(
        t.platform().cursor(),
        Cursor::Icon(CursorIcon::Pointer),
        "hovered"
    );

    t.press_keys(&["Tab", "Enter"]);
    assert_eq!(opened.borrow().len(), 2, "focused");

    let link = t.read(&find::role(Role::Link));
    assert_eq!(link.name.as_deref(), Some("Ada's profile"), "read");
    let (read, widget) = (t.rect(&find::role(Role::Link)), at);
    assert!(
        (read.x + read.width / 2.0 - widget.x).abs() < 1.0,
        "over the widget: {read:?}, {widget:?}"
    );
    t.finish();
}

/// The builder is chained on a temporary and filled in a loop, and is empty once it has built.
#[test]
fn an_inline_content_builder_chains_on_a_temporary_and_fills_in_a_loop() {
    let chained = InlineContentBuilder::new()
        .text("one ")
        .widget(Text::new("a"))
        .text("two ")
        .widget(Text::new("b"))
        .build();
    let mut looped = InlineContentBuilder::new();
    for (word, widget) in [("one ", "a"), ("two ", "b")] {
        looped.text(word).widget(Text::new(widget));
    }
    let filled = looped.build();
    assert_eq!(looped.build(), InlineContentBuilder::new().build());
    for content in [chained, filled] {
        let mut t = mounted(Text::rich(content));
        assert_eq!(read(&mut t), ["one ", "a", "two ", "b"]);
        t.finish();
    }
}

/// A widget whose building panics is not appended, nor is its place in the text: what the builder
/// held builds a text that is laid out.
#[test]
fn a_widget_whose_building_panics_leaves_the_builder_as_it_was() {
    struct Refuses;
    impl IntoView for Refuses {
        type View = Text;
        fn into_view(self) -> Text {
            panic!("Refuses: not built");
        }
    }
    let mut builder = InlineContentBuilder::new();
    builder.text("one ").widget(Text::new("a"));
    let appended = catch_unwind(AssertUnwindSafe(|| {
        builder.widget(Refuses);
    }));
    assert!(appended.is_err());
    let mut t = mounted(Text::rich(builder.text(" two").build()));
    assert_eq!(read(&mut t), ["one ", "a", " two"]);
    t.finish();
}

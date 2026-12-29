//! A derived view that is `PartialEq` is not built again when its parent hands it an equal
//! view (ADR-0412), as an application sees it: the build counts of two rows under a root that
//! is replaced.

use std::cell::Cell;
use std::rc::Rc;

use flui_testing::scenario::Tester;
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::{Column, Text};

/// A row whose type is `PartialEq`. Its counter is one allocation shared by every row a test
/// builds, so two rows with one label compare equal.
#[derive(Clone, PartialEq, StatelessView)]
struct Compared {
    label: &'static str,
    builds: Rc<Cell<u32>>,
}

impl StatelessView for Compared {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Text::new(self.label)
    }
}

/// The same row without `PartialEq`.
#[derive(Clone, StatelessView)]
struct Opaque {
    label: &'static str,
    builds: Rc<Cell<u32>>,
}

impl StatelessView for Opaque {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Text::new(self.label)
    }
}

#[test]
fn a_parent_that_rebuilds_builds_again_only_the_rows_that_changed_or_cannot_compare() {
    let compared = Rc::new(Cell::new(0));
    let opaque = Rc::new(Cell::new(0));
    let page = |label: &'static str| {
        Column::new((
            Compared {
                label,
                builds: Rc::clone(&compared),
            },
            Opaque {
                label: "opaque",
                builds: Rc::clone(&opaque),
            },
        ))
    };
    let mut t = Tester::mount(page("a"));
    assert_eq!((compared.get(), opaque.get()), (1, 1));

    t.replace_root(page("a"));
    assert_eq!(
        (compared.get(), opaque.get()),
        (1, 2),
        "an equal row keeps its build; a row nothing compares is built again"
    );

    t.replace_root(page("b"));
    assert_eq!(
        (compared.get(), opaque.get()),
        (2, 3),
        "a row that differs is built again"
    );
    t.expect(
        &flui_testing::scenario::find::text("b"),
        flui_testing::scenario::matcher::exists(),
    );
    t.finish();
}

/// A row that is `PartialEq` over a cell it shares, and so declines the comparison.
#[derive(Clone, PartialEq, StatelessView)]
#[view(always_rebuild)]
struct Declined {
    builds: Rc<Cell<u32>>,
}

impl StatelessView for Declined {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Text::new("declined")
    }
}

#[test]
fn a_row_marked_always_rebuild_is_built_again_though_it_compares_equal() {
    let builds = Rc::new(Cell::new(0));
    let page = || {
        Column::new((
            Declined {
                builds: Rc::clone(&builds),
            },
            Text::new("beside it"),
        ))
    };
    let mut t = Tester::mount(page());
    t.replace_root(page());
    assert_eq!(builds.get(), 2, "the equal row was taken and built again");
    t.finish();
}

/// A row whose `PartialEq` compares its label and not its note, and that builds again when
/// `poke` is written.
#[derive(Clone, StatefulView)]
struct Noted {
    label: &'static str,
    note: &'static str,
    poke: SharedSignal<u32>,
    builds: Rc<Cell<u32>>,
}

impl PartialEq for Noted {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label
    }
}

struct NotedState {
    poke: Signal<u32>,
}

impl StatefulView for Noted {
    type State = NotedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        NotedState {
            poke: self.poke.bind(ctx),
        }
    }
}

impl ViewState<Noted> for NotedState {
    fn build(&self, view: &Noted, ctx: &dyn BuildContext) -> impl IntoView {
        let _ = self.poke.get(ctx);
        view.builds.set(view.builds.get() + 1);
        Text::new(view.note)
    }
}

/// An element that skips an equal view still takes it: when the element next builds for a
/// reason of its own, it builds from the view it was last offered, so a field the comparison
/// leaves out is the latest one.
#[test]
fn a_skipped_row_builds_next_from_the_view_it_was_last_offered() {
    use flui_testing::scenario::{find, matcher};

    let poke = SharedSignal::new(0);
    let builds = Rc::new(Cell::new(0));
    let page = |note: &'static str| {
        Column::new((
            Noted {
                label: "row",
                note,
                poke: poke.clone(),
                builds: Rc::clone(&builds),
            },
            Text::new("beside it"),
        ))
    };
    let mut t = Tester::mount(page("first"));
    t.replace_root(page("second"));
    assert_eq!(builds.get(), 1, "the equal row is not built again");
    t.expect(&find::text("first"), matcher::exists());

    poke.set(1);
    t.pump();
    assert_eq!(builds.get(), 2);
    t.expect(&find::text("second"), matcher::exists());
    t.finish();
}

/// A page of `text` and one beside it, and how many elements the last frame built.
fn text_page(text: impl View + Clone) -> impl IntoView {
    Column::new((text, Text::new("beside it")))
}

fn built(t: &mut Tester) -> usize {
    t.frame().report().build.elements_built
}

/// A text is built again with its parent only when something it shows changed: each part of it
/// brings the text, and an equal text does not.
#[test]
fn a_text_is_built_again_only_when_a_part_of_it_changes() {
    use flui_foundation::TextDirection;
    use flui_painting::typography::{
        TextAlign, TextIndent, TextOverflow, TextSpan, TextStyle, TextWrap,
    };

    type Make = fn() -> Text;
    fn plain() -> Text {
        Text::new("a")
    }
    fn rich(text: &str) -> Text {
        Text::rich(TextSpan::new(text.to_owned()).with_child(TextSpan::new("c")))
    }
    let cases: [(&str, Make, Make); 10] = [
        ("string", plain, || Text::new("b")),
        ("span tree", || rich("a"), || rich("b")),
        ("kind of content", plain, || {
            Text::rich(TextSpan::new("a").with_child(TextSpan::new("c")))
        }),
        ("style", plain, || {
            plain().style(TextStyle::new().with_font_size(30.0))
        }),
        ("alignment", plain, || plain().align(TextAlign::End)),
        ("direction", plain, || plain().direction(TextDirection::Rtl)),
        ("line cap", plain, || plain().max_lines(1)),
        ("wrapping", plain, || plain().wrap(TextWrap::NoWrap)),
        ("indent", plain, || {
            plain().indent(TextIndent::FirstLine(1.0))
        }),
        ("overflow", plain, || {
            plain().overflow(TextOverflow::Ellipsis)
        }),
    ];
    for (part, before, after) in cases {
        let mut t = Tester::mount(text_page(before()));
        t.replace_root(text_page(before()));
        let equal = built(&mut t);
        t.replace_root(text_page(after()));
        assert_eq!(built(&mut t), equal + 1, "{part}: the text");
        t.replace_root(text_page(after()));
        assert_eq!(built(&mut t), equal, "{part}: an equal text again");
        t.finish();
    }
}

/// A link handler is compared by instance: a text given another one takes it, so a tap reaches the
/// handler of the last build and what that closure captured.
#[test]
fn a_text_given_another_link_handler_answers_a_tap_with_it() {
    use flui_painting::typography::TextSpan;
    use flui_testing::scenario::find;

    let opened = Rc::new(Cell::new(0));
    let link = |build: u32| {
        let opened = Rc::clone(&opened);
        Text::rich(TextSpan::new("terms").with_link("app://terms"))
            .on_link(move |_ctx, _link| opened.set(build))
    };
    let first = link(1);
    let mut t = Tester::mount(text_page(first.clone()));
    t.replace_root(text_page(first));
    let equal = built(&mut t);
    t.replace_root(text_page(link(2)));
    assert!(built(&mut t) > equal, "another handler is another text");
    t.tap(&find::text("terms"));
    assert_eq!(opened.get(), 2);
    t.finish();
}

/// A layout has a text with links built once more when it cuts a link or shows one again, since a
/// cut link takes no focus, and leaves it as it is when it shows the links it showed before.
#[test]
fn a_text_with_links_is_built_after_a_layout_only_when_it_shows_other_links() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::{Center, SizedBox};

    let text = Text::rich(
        TextSpan::new("")
            .with_child(TextSpan::new("first").with_link("app://first"))
            .with_child(TextSpan::new(" and words that fill a line "))
            .with_child(TextSpan::new("last").with_link("app://last")),
    )
    .max_lines(1)
    .on_link(|_ctx, _link| ());
    // The window would stretch a box that is its root.
    let page = |width: f64| Center::new().child(SizedBox::new(width, 20.0).child(text.clone()));

    let mut t = Tester::mount(page(700.0));
    t.pump();
    assert_eq!(
        built(&mut t),
        0,
        "both links show, as a new link is taken to"
    );
    for (width, rebuilt, after) in [
        (690.0, false, "both still show"),
        (100.0, true, "the last is cut"),
        (90.0, false, "it stays cut"),
        (700.0, true, "it shows again"),
    ] {
        t.replace_root(page(width));
        t.pump();
        assert_eq!(built(&mut t) > 0, rebuilt, "{after}");
    }
    t.finish();
}

/// A link answers a tap from the build that gives its text a handler, and no longer from the one
/// that takes the handler away.
#[test]
fn a_text_that_gains_or_loses_its_link_handler_starts_or_stops_opening_links() {
    use flui_painting::typography::TextSpan;
    use flui_testing::scenario::find;

    let opened = Rc::new(Cell::new(0));
    let page = |links_open: bool| {
        let text = Text::rich(TextSpan::new("terms").with_link("app://terms"));
        let opened = Rc::clone(&opened);
        text_page(if links_open {
            text.on_link(move |_ctx, _link| opened.set(opened.get() + 1))
                .boxed()
        } else {
            text.boxed()
        })
    };
    let mut t = Tester::mount(page(false));
    for (links_open, after) in [(false, 0), (true, 1), (false, 1), (true, 2)] {
        t.replace_root(page(links_open));
        t.tap(&find::text("terms"));
        assert_eq!(opened.get(), after, "links open: {links_open}");
    }
    t.finish();
}

/// An icon and a texture are built again with their parent only when a part of them changes.
#[test]
fn an_icon_and_a_texture_are_built_again_only_when_a_part_of_them_changes() {
    use flui_painting::paint::{FilterQuality, TextureId};
    use flui_painting::styling::Color;
    use flui_widgets::{Icon, IconData, SymbolEffect, Texture};

    let page = |child: BoxedView| Column::new((child, Text::new("beside it")));
    let sized = |texture: Texture| {
        flui_widgets::SizedBox::new(10.0, 10.0)
            .child(texture)
            .into_view()
            .boxed()
    };
    let icon = |code_point: u32| Icon::new(IconData::new(code_point));
    let with_font = |font: &'static str| Icon::new(IconData::new(97).with_font_family(font));
    let falls_back = |font: &'static str| {
        let mut data = IconData::new(97);
        data.font_family_fallback = [font].into();
        Icon::new(data)
    };
    let boxed = |icon: Icon| icon.into_view().boxed();
    let texture = |id: u64| Texture::new(TextureId::new(id));
    let cases: Vec<(&str, [BoxedView; 3])> = vec![
        ("glyph", [boxed(icon(97)), boxed(icon(97)), boxed(icon(98))]),
        (
            "font",
            [
                boxed(with_font("A")),
                boxed(with_font("A")),
                boxed(with_font("B")),
            ],
        ),
        (
            "fallback font",
            [
                boxed(falls_back("A")),
                boxed(falls_back("A")),
                boxed(falls_back("B")),
            ],
        ),
        (
            "size",
            [boxed(icon(97)), boxed(icon(97)), boxed(icon(97).size(30.0))],
        ),
        (
            "color",
            [
                boxed(icon(97)),
                boxed(icon(97)),
                boxed(icon(97).color(Color::RED)),
            ],
        ),
        (
            "label",
            [
                boxed(icon(97)),
                boxed(icon(97)),
                boxed(icon(97).semantic_label("a")),
            ],
        ),
        (
            "effect",
            [1, 1, 2].map(|played| {
                boxed(icon(97).symbol_effect(SymbolEffect::bounce().on_change(played)))
            }),
        ),
        (
            "texture",
            [sized(texture(1)), sized(texture(1)), sized(texture(2))],
        ),
        (
            "filter",
            [
                sized(texture(1)),
                sized(texture(1)),
                sized(texture(1).filter_quality(FilterQuality::High)),
            ],
        ),
    ];
    for (part, [first, equal, other]) in cases {
        let mut t = Tester::mount(page(first));
        t.replace_root(page(equal));
        let kept = built(&mut t);
        t.replace_root(page(other));
        assert!(
            built(&mut t) >= kept + 2,
            "{part}: {kept} built with an equal one, then {}",
            built(&mut t)
        );
        t.finish();
    }
}

/// A text whose links open compares its handler by hand, so a profile of its builds asks its
/// author for no `PartialEq`.
#[test]
fn a_text_with_links_names_no_reason_not_to_be_compared() {
    let linked = Text::new("terms").on_link(|_, _| {});
    assert_eq!(View::uncompared(&linked), None);
}

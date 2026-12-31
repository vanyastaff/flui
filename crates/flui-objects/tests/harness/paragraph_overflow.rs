//! Rows of `RenderParagraph` with a text its box cannot show (ADR-0503): what it clips, which of
//! its links a pointer, the keyboard and assistive technology find, and what it predicts of itself
//! in a low box.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::{HitTestResult, InteractionLane};
use flui_layer::{Layer, LayerLink};
use flui_objects::{
    AnchoredText, FocusRingStyle, RenderConstrainedBox, RenderParagraph, SemanticsActionRoute,
    ShownLinksListener, TextCutListener, TextLeader, TextLinkFocus, TextLinkKey, TextLinkRoute,
};
use flui_painting::DrawOp;
use flui_painting::styling::Color;
use flui_painting::typography::{
    Hyphens, TextOverflow, TextPosition, TextSpan, TextStyle, TextWrap, WordBreak,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::audit::MisfitContent;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{
    BoxQueryRun as _, FrameRun, Probe, RenderTester, SemanticsRun, box_node, update_render_object,
};
use flui_rendering::traits::UnfitPart;
use flui_semantics::{AccessibilityNodeId, SemanticsActionHandler, SemanticsRole};

use super::loose;

const EVERY: [TextOverflow; 5] = [
    TextOverflow::Visible,
    TextOverflow::Clip,
    TextOverflow::Ellipsis,
    TextOverflow::StartEllipsis,
    TextOverflow::MiddleEllipsis,
];

/// `text` on the lines its hard breaks give it.
fn unwrapped(text: impl Into<TextSpan>, overflow: TextOverflow) -> RenderParagraph {
    RenderParagraph::new(text.into(), TextDirection::Ltr)
        .with_wrap(TextWrap::NoWrap)
        .with_overflow(overflow)
}

/// `paragraph` laid out and painted in a box of at most `most`.
fn shown(paragraph: RenderParagraph, most: Size) -> FrameRun {
    RenderTester::mount(box_node(paragraph).label("text"))
        .with_constraints(BoxConstraints::new(0.0, most.width, 0.0, most.height))
        .run_frame()
}

/// Whether two lengths are one, but for how an `f32` line rounds.
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

/// Where the leader of `link` stands in the paragraph of `run`, and how large it is.
fn leader_of(run: &FrameRun, link: LayerLink) -> Rect {
    let tree = run.layer_tree().expect("the paragraph is painted");
    let found = tree.iter().find_map(|(_, node)| match node.layer() {
        Layer::Leader(leader) if leader.link() == link => Some(leader.bounds()),
        _ => None,
    });
    found.expect("the leader is painted")
}

/// How large `text` is where nothing bounds it.
fn natural(text: &TextSpan) -> Size {
    let run = shown(
        unwrapped(text.clone(), TextOverflow::Visible),
        Size::new(10_000.0, 10_000.0),
    );
    run.box_geometry(run.id("text"))
}

/// What `read` answers of the paragraph of `run`.
fn of_paragraph<R>(run: &impl Probe, read: impl FnOnce(&RenderParagraph) -> R) -> R {
    let node = run.pipeline().render_tree().get(run.id("text"));
    let node = node.and_then(|node| node.as_box());
    let paragraph = node.expect("the paragraph is mounted").render_object();
    read(
        paragraph
            .downcast_ref::<RenderParagraph>()
            .expect("a paragraph"),
    )
}

/// The box of the ellipsis of a paragraph with one.
fn ellipsis(run: &impl Probe) -> Rect {
    of_paragraph(run, |paragraph| {
        let painter = paragraph.painter();
        let hidden = painter.hidden_text().next().expect("some text is hidden");
        painter.boxes_for_selection(hidden.start, hidden.end)[0].rect
    })
}

/// The rectangles a run clips to, in order.
fn clips(run: &FrameRun) -> Vec<Rect> {
    let commands = run.draw_list();
    let clips = commands.iter().filter_map(|command| match command.op {
        DrawOp::ClipRect { rect, .. } => Some(rect),
        _ => None,
    });
    clips.collect()
}

/// One route for each of `keys`, registered in `lane`.
pub(super) fn routes(
    lane: &InteractionLane,
    keys: impl IntoIterator<Item = u64>,
) -> Vec<TextLinkRoute> {
    lane.enter(|| {
        let handle = lane.dispatch_handle();
        let route = |key| {
            let pointer = handle
                .register_pointer(|_event| {})
                .expect("register no-op pointer target");
            let actions = handle
                .register_local_payload(Rc::new(()))
                .expect("register no-op action table");
            let handler = SemanticsActionHandler::new(|_call| {});
            TextLinkRoute::new(
                TextLinkKey(key),
                pointer,
                SemanticsActionRoute::new(actions, handler),
            )
        };
        keys.into_iter().map(route).collect()
    })
}

/// A paragraph clips a text to its box where some of it is laid out past the box: a longer line
/// or a higher one than the box, and an ellipsis without room. It clips nothing where the text
/// stands in the box or an ellipsis cuts it to the box, and nothing at all while it is `Visible`.
pub(super) fn harness_paragraph_clips_only_what_leaves_its_box() {
    let text = TextSpan::new("a label that goes on");
    let whole = natural(&text);
    let (half, low) = (whole.width / 2.0, whole.height / 2.0);
    for overflow in EVERY {
        for (most, leaves) in [
            (whole, false),
            (
                Size::new(half, whole.height),
                overflow == TextOverflow::Clip,
            ),
            (
                Size::new(whole.width, low),
                overflow != TextOverflow::Visible,
            ),
            (
                Size::new(1.0, whole.height),
                overflow != TextOverflow::Visible,
            ),
        ] {
            let run = shown(unwrapped(text.clone(), overflow), most);
            let own = Rect::from_origin_size(
                flui_foundation::geometry::Point::ZERO,
                run.box_geometry(run.id("text")),
            );
            let expected: &[Rect] = if leaves { &[own] } else { &[] };
            assert_eq!(clips(&run), expected, "{overflow:?} in {most:?}");
        }
    }

    // A text that reads the other way leaves by the left edge, and the box holds its start.
    let hebrew = "שלום עולם טוב מאוד";
    let whole = natural(&TextSpan::new(hebrew));
    let run = shown(
        RenderParagraph::new(TextSpan::new(hebrew), TextDirection::Rtl)
            .with_wrap(TextWrap::NoWrap)
            .with_overflow(TextOverflow::Clip),
        Size::new(whole.width / 2.0, whole.height),
    );
    assert_eq!(clips(&run).len(), 1, "the end of the line leaves the box");
    let first = of_paragraph(&run, |paragraph| {
        paragraph.painter().boxes_for_selection(0, 2)[0].rect
    });
    assert!(
        first.left() >= 0.0 && first.right() <= whole.width / 2.0 + 0.01,
        "the box shows where the text starts: {first:?}"
    );
}

/// The blanks a line ends with stand past the box it is wrapped in. They show where a span has a
/// background or the text is selected, and a paragraph that clips keeps both in its box. The caret
/// and the handle behind such blanks stand where the highlight ends.
pub(super) fn harness_paragraph_clips_the_blanks_that_show() {
    let word = natural(&TextSpan::new("word"));
    let most = Size::new(word.width + 1.0, 200.0);
    let text = |fill: Option<Color>| {
        let style = TextStyle::new().with_background_color(fill);
        TextSpan::styled("word      next", style)
    };
    for overflow in [TextOverflow::Visible, TextOverflow::Clip] {
        for fill in [None, Some(Color::RED)] {
            let mut paragraph =
                RenderParagraph::new(text(fill), TextDirection::Ltr).with_overflow(overflow);
            let _ = paragraph.set_selection_color(Color::BLUE);
            let _ = paragraph.set_selection(Some(0..10));
            let link = LayerLink::new();
            let end = AnchoredText::Caret(TextPosition::upstream(10));
            let _ = paragraph.set_leaders(&[TextLeader::new(link, end)]);
            let run = shown(paragraph, most);
            let clipped = overflow == TextOverflow::Clip;
            assert_eq!(
                clips(&run).len(),
                usize::from(clipped && fill.is_some()),
                "{overflow:?}, a background {fill:?}"
            );
            let width = run.box_geometry(run.id("text")).width;
            let highlight = run
                .draw_list()
                .iter()
                .find_map(|command| match &command.op {
                    DrawOp::Rect { rect, paint } if paint.color == Color::BLUE => {
                        Some(rect.right())
                    }
                    _ => None,
                });
            let highlight = highlight.expect("the selection is painted");
            assert_eq!(
                highlight > width + 1.0,
                !clipped,
                "{overflow:?}, a background {fill:?}: the highlight ends at {highlight}, the box at {width}"
            );
            let size = run.box_geometry(run.id("text"));
            let behind = TextPosition::upstream(10);
            let caret = of_paragraph(&run, |paragraph| paragraph.shown_caret(behind, size));
            assert!(near(caret.left(), highlight), "{overflow:?}: {caret:?}");
            let handle = leader_of(&run, link).left();
            assert!(
                near(handle, highlight),
                "{overflow:?}: the handle at {handle}"
            );
        }
    }
}

/// A link cut by one inside it is read where the first of its stretches with words in sight is, and
/// without a size to be shown in, where the first with words is.
pub(super) fn harness_paragraph_places_a_cut_link_by_what_is_shown() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let text = TextSpan::new(" ")
        .with_link("app://outer")
        .with_child(TextSpan::new("inner").with_link("app://inner"))
        .with_child(TextSpan::new("\nwords"));
    let largest = Size::new(400.0, 400.0);
    for (lines, outer_shown) in [(2, 2), (1, 0)] {
        let paragraph = RenderParagraph::new(text.clone(), TextDirection::Ltr)
            .with_max_lines(Some(lines))
            .with_link_routes(routes(&lane, [1, 2]));
        let run = shown(paragraph, largest);
        let size = run.box_geometry(run.id("text"));
        of_paragraph(&run, |paragraph| {
            let place = |link, shown| paragraph.link_place(link, shown);
            assert_eq!(place(0, Some(size)), Some((0, outer_shown)), "{lines}");
            assert_eq!(place(1, Some(size)), Some((0, 1)), "{lines}");
            assert_eq!(place(0, None), Some((0, 2)), "{lines}");
            assert_eq!(place(2, Some(size)), None, "no such link");
        });
    }
}

/// How many clips are open at each band of a focus ring, in order.
fn clips_at_rings(run: &FrameRun) -> Vec<usize> {
    let mut open = 0;
    let mut saved = Vec::new();
    let mut rings = Vec::new();
    for command in &run.draw_list() {
        match command.op {
            DrawOp::Save | DrawOp::SaveLayer { .. } => saved.push(open),
            DrawOp::Restore | DrawOp::RestoreLayer => {
                open = saved.pop().expect("a restore ends a save");
            }
            DrawOp::ClipRect { .. } => open += 1,
            DrawOp::DRRect { .. } => rings.push(open),
            _ => {}
        }
    }
    rings
}

/// A link that is cut is opened, bounded and ringed by its glyphs that are shown. Over the
/// ellipsis there is no link, though the text it stands for is the link's. The ring stands around the
/// glyphs, so the edge of the box does not cut it.
pub(super) fn harness_paragraph_opens_a_link_by_its_glyphs_alone() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let text = TextSpan::new("go to ")
        .with_child(TextSpan::new("settings and privacy").with_link("app://settings"));
    let whole = natural(&text);
    let most = Size::new(whole.width * 0.7, whole.height);
    for overflow in EVERY {
        let routes = routes(&lane, [1]);
        let target = routes[0].pointer_target();
        let mut paragraph = unwrapped(text.clone(), overflow).with_link_routes(routes);
        let _ = paragraph.set_link_focus(Some(TextLinkFocus {
            link: 0,
            ring: Some(FocusRingStyle::default()),
        }));
        let run = shown(paragraph, most);
        let size = run.box_geometry(run.id("text"));
        let opens = |x: f64| {
            let mut hits = HitTestResult::new();
            let at = Offset::new(x, size.height / 2.0);
            run.pipeline().hit_test(at, PointerKind::Touch, &mut hits);
            hits.path()
                .iter()
                .any(|entry| entry.pointer_target.as_ref() == Some(&target))
        };
        let (bounds, link) = of_paragraph(&run, |paragraph| {
            let painter = paragraph.painter();
            let link = painter.boxes_for_selection(6, 26);
            let link = link.iter().map(|text_box| text_box.rect);
            (
                paragraph.link_bounds(0, size).expect("some of it is shown"),
                link.reduce(|all, next| all.union(&next))
                    .expect("the link has a place"),
            )
        });
        let rings = clips_at_rings(&run);
        assert!(
            rings.iter().all(|clips| *clips == 0),
            "{overflow:?}: the clip cuts no ring: {rings:?}"
        );
        let ringed = rings.len();
        match overflow {
            TextOverflow::Visible => {
                assert_eq!(bounds, link, "all of it is painted");
                assert_eq!(ringed, 2, "two bands around one stretch");
            }
            TextOverflow::Clip => {
                assert_eq!(bounds.left(), link.left());
                assert_eq!(bounds.right(), size.width, "the edge of the box ends it");
                assert!(link.right() > size.width);
                assert_eq!(ringed, 2, "two bands around one stretch");
            }
            _ => {
                let mark = ellipsis(&run);
                assert!(!opens(mark.center().x), "{overflow:?}: over the ellipsis");
                assert!(
                    mark.right() <= size.width + 0.01,
                    "{overflow:?}: the ellipsis is in the box"
                );
                // The start of the link is before the ellipsis, its end behind it.
                let (before, behind) = (opens(mark.left() - 1.0), opens(mark.right() + 1.0));
                let expected = match overflow {
                    TextOverflow::Ellipsis => (true, false),
                    TextOverflow::StartEllipsis => (false, true),
                    _ => (true, true),
                };
                assert_eq!((before, behind), expected, "{overflow:?}: beside it");
                assert_eq!(
                    ringed,
                    2 * (usize::from(before) + usize::from(behind)),
                    "{overflow:?}: a ring around each stretch that is shown"
                );
            }
        }
    }
}

/// The nodes `run` publishes for the stretches of its paragraph: the text each reads, its id and
/// whether it is a link, in reading order.
fn stretches(run: &SemanticsRun) -> Vec<(String, AccessibilityNodeId, bool)> {
    let owner = run.semantics_owner().expect("semantics enabled");
    let tree = owner.tree();
    let nodes = tree.iter().filter_map(|(_, node)| {
        let label = node.label()?;
        let link = node.config().role() == SemanticsRole::Link;
        Some((label.to_string(), node.accessibility_id()?, link))
    });
    nodes.collect()
}

/// A link whose glyphs are all hidden is read as the text it is, in the node it had as a link, so
/// the nodes behind it keep theirs; the ellipsis is its place. One the edge of the box cuts off is
/// read so too.
pub(super) fn harness_paragraph_reads_a_hidden_link_in_its_place() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let text = TextSpan::new("read ")
        .with_child(TextSpan::new("the terms").with_link("app://terms"))
        .with_child(TextSpan::new(" or "))
        .with_child(TextSpan::new("the rules").with_link("app://rules"))
        .with_child(TextSpan::new(" today"));
    let whole = natural(&text).width;
    for overflow in [TextOverflow::Ellipsis, TextOverflow::Clip] {
        let paragraph = unwrapped(text.clone(), overflow).with_link_routes(routes(&lane, [7, 8]));
        let within = |width: f64| BoxConstraints::new(0.0, width, 0.0, 100.0);
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderConstrainedBox::new(within(whole + 1.0))))
                .label("box")
                .child(box_node(paragraph).label("text")),
        )
        .with_constraints(loose(1_000.0))
        .with_semantics_enabled()
        .run_to_semantics();
        let before = stretches(&run);
        let texts = |stretches: &[(String, _, bool)]| -> Vec<(String, bool)> {
            let each = stretches.iter();
            each.map(|(text, _, link)| (text.clone(), *link)).collect()
        };
        let read = |second: bool| {
            [
                ("read ", false),
                ("the terms", true),
                (" or ", false),
                ("the rules", second),
                (" today", false),
            ]
            .map(|(text, link)| (text.to_owned(), link))
        };
        assert_eq!(texts(&before), read(true), "{overflow:?}: all of it shown");

        let id = run.id("box");
        let run = run.edit_and_run_again::<Mounted<RenderConstrainedBox>>(id, |parent| {
            let _ = parent.update(&mut RenderConstrainedBox::new(within(whole * 0.45)));
        });
        let after = stretches(&run);
        assert_eq!(
            texts(&after),
            read(false),
            "{overflow:?}: the second hidden"
        );
        let ids = |stretches: &[(String, AccessibilityNodeId, bool)]| {
            let each = stretches.iter();
            each.map(|(_, id, _)| *id).collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&before),
            ids(&after),
            "{overflow:?}: each keeps its node"
        );
    }
}

/// `Visible` and `Clip` lay a text out alike, so a change between them only paints it again, and has
/// it read again where it has links: the overflow says which of them are read as links.
pub(super) fn harness_paragraph_reads_its_links_again_for_another_overflow() {
    let lane = InteractionLane::try_new().expect("interaction lane");
    let linked =
        TextSpan::new("read ").with_child(TextSpan::new("the terms").with_link("app://terms"));
    let mut links = unwrapped(linked, TextOverflow::Visible).with_link_routes(routes(&lane, [7]));
    let mut plain = unwrapped(TextSpan::new("read the terms"), TextOverflow::Visible);
    for overflow in [TextOverflow::Clip, TextOverflow::Visible] {
        let read_again = RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS;
        assert_eq!(links.set_overflow(overflow), read_again);
        assert_eq!(plain.set_overflow(overflow), RenderUpdateImpact::PAINT);
        assert_eq!(links.set_overflow(overflow), RenderUpdateImpact::NONE);
    }
}

/// The listener hears which links the box shows: none that an ellipsis stands for or the edge of
/// the box cuts off whole. A text that turns from `Visible` to `Clip` keeps its layout and says so.
pub(super) fn harness_paragraph_tells_the_links_its_box_shows() {
    let text = TextSpan::new("")
        .with_child(TextSpan::new("first").with_link("app://first"))
        .with_child(TextSpan::new(" and some words and then the "))
        .with_child(TextSpan::new("last").with_link("app://last"));
    let whole = natural(&text);
    let most = Size::new(whole.width / 2.0, whole.height);
    for (overflow, expected) in [
        (TextOverflow::Visible, [true, true]),
        (TextOverflow::Clip, [true, false]),
        (TextOverflow::Ellipsis, [true, false]),
        (TextOverflow::StartEllipsis, [false, true]),
        (TextOverflow::MiddleEllipsis, [true, true]),
    ] {
        let heard = Rc::new(RefCell::new(Vec::new()));
        let listener = {
            let heard = Rc::clone(&heard);
            ShownLinksListener::new(move |shown| heard.borrow_mut().push(shown.to_vec()))
        };
        let paragraph =
            unwrapped(text.clone(), TextOverflow::Visible).with_shown_links_listener(listener);
        let mut run = shown(paragraph, most);
        let id = run.id("text");
        update_render_object::<RenderParagraph>(run.owner_mut(), id, |paragraph| {
            paragraph.set_overflow(overflow)
        });
        run.pump();
        let mut all = vec![vec![true, true]];
        if expected != [true, true] {
            all.push(expected.to_vec());
        }
        assert_eq!(*heard.borrow(), all, "{overflow:?}");
    }
}

/// Under a clip a selection's ends and the text a pointer finds are those the box shows. A caret is as
/// high as what is shown of its line, and stands at the side of the box while some of the character
/// it is beside is shown, white space that hangs there aside; one of which nothing is shown keeps its
/// place outside. No point finds a line below the box.
pub(super) fn harness_paragraph_shows_its_carets_in_its_box() {
    let near = |one: f64, other: f64| (one - other).abs() < 0.01;
    let line = natural(&TextSpan::new("alpha")).height;
    let words = "alpha beta gamma delta";
    let paragraph = || {
        RenderParagraph::new(TextSpan::new(words), TextDirection::Ltr)
            .with_overflow(TextOverflow::Clip)
    };
    let width = natural(&TextSpan::new("gamma")).width + 1.0;
    // A box a rounding higher than two lines shows two.
    for lines in [2.0, 2.000_001, 2.5] {
        let run = shown(paragraph(), Size::new(width, line * lines));
        let size = run.box_geometry(run.id("text"));
        of_paragraph(&run, |paragraph| {
            let starts = [0, 6, 11, 17];
            let rows = (lines - 0.01_f64).ceil() as usize;
            for (at, start) in starts.into_iter().enumerate() {
                let top = line * at as f64;
                let caret = paragraph.shown_caret(TextPosition::downstream(start), size);
                assert!(near(caret.top(), top), "line {at} of {lines}: {caret:?}");
                let height = match (line * lines).min(top + line) - top {
                    shown if shown > 0.01 => shown,
                    _ => line,
                };
                assert!(
                    near(caret.height(), height),
                    "line {at} of {lines}: {caret:?}"
                );

                let last = starts[at.min(rows - 1)];
                let found = paragraph.shown_position(Offset::new(-5.0, top + line * 0.4), size);
                assert_eq!(found.offset, last, "over line {at} of {lines}");
            }
            let edge = paragraph.shown_position(Offset::new(0.0, size.height), size);
            assert_eq!(edge.offset, starts[rows - 1], "{lines} lines");
        });
    }

    // Behind white space that hangs past the box, and beside it at a side the text ends at.
    let hangs = |text: &str, direction| {
        let paragraph =
            RenderParagraph::new(TextSpan::new(text), direction).with_overflow(TextOverflow::Clip);
        shown(paragraph, Size::new(width, line))
    };
    let run = hangs("alpha      beta", TextDirection::Ltr);
    let size = run.box_geometry(run.id("text"));
    let (behind, start) = of_paragraph(&run, |paragraph| {
        let blanks = TextPosition::upstream(11);
        assert!(paragraph.painter().offset_for_caret(blanks).dx > size.width);
        let start = TextPosition::downstream(0);
        (
            paragraph.shown_caret(blanks, size),
            paragraph.shown_caret(start, size),
        )
    });
    assert_eq!((behind.left(), start.left()), (size.width, 0.0));
    let run = hangs(
        "\u{5e9}\u{5dc}\u{5d5}\u{5dd}      \u{5e2}\u{5d5}\u{5dc}\u{5dd}",
        TextDirection::Rtl,
    );
    let size = run.box_geometry(run.id("text"));
    let (behind, start) = of_paragraph(&run, |paragraph| {
        let blanks = TextPosition::upstream(14);
        let start = TextPosition::downstream(0);
        (
            paragraph.shown_caret(blanks, size),
            paragraph.shown_caret(start, size),
        )
    });
    assert!(
        near(behind.left(), 0.0) && behind.left() >= 0.0,
        "{behind:?}"
    );
    assert!(
        near(start.left(), size.width) && start.left() <= size.width,
        "{start:?}"
    );

    // On a line that runs past the box: in a character the side cuts, and past it.
    let cut = natural(&TextSpan::new("alpha b")).width + 1.0;
    let links = [LayerLink::new(), LayerLink::new()];
    let run = |end: usize, height: f64| {
        let mut paragraph = unwrapped(TextSpan::new(words), TextOverflow::Clip);
        let _ = paragraph.set_selection(Some(0..end));
        let ends = [TextPosition::downstream(0), TextPosition::upstream(end)];
        let _ = paragraph.set_leaders(&[
            TextLeader::new(links[0], AnchoredText::Caret(ends[0])),
            TextLeader::new(links[1], AnchoredText::Caret(ends[1])),
        ]);
        shown(paragraph, Size::new(cut, height))
    };
    for (end, height, place) in [
        ("alpha".len(), line, None),
        ("alpha be".len(), line, Some(cut)),
        ("alpha be".len(), line * 0.5, Some(cut)),
    ] {
        let run = run(end, height);
        let size = run.box_geometry(run.id("text"));
        let caret = of_paragraph(&run, |paragraph| {
            paragraph.shown_caret(TextPosition::upstream(end), size)
        });
        if let Some(place) = place {
            assert_eq!(caret.left(), place, "behind {end} bytes");
        }
        assert!(
            near(caret.height(), height),
            "behind {end} bytes: {caret:?}"
        );
        let leader = leader_of(&run, links[1]);
        assert_eq!((leader.left(), leader.top()), (caret.left(), caret.top()));
        assert_eq!(leader.size(), caret.size(), "behind {end} bytes");
    }
    let run = run("alpha beta".len(), line);
    let size = run.box_geometry(run.id("text"));
    of_paragraph(&run, |paragraph| {
        let end = TextPosition::upstream("alpha beta".len());
        let caret = paragraph.shown_caret(end, size);
        assert!(
            caret.left() > size.width,
            "nothing of the last letter is shown"
        );
    });
}

/// What the character beside a caret past the side of its box is: none on a line of white space,
/// the one after the caret where it starts its line, an ellipsis whole, and never one that other
/// text keeps apart from the caret. A caret a rounding past the side stands at it, and a character
/// of which a rounding is shown is not shown.
pub(super) fn harness_paragraph_shows_a_caret_at_the_side_that_cuts_its_character() {
    let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let line = natural(&TextSpan::new("alpha")).height;
    let caret = |text: &str, direction, overflow, most: Size, position| {
        let paragraph = RenderParagraph::new(TextSpan::new(text), direction)
            .with_wrap(TextWrap::NoWrap)
            .with_overflow(overflow);
        let run = shown(paragraph, most);
        let size = run.box_geometry(run.id("text"));
        of_paragraph(&run, |paragraph| {
            let drawn = paragraph.painter().offset_for_caret(position).dx;
            (paragraph.shown_caret(position, size).left(), drawn, size)
        })
    };
    let (ltr, rtl) = (TextDirection::Ltr, TextDirection::Rtl);
    let clip = TextOverflow::Clip;

    // An empty line and the start of the next one, aligned to a side that no `f32` is.
    let most = Size::new(100.3, line * 2.5);
    let text = format!("{hebrew}\n\n{hebrew}\n{hebrew}");
    for (byte, name) in [(9, "on an empty line"), (10, "at the start of a line")] {
        for position in [TextPosition::upstream(byte), TextPosition::downstream(byte)] {
            let (left, drawn, size) = caret(&text, rtl, clip, most, position);
            assert!((drawn - left).abs() < 0.01, "{name}: {left} for {drawn}");
            assert!(left <= size.width, "{name}: {left} in {size:?}");
        }
    }

    // White space alone, behind which the caret is far past the side.
    let most = Size::new(20.0, line * 2.0);
    let end = TextPosition::upstream("alpha\n".len() + 12);
    let (left, drawn, size) = caret("alpha\n            \nbeta", ltr, clip, most, end);
    assert!(drawn > size.width + 1.0, "the white space hangs");
    assert_eq!(left, size.width);

    // The first letter of a line that starts at the side the box cuts.
    let word = natural(&TextSpan::new(hebrew)).width;
    let first = natural(&TextSpan::new("\u{5e9}")).width;
    for (width, at_side) in [(word - first * 0.5, true), (word - first * 1.5, false)] {
        let text = format!("a\n{hebrew}");
        for position in [TextPosition::upstream(2), TextPosition::downstream(2)] {
            let (left, drawn, size) =
                caret(&text, ltr, clip, Size::new(width, line * 2.0), position);
            assert!(drawn > size.width + 1.0);
            assert_eq!(left == size.width, at_side, "{position:?} in {size:?}");
        }
        // The last letter read is the first drawn: behind white space the others are between it
        // and the caret.
        let end = TextPosition::upstream(hebrew.len() + 6);
        let text = format!("{hebrew}      ");
        let (left, drawn, size) = caret(&text, ltr, clip, Size::new(width, line), end);
        assert!(drawn > word, "white space ends the line at its end");
        assert!(
            left > size.width,
            "other letters are cut: {left} in {size:?}"
        );
    }

    // An ellipsis the box cuts.
    let end = TextPosition::upstream("alpha beta".len());
    let most = Size::new(4.0, line);
    let (left, drawn, size) = caret("alpha beta", ltr, TextOverflow::Ellipsis, most, end);
    assert!(drawn > size.width, "the ellipsis runs past the box");
    assert_eq!(left, size.width);

    // A character of which only a rounding is inside.
    let before = natural(&TextSpan::new("alpha b")).width;
    for (more, at_side) in [(0.000_1, false), (0.5, true)] {
        let most = Size::new(before + more, line);
        let end = TextPosition::upstream("alpha be".len());
        let (left, _, size) = caret("alpha beta", ltr, clip, most, end);
        assert_eq!(left == size.width, at_side, "{more} of the letter is shown");
    }
}

/// A box too low for all lines keeps those that fit with an ellipsis, and every value predicts
/// the size and the baseline it commits there.
pub(super) fn harness_paragraph_predicts_its_layout_in_a_low_box() {
    let text = TextSpan::new("several words that take more than two lines of a narrow box");
    let line = natural(&text).height;
    let narrow = natural(&TextSpan::new("several words")).width;
    for overflow in EVERY {
        for wrap in [TextWrap::Wrap, TextWrap::NoWrap] {
            for lines in [0.5, 1.0, 2.0, 2.5, 100.0] {
                let most = BoxConstraints::new(0.0, narrow, 0.0, line * lines);
                let paragraph = unwrapped(text.clone(), overflow).with_wrap(wrap);
                let mut run = RenderTester::mount(box_node(paragraph).label("text"))
                    .with_constraints(most)
                    .run_layout();
                let checked = run.check_predictions();
                assert!(
                    checked.is_ok(),
                    "{overflow:?}, {wrap:?}, {lines} lines high: {checked:?}"
                );
                let kept = of_paragraph(&run, |paragraph| paragraph.painter().height());
                if overflow.is_ellipsis() && wrap.wraps() {
                    assert!(
                        kept <= (line * lines).max(line) + 0.01,
                        "{overflow:?} keeps the lines a box {lines} lines high holds: {kept}"
                    );
                }
            }
        }
    }
}

/// A paragraph with no room says what becomes of the rest, and one that loses nothing a reader sees
/// says nothing: half a pixel at a side, and the empty tenth under its last line.
#[test]
fn a_paragraph_says_when_its_text_has_no_room() {
    let words = |overflow| unwrapped(TextSpan::new("Some words"), overflow);
    let whole = {
        let run = shown(words(TextOverflow::Visible), Size::new(1000.0, 1000.0));
        of_paragraph(&run, |paragraph| paragraph.painter().size())
    };
    let wide = |by: f64| Size::new(whole.width - by, whole.height);
    let high = |part: f64| Size::new(whole.width, whole.height * (1.0 - part));
    let cases = [
        (TextOverflow::Visible, whole, None),
        (TextOverflow::Clip, wide(0.4), None),
        (TextOverflow::Clip, wide(0.7), Some(UnfitPart::Clipped)),
        (
            TextOverflow::Visible,
            wide(0.7),
            Some(UnfitPart::PaintedPast),
        ),
        (TextOverflow::Ellipsis, wide(9.0), None),
        (TextOverflow::Clip, high(0.09), None),
        (TextOverflow::Clip, high(0.11), Some(UnfitPart::Clipped)),
        (
            TextOverflow::Visible,
            high(0.11),
            Some(UnfitPart::PaintedPast),
        ),
    ];
    for (overflow, room, expected) in cases {
        let run = shown(words(overflow), room);
        let fit = run
            .owner()
            .audit_content_fit()
            .expect("the paragraph is painted");
        let rest = fit.misfits.first().map(|misfit| match &misfit.content {
            MisfitContent::Text(text) => text.rest,
            MisfitContent::Children { .. } => panic!("a paragraph of no children: {misfit:?}"),
        });
        assert_eq!(rest, expected, "{overflow:?} in {room:?} of {whole:?}");
    }
}

/// A paragraph that hides the hyphens of its lines is laid out again, and not twice for the same.
#[test]
fn hiding_a_hyphen_lays_the_paragraph_out_again() {
    let widths = |paragraph: RenderParagraph| {
        let run = shown(paragraph, Size::new(70.0, 100.0));
        of_paragraph(&run, |paragraph| {
            let lines = paragraph.painter().line_metrics();
            lines.iter().map(|line| line.width).collect::<Vec<_>>()
        })
    };
    let of = || RenderParagraph::new(TextSpan::new("inter\u{ad}national"), TextDirection::Ltr);
    let (manual, hidden) = (widths(of()), widths(of().with_hyphens(Hyphens::Hidden)));
    assert!(manual[0] > hidden[0] + 1.0, "{manual:?} and {hidden:?}");
    assert_eq!(manual[1], hidden[1]);

    let mut changed = of();
    let impact = changed.set_hyphens(Hyphens::Hidden);
    assert_eq!(
        impact,
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    );
    let again = changed.set_hyphens(Hyphens::Hidden);
    assert_eq!(again, RenderUpdateImpact::NONE);
    assert_eq!(widths(changed), hidden);
}

/// A paragraph that keeps the words of Korean is laid out again, and not twice for the same.
#[test]
fn keeping_the_words_of_korean_lays_the_paragraph_out_again() {
    let first_line = |paragraph: RenderParagraph| {
        let run = shown(paragraph, Size::new(60.0, 100.0));
        of_paragraph(&run, |paragraph| {
            paragraph.painter().line_metrics()[0].end_index
        })
    };
    let of = || RenderParagraph::new(TextSpan::new("대한민국의 국어"), TextDirection::Ltr);
    let word = "대한민국의 ".len();
    assert!(first_line(of()) < word);
    assert_eq!(
        first_line(of().with_word_break(WordBreak::KeepHangul)),
        word
    );

    let mut changed = of();
    assert_eq!(
        changed.set_word_break(WordBreak::KeepHangul),
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    );
    let again = changed.set_word_break(WordBreak::KeepHangul);
    assert_eq!(again, RenderUpdateImpact::NONE);
    assert_eq!(first_line(changed), word);
}

/// A box cuts its text where an ellipsis stands for some of it, the line limit drops some or the
/// edge clips some: not where the text is drawn past the box, nor where only white space is.
pub(super) fn harness_paragraph_is_cut_by_what_leaves_some_of_it_out() {
    let text = TextSpan::new("alpha beta gamma");
    let whole = natural(&text);
    let narrow = Size::new(whole.width / 2.0, whole.height);
    let low = Size::new(whole.width, whole.height / 2.0);
    let roomy = Size::new(400.0, 400.0);
    for overflow in EVERY {
        let clips = overflow != TextOverflow::Visible;
        let line = || unwrapped(text.clone(), overflow);
        let limited = unwrapped(TextSpan::new("alpha\nbeta"), overflow).with_max_lines(Some(1));
        let ended = |end: &str| {
            let text = format!("alpha beta gamma{end}");
            unwrapped(TextSpan::new(text), overflow).with_max_lines(Some(1))
        };
        let blank = unwrapped(TextSpan::new("\u{a0}\u{a0}\u{a0}\u{a0}"), overflow);
        for (case, paragraph, most, expected) in [
            ("room", line(), whole, false),
            ("narrow", line(), narrow, clips),
            ("low", line(), low, clips),
            ("line limit", limited, roomy, true),
            ("white space", blank, Size::new(2.0, whole.height), false),
            ("line break", ended("\n"), whole, false),
            (
                "an empty line below the box",
                unwrapped(TextSpan::new("alpha beta gamma\n"), overflow),
                whole,
                false,
            ),
            ("empty lines", ended("\n \n\n"), whole, false),
            ("words after them", ended("\n\nbeta"), whole, true),
        ] {
            assert!(
                !paragraph.is_cut(most),
                "{overflow:?}, {case}: not laid out"
            );
            let run = shown(paragraph, most);
            let size = run.box_geometry(run.id("text"));
            of_paragraph(&run, |paragraph| {
                assert_eq!(paragraph.is_cut(size), expected, "{overflow:?}, {case}");
            });
        }
    }
}

/// The listener hears whether the text is cut from the first layout and from each that changes it,
/// a turn from `Visible` to `Clip` included, which keeps the lines. One set later hears it too, and
/// one taken away hears nothing more.
pub(super) fn harness_paragraph_tells_whether_it_is_cut() {
    let listener = || {
        let heard = Rc::new(RefCell::new(Vec::new()));
        let listener = TextCutListener::new({
            let heard = Rc::clone(&heard);
            move |is_cut| heard.borrow_mut().push(is_cut)
        });
        (heard, listener)
    };
    let (first, second) = (listener(), listener());
    let text = TextSpan::new("alpha beta gamma");
    let whole = natural(&text);
    let mut paragraph = unwrapped(text.clone(), TextOverflow::Visible);
    let _ = paragraph.set_cut_listener(Some(first.1.clone()));
    let mut run = shown(paragraph, Size::new(whole.width / 2.0, whole.height));
    let id = run.id("text");
    let mut change = |change: &mut dyn FnMut(&mut RenderParagraph) -> RenderUpdateImpact| {
        update_render_object::<RenderParagraph>(run.owner_mut(), id, |paragraph| change(paragraph));
        run.pump();
    };
    assert_eq!(*first.0.borrow(), [false], "drawn past its box");
    change(&mut |paragraph| paragraph.set_overflow(TextOverflow::Clip));
    assert_eq!(*first.0.borrow(), [false, true], "clipped");
    change(&mut |paragraph| paragraph.set_overflow(TextOverflow::Ellipsis));
    assert_eq!(*first.0.borrow(), [false, true], "cut as it was");
    change(&mut |paragraph| paragraph.set_text(TextSpan::new("a")));
    assert_eq!(*first.0.borrow(), [false, true, false], "a text that fits");

    change(&mut |paragraph| {
        let same = paragraph.set_cut_listener(Some(first.1.clone()));
        assert_eq!(same, RenderUpdateImpact::NONE, "the listener it has");
        paragraph.set_cut_listener(Some(second.1.clone()))
    });
    assert_eq!(*second.0.borrow(), [false], "another listener");
    change(&mut |paragraph| {
        assert_eq!(paragraph.set_cut_listener(None), RenderUpdateImpact::NONE);
        paragraph.set_text(text.clone())
    });
    assert_eq!(*second.0.borrow(), [false], "taken away");
    assert_eq!(first.0.borrow().len(), 3, "replaced");
}

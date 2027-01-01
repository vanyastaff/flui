//! Static text inside a [`SelectionArea`] publishes runs and is selected by
//! assistive technology as one document (ADR-0214), read back through
//! `accesskit_consumer` as an adapter reads it.

use std::cell::RefCell;
use std::rc::Rc;

use crate::common::at_the_corner;
use accesskit::{
    Action, ActionData, ActionRequest, NodeId, Role, TextPosition, TextSelection, TreeId,
};
use flui_foundation::TextDirection;
use flui_objects::RenderParagraph;
use flui_platform::TargetPlatform;
use flui_protocol::audit::AuditRule;
use flui_semantics::ActionDecodeError;
use flui_testing::a11y::InvokeActionError;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::IntoView;
use flui_widgets::{
    Column, MergeSemantics, Row, SelectionArea, SelectionContainer, Semantics, SizedBox, Text,
};

/// An adapter's view of the tree the presentation publishes now.
fn consumer(t: &mut Tester) -> accesskit_consumer::Tree {
    accesskit_consumer::Tree::new(t.platform().accessibility_tree().raw().clone(), true)
}

/// Every node of `role` beneath the root, in tree order.
fn find_all(
    state: &accesskit_consumer::TreeState,
    role: Role,
) -> Vec<accesskit_consumer::NodeRef<'_>> {
    let mut found = Vec::new();
    let mut pending = vec![state.root()];
    while let Some(node) = pending.pop() {
        if node.role() == role {
            found.push(node);
        }
        let mut children: Vec<_> = node.children().collect();
        children.reverse();
        pending.extend(children);
    }
    found
}

/// The text runs a node publishes, in order.
fn runs_of(node: &accesskit_consumer::NodeRef<'_>) -> Vec<NodeId> {
    node.children()
        .filter(|child| child.role() == Role::TextRun)
        .map(|child| child.locate().0)
        .collect()
}

/// The static-text node whose value is `text`.
fn paragraph<'a>(
    state: &'a accesskit_consumer::TreeState,
    text: &str,
) -> accesskit_consumer::NodeRef<'a> {
    find_all(state, Role::Label)
        .into_iter()
        .find(|node| node.data().value() == Some(text))
        .unwrap_or_else(|| panic!("no static text {text:?} is published"))
}

fn selection_request(target: NodeId, anchor: TextPosition, focus: TextPosition) -> ActionRequest {
    ActionRequest {
        action: Action::SetTextSelection,
        target_tree: TreeId::ROOT,
        target_node: target,
        data: Some(ActionData::SetTextSelection(TextSelection {
            anchor,
            focus,
        })),
    }
}

fn at(run: NodeId, character_index: usize) -> TextPosition {
    TextPosition {
        node: run,
        character_index,
    }
}

/// An area over `child` that records each selected text it reports.
fn recorded_area(
    child: impl flui_view::IntoView,
) -> (SelectionArea, Rc<RefCell<Vec<Option<String>>>>) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    let area = SelectionArea::new(child).on_selection_changed(move |_ctx, change| {
        record.borrow_mut().push(
            change
                .selected
                .as_ref()
                .map(|selected| selected.text.clone()),
        );
    });
    (area, seen)
}

/// `view` in a Linux window, where an area offers its selection as the
/// primary selection.
fn mounted(view: impl IntoView) -> Tester {
    let window = WindowSpec::new(4000, 4000).platform(TargetPlatform::Linux);
    Tester::mount_in(at_the_corner(view), TestWindow::new(window))
}

/// Several paragraphs each publish runs under a document node that reads
/// text ranges; an RTL line publishes RTL runs; a line longer than 256
/// characters is cut into runs linked as one line.
#[test]
pub(crate) fn selection_area_text_publishes_runs() {
    let long = "a".repeat(300);
    let mut t = mounted(SelectionArea::new(Column::new((
        Text::new("Alpha beta"),
        Text::new("שלום עולם").direction(TextDirection::Rtl),
        Text::new(long.clone()),
    ))));
    let tree = consumer(&mut t);
    let state = tree.state();
    let documents = find_all(state, Role::Document);
    assert_eq!(documents.len(), 1, "the area is one document node");
    assert!(
        documents[0].supports_text_ranges(),
        "a document over runs reads text ranges"
    );
    for text in ["Alpha beta", "שלום עולם"] {
        let node = paragraph(state, text);
        assert!(node.supports_text_ranges(), "{text:?} reads by itself");
        assert!(!runs_of(&node).is_empty(), "{text:?} publishes its runs");
    }
    let rtl = paragraph(state, "שלום עולם");
    assert!(
        rtl.children()
            .filter(|run| run.role() == Role::TextRun)
            .all(|run| run.data().text_direction() == Some(accesskit::TextDirection::RightToLeft)),
        "an RTL line publishes RTL runs"
    );
    let long_runs: Vec<_> = paragraph(state, &long)
        .children()
        .filter(|run| run.role() == Role::TextRun)
        .collect();
    assert_eq!(
        long_runs.len(),
        2,
        "300 characters on one line are two runs"
    );
    assert_eq!(
        long_runs[0].data().next_on_line(),
        Some(long_runs[1].locate().0),
        "and read as one line"
    );
    assert_eq!(
        documents[0].document_range().text(),
        format!("Alpha betaשלום עולם{long}"),
        "the document reads every text beneath it"
    );
    t.finish();
}

/// A screen reader's selection inside one paragraph and across two reaches
/// the area's model, is reported, and is published back on the document.
#[test]
pub(crate) fn selection_area_accepts_assistive_selection() {
    let (area, seen) = recorded_area(Column::new((
        Text::new("Alpha beta"),
        Text::new("Gamma delta"),
    )));
    let mut t = mounted(area);
    let (first, second, document) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        (
            runs_of(&paragraph(state, "Alpha beta")),
            runs_of(&paragraph(state, "Gamma delta")),
            find_all(state, Role::Document)[0].locate().0,
        )
    };

    // Sent to a run, as an adapter does for a caret inside one paragraph.
    t.platform()
        .accessibility_action(selection_request(
            first[0],
            at(first[0], 0),
            at(first[0], 5),
        ))
        .expect("a selection in one paragraph is accepted");
    t.pump();
    // Sent to the document; the focus index past its run's end reads as the
    // run's end.
    t.platform()
        .accessibility_action(selection_request(
            document,
            at(first[0], 6),
            at(second[0], 99),
        ))
        .expect("a selection across paragraphs is accepted");
    t.pump();

    assert_eq!(
        *seen.borrow(),
        vec![
            Some("Alpha".to_owned()),
            Some("beta\nGamma delta".to_owned())
        ],
        "each selection is reported in reading order"
    );
    let tree = consumer(&mut t);
    let state = tree.state();
    let document = find_all(state, Role::Document)[0];
    let range = document
        .text_selection()
        .expect("the document publishes the selection");
    assert_eq!(
        range.text(),
        "betaGamma delta",
        "an adapter reads the selection"
    );
    t.finish();
}

/// An end in another area's runs, or in a run an edit retired, refuses the
/// whole request before the area sees it.
#[test]
pub(crate) fn selection_area_refuses_stale_or_foreign_positions() {
    let view = |text: &str| {
        Row::new((
            recorded_area(Text::new(text.to_owned())).0,
            SelectionArea::new(Text::new("Other")),
        ))
    };
    let mut t = mounted(view("Alpha\nBeta"));
    let (mine, foreign) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        (
            runs_of(&paragraph(state, "Alpha\nBeta")),
            runs_of(&paragraph(state, "Other")),
        )
    };
    let refused = |result: Result<flui_widgets::ActionOutcome, InvokeActionError>| {
        matches!(
            result,
            Err(InvokeActionError::Decode(
                ActionDecodeError::InvalidTextPosition { .. }
            ))
        )
    };
    assert!(
        refused(t.platform().accessibility_action(selection_request(
            mine[0],
            at(mine[0], 0),
            at(foreign[0], 1)
        ))),
        "an end in another area is refused"
    );

    t.replace_root(at_the_corner(view("Alpine")));
    let current = runs_of(&paragraph(consumer(&mut t).state(), "Alpine"));
    assert_eq!(current, mine[..1], "the edit took the second line away");
    assert!(
        refused(t.platform().accessibility_action(selection_request(
            current[0],
            at(current[0], 0),
            at(mine[1], 1)
        ))),
        "a current end with a stale one is refused"
    );

    // An area nested in another holds its own texts: the outer document
    // refuses ends in the inner one's runs.
    t.finish();
    let mut nested = mounted(SelectionArea::new(Column::new((
        Text::new("Outer"),
        SelectionArea::new(Text::new("Inner")),
    ))));
    let (outer, inner) = {
        let tree = consumer(&mut nested);
        let state = tree.state();
        (
            find_all(state, Role::Document)[0].locate().0,
            runs_of(&paragraph(state, "Inner")),
        )
    };
    assert!(
        refused(nested.platform().accessibility_action(selection_request(
            outer,
            at(inner[0], 0),
            at(inner[0], 2)
        ))),
        "an end in a nested area's runs is refused by the outer one"
    );
    nested.finish();
}

/// Under a merging ancestor the texts keep their runs and still take a
/// selection.
#[test]
pub(crate) fn selectable_text_under_a_merging_ancestor_keeps_its_runs() {
    let (area, seen) = recorded_area(Column::new((Text::new("Alpha"), Text::new("Beta"))));
    let mut t = mounted(MergeSemantics::new().child(area));
    let runs = runs_of(&paragraph(consumer(&mut t).state(), "Alpha"));
    assert!(!runs.is_empty(), "the runs survive the outer merge");
    t.platform()
        .accessibility_action(selection_request(runs[0], at(runs[0], 0), at(runs[0], 3)))
        .expect("and a selection in them is accepted");
    assert_eq!(*seen.borrow(), vec![Some("Alp".to_owned())]);
    t.finish();
}

/// Text outside an area, or opted out of one, is a label with no runs.
#[test]
pub(crate) fn static_text_outside_selection_area_publishes_no_runs() {
    let mut t = mounted(Column::new((
        Text::new("Plain"),
        SelectionArea::new(SelectionContainer::disabled(Text::new("Opted out"))),
    )));
    let tree = consumer(&mut t);
    let state = tree.state();
    assert!(
        find_all(state, Role::TextRun).is_empty(),
        "no text run is published"
    );
    assert!(!paragraph(state, "Plain").supports_text_ranges());
    assert!(
        t.platform()
            .accessibility_tree()
            .find_by_label("Opted out")
            .is_ok(),
        "opted-out text is still read, as plain text"
    );
    t.finish();
}

/// A text inside a merge inside the area is a nested merger: it keeps its
/// own node and its run nodes rather than joining the merged label.
#[test]
pub(crate) fn nested_merger_paragraph_keeps_its_run_nodes() {
    let mut t = mounted(SelectionArea::new(
        MergeSemantics::new().child(Row::new((Text::new("Alpha"), Text::new("Beta")))),
    ));
    let tree = consumer(&mut t);
    let state = tree.state();
    for text in ["Alpha", "Beta"] {
        assert!(
            !runs_of(&paragraph(state, text)).is_empty(),
            "{text:?} keeps its run nodes inside the merge"
        );
    }
    t.finish();
}

/// A control inside an area that an outer merger holds keeps its own node:
/// the area stops the merge without merging its descendants.
#[test]
pub(crate) fn a_control_inside_a_selection_area_under_an_outer_merger_keeps_its_node() {
    let mut t = mounted(
        MergeSemantics::new().child(Column::new((
            Text::new("Tile"),
            SelectionArea::new(Column::new((
                Text::new("Alpha"),
                Semantics::new()
                    .container(true)
                    .label("Go")
                    .on_click(|_ctx| {})
                    .child(SizedBox::new(20.0, 20.0)),
            ))),
        ))),
    );
    let tree = t.platform().accessibility_tree();
    let go = tree
        .find_by_label("Go")
        .expect("the control keeps its own node");
    assert!(go.supports_action(Action::Click), "and its action");
    assert!(
        tree.find_by_label("Tile").is_ok(),
        "the outer merge still holds the text outside the area"
    );
    t.expect_finding(
        AuditRule::NoKeyboard,
        "the control is told by its click alone",
    );
    t.finish();
}

/// A document selection naming a byte past its text, a byte inside a
/// character, or a text that is not beneath the document is published
/// snapped into the text, or withheld, and is never handed to an adapter as
/// a position its runs lack.
#[test]
pub(crate) fn a_document_selection_snaps_into_its_texts_or_is_withheld() {
    use flui_foundation::geometry::{Point, Rect, Size};
    use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
    use flui_semantics::SemanticsRole;
    use flui_semantics::{
        DocumentPosition, DocumentSelection, SemanticsAnchor, SemanticsConfiguration,
        SemanticsRegion, SemanticsRegionKey, TextContent, TextRun, TextRunParts,
    };
    use flui_widgets::CustomPaint;

    /// Static text "héllo" declaring `anchor`, one run, each character ten
    /// wide; 'é' is two bytes.
    #[derive(Debug)]
    struct Static(SemanticsAnchor);
    impl CustomPainter for Static {
        fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {}
        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
        fn semantics_regions(&self, size: Size) -> Vec<SemanticsRegion> {
            let mut parts = TextRunParts::new(
                "héllo",
                0,
                0,
                flui_foundation::TextDirection::Ltr,
                Rect::from_origin_size(Point::ZERO, Size::new(50.0, 10.0)),
            );
            for (index, length) in [1_u8, 2, 1, 1, 1].into_iter().enumerate() {
                parts.character_lengths.push(length);
                parts.character_positions.push(10.0 * index as f32);
                parts.character_widths.push(10.0);
            }
            let content = TextContent::try_new(vec![
                TextRun::try_new(parts).expect("a fixture run is well formed"),
            ])
            .expect("one run");
            let mut config = SemanticsConfiguration::new();
            config.set_label("héllo");
            config.add_anchor(self.0.clone());
            config.set_text_content(content);
            vec![SemanticsRegion::new(
                SemanticsRegionKey(1),
                Rect::from_origin_size(Point::ZERO, size),
                config,
            )]
        }
    }

    let text = SemanticsAnchor::new();
    let document = |anchor: DocumentPosition, focus: DocumentPosition| {
        Semantics::new()
            .role(SemanticsRole::Document)
            .merge_boundary(true)
            .document_selection(Some(DocumentSelection::new(anchor, focus)))
            .child(
                CustomPaint::new()
                    .size(Size::new(50.0, 10.0))
                    .painter(Static(text.clone())),
            )
    };
    let position = |byte| DocumentPosition::new(text.clone(), byte);
    let stale = DocumentPosition::new(SemanticsAnchor::new(), 0);
    for (case, anchor, focus, published) in [
        (
            "a byte inside 'é' snaps to its start",
            position(2),
            position(3),
            Some((1, 2)),
        ),
        (
            "a byte past the end snaps to the end",
            position(0),
            position(99),
            Some((0, 5)),
        ),
        (
            "an anchor naming no text withholds the selection",
            stale,
            position(1),
            None,
        ),
    ] {
        let mut t = mounted(document(anchor, focus));
        let tree = consumer(&mut t);
        let state = tree.state();
        let node = find_all(state, Role::Document)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("{case}: the document is published"));
        let selection = node.data().text_selection().map(|selection| {
            (
                selection.anchor.character_index,
                selection.focus.character_index,
            )
        });
        assert_eq!(selection, published, "{case}");
        // What an adapter does with it: never panics on a published end.
        if let Some(range) = node.text_selection() {
            let _ = range.text();
        }
        t.finish();
    }
}

/// Links in selectable text keep a node and a handler each, so wrapping
/// linked text in an area changes neither link navigation nor activation.
///
/// Red-check: make a linked selectable paragraph merge its descendants
/// (the two links fold into one node with the last handler).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -                    config.set_merge_boundary(true);
/// +                    config.set_merging_semantics_of_descendants(true);
/// ```
#[test]
pub(crate) fn links_in_a_selection_area_keep_their_own_nodes() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::Text;

    let opened = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&opened);
    let mut t = mounted(SelectionArea::new(
        Text::rich(TextSpan::with_children(vec![
            TextSpan::new("Read the "),
            TextSpan::new("terms").with_link("app://terms"),
            TextSpan::new(" and the "),
            TextSpan::new("privacy notice").with_link("app://privacy"),
        ]))
        .on_link(move |_ctx, link| record.borrow_mut().push(link.to_string())),
    ));
    let (terms, privacy) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        let links = find_all(state, Role::Link);
        let labels: Vec<_> = links
            .iter()
            .map(accesskit_consumer::NodeRef::label)
            .collect();
        assert_eq!(
            labels,
            [Some("terms".to_owned()), Some("privacy notice".to_owned())],
            "each link keeps its own node"
        );
        (links[0].locate().0, links[1].locate().0)
    };
    for link in [privacy, terms] {
        t.platform()
            .accessibility_action(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: link,
                data: None,
            })
            .expect("a link node is activated");
        t.pump();
    }
    assert_eq!(
        *opened.borrow(),
        ["app://privacy", "app://terms"],
        "each link opens its own target"
    );
    t.finish();
}

/// An end between the pieces of a grapheme cut for the 255-byte run limit
/// snaps to the grapheme's start, so no user-perceived character is split.
///
/// Red-check: snap ends to a `char` boundary only (the report holds half of
/// the long grapheme).
/// ```diff
/// /crates/flui-widgets/src/text/selection_area/mod.rs
/// -            let byte = text_boundaries::grapheme_floor(&text, at.byte());
/// +            let byte = text.floor_char_boundary(at.byte());
/// ```
#[test]
pub(crate) fn an_assistive_end_inside_a_long_grapheme_snaps_to_its_start() {
    let grapheme = format!("e{}", "\u{301}".repeat(130));
    let text = format!("ab{grapheme}c");
    let (area, seen) = recorded_area(Text::new(text.clone()));
    let mut t = mounted(area);
    let runs = {
        let tree = consumer(&mut t);
        let state = tree.state();
        let node = paragraph(state, &text);
        let runs = runs_of(&node);
        let characters: usize = node
            .children()
            .filter(|run| run.role() == Role::TextRun)
            .map(|run| run.data().character_lengths().len())
            .sum();
        assert_eq!(
            characters, 5,
            "the long grapheme is published as two pieces"
        );
        runs
    };
    assert_eq!(runs.len(), 1, "one line is one run");
    t.platform()
        .accessibility_action(selection_request(runs[0], at(runs[0], 0), at(runs[0], 3)))
        .expect("a selection inside one paragraph is accepted");
    t.pump();
    assert_eq!(
        *seen.borrow(),
        vec![Some("ab".to_owned())],
        "the end inside the grapheme moves to its start"
    );
    t.finish();
}

/// An offstage paragraph between two selected ones is not in the document,
/// so it is not in the selected text either.
///
/// Red-check: order and keep every mounted text by its layout, not by what is
/// published (the report holds "Hidden" between the two visible texts).
/// ```diff
/// src/text/selection_area/order.rs
/// -                        published,
/// +                        published: published.filter(|_| false),
/// @@
/// -            None => (is_empty() || is_document_text(self.owner, &entry.subtree)) && shown(),
/// +            None => true,
/// ```
#[test]
pub(crate) fn offstage_text_is_left_out_of_the_selection() {
    use flui_objects::CrossAxisAlignment;
    use flui_widgets::Offstage;

    let (area, seen) = recorded_area(
        // Start-aligned, the offstage text is laid out where "Omega" is, so only its not being
        // presented keeps it from reading between the two.
        Column::new((
            Text::new("Alpha"),
            Offstage::new().child(Text::new("Hidden")),
            Text::new("Omega"),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start),
    );
    let mut t = mounted(area);
    let (first, last) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        (
            runs_of(&paragraph(state, "Alpha")),
            runs_of(&paragraph(state, "Omega")),
        )
    };
    t.platform()
        .accessibility_action(selection_request(first[0], at(first[0], 0), at(last[0], 5)))
        .expect("a selection across the visible texts is accepted");
    t.pump();
    assert_eq!(
        *seen.borrow(),
        vec![Some("Alpha\nOmega".to_owned())],
        "the offstage text is not selected"
    );
    t.finish();
}

/// A frame request that panics while a selection commits still lets the area's
/// listener hear of it, and the failure is reported, not unwound into it.
///
/// Red-check: let a failing frame request unwind into the caller that asked
/// for it.
/// ```diff
/// /crates/flui-view/src/owner/external_build_inbox.rs
/// -        wake.contain(|| self.request_frame_if_needed(has_fresh_work, request_frame));
/// +        let _ = self.request_frame_if_needed(has_fresh_work, request_frame);
/// ```
#[test]
pub(crate) fn a_panicking_wake_still_reports_the_committed_selection() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    // An element keeps the frame-request hook of its mount, so the hook is
    // installed before the area mounts and armed once it has.
    let armed = Arc::new(AtomicBool::new(false));
    let mut t = mounted(SizedBox::new(1.0, 1.0));
    let arm = Arc::clone(&armed);
    t.platform().with_build_owner(|owner| {
        owner.set_on_build_scheduled(move || {
            assert!(!arm.load(Ordering::SeqCst), "the frame request failed");
        });
    });
    let (area, seen) = recorded_area(Text::new("Alpha beta"));
    t.replace_root(at_the_corner(area));
    t.pump();
    let runs = {
        let tree = consumer(&mut t);
        runs_of(&paragraph(tree.state(), "Alpha beta"))
    };
    armed.store(true, Ordering::SeqCst);
    let ((), log) = flui_testing::log_capture::capture(|| {
        t.platform()
            .accessibility_action(selection_request(runs[0], at(runs[0], 0), at(runs[0], 5)))
            .expect("the selection is accepted");
    });
    armed.store(false, Ordering::SeqCst);
    assert!(
        log.contains("a frame request failed"),
        "the wake's failure is reported: {log}"
    );
    assert_eq!(
        *seen.borrow(),
        vec![Some("Alpha".to_owned())],
        "the listener heard of the committed selection"
    );
    t.finish();
}

/// A document reads its texts where they are laid out: line by line from the
/// top, along each line in the area's direction, whatever order the tree
/// holds them in. A selection from the first text read to the last reports
/// them in that order.
///
/// Red-check: leave a document's children in tree order (every case but
/// the RTL row reads its texts in authored order).
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/semantics.rs
/// -    children.extend(order.into_iter().filter_map(|index| slots[index].take()));
/// +    children.extend(slots.into_iter().flatten());
/// ```
#[test]
pub(crate) fn a_document_reads_its_texts_where_they_are_laid_out() {
    use flui_objects::CrossAxisAlignment;
    use flui_objects::VerticalDirection;
    use flui_painting::typography::TextStyle;
    use flui_view::{BoxedView, ViewExt};
    use flui_widgets::prelude::Axis;
    use flui_widgets::{Directionality, Positioned, Row, SizedBox, Stack, Wrap};

    fn cell(text: &'static str) -> SizedBox {
        SizedBox::new(60.0, 20.0).child(Text::new(text))
    }
    type Case = (&'static str, TextDirection, BoxedView, [&'static str; 3]);
    let cases: Vec<Case> = vec![
        (
            "a column laid out upwards reads from the top",
            TextDirection::Ltr,
            Column::new((Text::new("Aa"), Text::new("Bb"), Text::new("Cc")))
                .vertical_direction(VerticalDirection::Up)
                .boxed(),
            ["Cc", "Bb", "Aa"],
        ),
        (
            "a stack reads its texts by where they are placed",
            TextDirection::Ltr,
            SizedBox::new(200.0, 120.0)
                .child(Stack::new((
                    Positioned::new(Text::new("Aa")).top(80.0).left(0.0),
                    Positioned::new(Text::new("Bb")).top(0.0).left(100.0),
                    Positioned::new(Text::new("Cc")).top(0.0).left(0.0),
                )))
                .boxed(),
            ["Cc", "Bb", "Aa"],
        ),
        (
            "a row in a right-to-left area reads from the right",
            TextDirection::Rtl,
            Row::new((Text::new("Aa"), Text::new("Bb"), Text::new("Cc"))).boxed(),
            ["Aa", "Bb", "Cc"],
        ),
        (
            "a wrap that runs down in columns reads across them",
            TextDirection::Ltr,
            SizedBox::new(200.0, 50.0)
                .child(Wrap::new((cell("Aa"), cell("Bb"), cell("Cc"))).direction(Axis::Vertical))
                .boxed(),
            ["Aa", "Cc", "Bb"],
        ),
        (
            "a small text beside a tall one shares its line",
            TextDirection::Ltr,
            Directionality::new(
                TextDirection::Rtl,
                Row::new((
                    Text::new("Aa").style(TextStyle::new().with_font_size(40.0)),
                    Text::new("Bb").style(TextStyle::new().with_font_size(10.0)),
                    Text::new("Cc").style(TextStyle::new().with_font_size(40.0)),
                ))
                .cross_axis_alignment(CrossAxisAlignment::End),
            )
            .boxed(),
            ["Cc", "Bb", "Aa"],
        ),
    ];
    for (name, direction, content, expected) in cases {
        let (area, seen) = recorded_area(content);
        let mut t = mounted(Directionality::new(direction, area));
        let (first, last, text) = {
            let tree = consumer(&mut t);
            let state = tree.state();
            (
                runs_of(&paragraph(state, expected[0])),
                runs_of(&paragraph(state, expected[2])),
                find_all(state, Role::Document)[0].document_range().text(),
            )
        };
        assert_eq!(text, expected.concat(), "{name}: the document's reading");
        t.platform()
            .accessibility_action(selection_request(first[0], at(first[0], 0), at(last[0], 2)))
            .expect("a selection across the texts is accepted");
        t.pump();
        assert_eq!(
            *seen.borrow(),
            vec![Some(expected.join("\n"))],
            "{name}: the report reads as the document does"
        );
        t.finish();
    }
}

/// A paragraph cut by a line limit contributes only its shown lines to a
/// selection that runs past it, as its runs do.
///
/// Red-check: extract each passed-over text to its authored end (the report
/// holds "hidden").
/// ```diff
/// src/text/selection_area/order.rs
/// -                range: shown..end.min(text.shown).max(shown),
/// +                range: start..end,
/// ```
#[test]
pub(crate) fn a_line_limit_bounds_what_a_paragraph_reports() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::Text;

    let (area, seen) = recorded_area(Column::new((
        Text::rich(TextSpan::new("shown\nhidden")).max_lines(1),
        Text::new("Omega"),
    )));
    let mut t = mounted(area);
    let (first, last) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        let document = find_all(state, Role::Document)[0];
        assert!(
            !document.document_range().text().contains("hidden"),
            "the cut line publishes no runs"
        );
        let first = find_all(state, Role::Label)
            .into_iter()
            .find(|node| {
                node.data()
                    .value()
                    .is_some_and(|value| value.starts_with("shown"))
            })
            .expect("the cut paragraph is published");
        (runs_of(&first), runs_of(&paragraph(state, "Omega")))
    };
    t.platform()
        .accessibility_action(selection_request(first[0], at(first[0], 0), at(last[0], 5)))
        .expect("a selection across both texts is accepted");
    t.pump();
    assert_eq!(
        *seen.borrow(),
        vec![Some("shown\nOmega".to_owned())],
        "the cut line is not reported"
    );
    t.expect_finding(AuditRule::TextCut, "the second line is cut on purpose");
    t.finish();
}

/// A text cut by its overflow publishes the runs of all of it, those an ellipsis stands for
/// among them, and a selection from the first to the last reports the whole text.
#[test]
pub(crate) fn a_cut_text_is_read_and_reported_whole() {
    use flui_painting::typography::{TextOverflow, TextWrap};
    use flui_widgets::SizedBox;

    const NAME: &str = "Quarterly report for the board.pdf";
    for overflow in [
        TextOverflow::Visible,
        TextOverflow::Clip,
        TextOverflow::Ellipsis,
        TextOverflow::StartEllipsis,
        TextOverflow::MiddleEllipsis,
    ] {
        let text = Text::new(NAME).wrap(TextWrap::NoWrap).overflow(overflow);
        let (area, seen) = recorded_area(SizedBox::width(200.0).child(text));
        let mut t = mounted(area);
        let (runs, end) = {
            let tree = consumer(&mut t);
            let state = tree.state();
            let document = find_all(state, Role::Document)[0];
            assert_eq!(document.document_range().text(), NAME, "{overflow:?}");
            let label = paragraph(state, NAME);
            let last = label.children().last().expect("a run");
            (runs_of(&label), last.data().character_lengths().len())
        };
        let last = runs[runs.len() - 1];
        t.platform()
            .accessibility_action(selection_request(runs[0], at(runs[0], 0), at(last, end)))
            .expect("a selection of the whole text is accepted");
        t.pump();
        assert_eq!(*seen.borrow(), [Some(NAME.to_owned())], "{overflow:?}");
        if matches!(overflow, TextOverflow::Visible | TextOverflow::Clip) {
            let rule = if overflow == TextOverflow::Clip {
                AuditRule::TextCut
            } else {
                AuditRule::ContentOverflow
            };
            t.expect_finding(rule, "the text has no room");
        }
        t.finish();
    }
}

/// Text under a subtree that blocks user actions takes no assistive
/// selection, through its own runs or as an end of a selection sent to the
/// document (ADR-0216 §1).
///
/// Red-check: route a blocked text's selection to the document (the area
/// accepts it and reports "Blocked").
/// ```diff
/// /crates/flui-semantics/src/owner.rs
/// -            if text.config().blocks_user_actions() {
/// -                return None;
/// -            }
/// ```
#[test]
pub(crate) fn blocked_text_refuses_assistive_selection() {
    let (area, seen) = recorded_area(Column::new((
        Text::new("Alpha"),
        Semantics::new()
            .block_user_actions(true)
            .child(Text::new("Blocked")),
    )));
    let mut t = mounted(area);
    let (open, blocked, document) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        (
            runs_of(&paragraph(state, "Alpha")),
            runs_of(&paragraph(state, "Blocked")),
            find_all(state, Role::Document)[0].locate().0,
        )
    };
    t.platform()
        .accessibility_action(selection_request(
            blocked[0],
            at(blocked[0], 0),
            at(blocked[0], 3),
        ))
        .expect_err("a blocked text refuses a selection in its runs");
    t.platform()
        .accessibility_action(selection_request(
            document,
            at(open[0], 0),
            at(blocked[0], 3),
        ))
        .expect_err("a document refuses an end in a blocked text");
    t.pump();
    assert!(seen.borrow().is_empty(), "the area saw no selection");
    t.finish();
}

/// A text whose semantics label is empty publishes nothing, so a selection
/// across it does not report it.
///
/// Red-check: keep every mounted text in the order (the report holds
/// "silent").
/// ```diff
/// src/text/selection_area/order.rs
/// -            Some(published) => published.contains_key(&entry.anchor) || (is_empty() && shown()),
/// +            Some(_) => true,
/// ```
#[test]
pub(crate) fn a_silenced_text_is_left_out_of_the_selection() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::Text;

    let (area, seen) = recorded_area(Column::new((
        Text::new("Alpha"),
        Text::rich(TextSpan::new("silent").with_semantics_label("")),
        Text::new("Omega"),
    )));
    let mut t = mounted(area);
    let (first, last) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        (
            runs_of(&paragraph(state, "Alpha")),
            runs_of(&paragraph(state, "Omega")),
        )
    };
    t.platform()
        .accessibility_action(selection_request(first[0], at(first[0], 0), at(last[0], 5)))
        .expect("a selection across the published texts is accepted");
    t.pump();
    assert_eq!(
        *seen.borrow(),
        vec![Some("Alpha\nOmega".to_owned())],
        "the silenced text is not selected"
    );
    t.finish();
}

/// A span's accessibility override is the reading of a region of its own,
/// and the region holds the span's runs, its authored text: an
/// abbreviation reads as its word and selects as its letters, a silenced
/// span is a hidden region whose characters a selection across it still
/// covers, and a link keeps its override as its name.
///
/// Red-check: read a selectable text that overrides a span through its
/// label (the text holds its runs itself, so no region holds "Hi ").
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -        } else if is_read_in_parts() {
/// -            Reading::Regions
/// +        } else if is_read_in_parts() {
/// +            Reading::Label
/// ```
/// Red-check: publish no region for a silenced span (its runs have no owner,
/// so the text keeps them all).
/// ```diff
/// /crates/flui-objects/src/text/paragraph/links.rs
/// -            if silenced && !hosting {
/// +            if silenced {
/// ```
#[test]
pub(crate) fn span_overrides_read_their_override_and_hold_their_runs() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::Text;

    let (area, seen) = recorded_area(Column::new((
        Text::rich(TextSpan::new("Dr.").with_semantics_label("Doctor")),
        Text::rich(TextSpan::with_children(vec![
            TextSpan::new("Hi "),
            TextSpan::new("secret").with_semantics_label(""),
            TextSpan::new(" there"),
        ])),
        Text::rich(TextSpan::with_children(vec![
            TextSpan::new("Read the "),
            TextSpan::new("EULA")
                .with_link("app://terms")
                .with_semantics_label("license agreement"),
        ]))
        .on_link(|_ctx, _link| {}),
    )));
    let mut t = mounted(area);
    let (document, hi, there) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        let labels = find_all(state, Role::Label);
        let doctor = labels
            .iter()
            .find(|node| node.label().as_deref() == Some("Doctor"))
            .expect("the override is a region's reading");
        assert_eq!(run_values(doctor), ["Dr."]);
        let hi = labels
            .iter()
            .find(|node| run_values(node) == ["Hi "])
            .expect("the text before the silenced span holds its runs");
        let generic = find_all(state, Role::GenericContainer);
        let silenced = labels
            .iter()
            .chain(&generic)
            .find(|node| run_values(node) == ["secret"])
            .expect("the silenced span holds its runs");
        assert!(silenced.is_hidden(), "the silenced span reads as nothing");
        assert_eq!(silenced.label(), None);
        let there = labels
            .iter()
            .find(|node| run_values(node) == [" there"])
            .expect("the text after the silenced span holds its runs");
        let link = &find_all(state, Role::Link)[0];
        assert_eq!(link.label().as_deref(), Some("license agreement"));
        assert_eq!(run_values(link), ["EULA"]);
        (
            find_all(state, Role::Document)[0].locate().0,
            runs_of(hi)[0],
            runs_of(there)[0],
        )
    };
    t.platform()
        .accessibility_action(selection_request(document, at(hi, 0), at(there, 6)))
        .expect("a selection across the silenced span is accepted");
    t.pump();
    assert_eq!(
        seen.borrow().last().cloned().flatten().as_deref(),
        Some("Hi secret there"),
        "the selection covers the silenced characters"
    );
    t.finish();
}

/// The painted selection of every paragraph, sorted so the rows read
/// independently of render-tree order.
fn painted_selections(t: &mut Tester) -> Vec<Option<std::ops::Range<usize>>> {
    let read = t
        .frame()
        .read_all::<RenderParagraph, _>(RenderParagraph::selection);
    let mut selections: Vec<_> = read.into_iter().map(|(_, selection)| selection).collect();
    selections.sort_by_key(|range| range.as_ref().map(|range| (range.start, range.end)));
    selections
}

/// The selection highlights each text it covers, a text between its ends
/// whole, and moves off the texts a later selection leaves.
///
/// Red-check: never hand the paragraphs their parts (every paragraph
/// reports `None`).
/// ```diff
/// src/text/selection_area/mod.rs
/// -            *entry.part.borrow_mut() = part;
/// +            drop(part);
/// ```
#[test]
pub(crate) fn a_selection_highlights_the_parts_it_covers() {
    let (area, _seen) = recorded_area(Column::new((
        Text::new("Alpha beta"),
        Text::new("Gamma delta"),
        Text::new("Omega"),
    )));
    let mut t = mounted(area);
    let (first, last) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        (
            runs_of(&paragraph(state, "Alpha beta")),
            runs_of(&paragraph(state, "Omega")),
        )
    };
    t.platform()
        .accessibility_action(selection_request(first[0], at(first[0], 6), at(last[0], 2)))
        .expect("a selection across three texts is accepted");
    t.pump();
    assert_eq!(
        painted_selections(&mut t),
        [Some(0..2), Some(0..11), Some(6..10)],
        "each text paints its part, the middle one whole"
    );
    t.platform()
        .accessibility_action(selection_request(last[0], at(last[0], 1), at(last[0], 4)))
        .expect("a selection in one text is accepted");
    t.pump();
    assert_eq!(
        painted_selections(&mut t),
        [None, None, Some(1..4)],
        "the texts the selection left paint nothing"
    );
    t.finish();
}

/// A text edited while selected highlights what it holds now: a text between
/// the selection's ends stays covered whole, and the text the selection
/// starts in stays covered to its end.
///
/// Red-check: bound a part that runs to its text's end by the length the text
/// had at selection time (the edited texts keep `6..10` and `0..11`).
/// ```diff
/// src/text/selection_area/order.rs
/// -                None => (text.text.len(), CoverBound::Edge),
/// +                None => (text.text.len(), CoverBound::At(text.text.len())),
/// ```
#[test]
pub(crate) fn an_edited_text_keeps_its_highlight_current() {
    let view = |first: &str, middle: &str| {
        SelectionArea::new(Column::new((
            Text::new(first.to_owned()),
            Text::new(middle.to_owned()),
            Text::new("Omega"),
        )))
    };
    let mut t = mounted(view("Alpha beta", "Gamma delta"));
    let (first, last) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        (
            runs_of(&paragraph(state, "Alpha beta")),
            runs_of(&paragraph(state, "Omega")),
        )
    };
    t.platform()
        .accessibility_action(selection_request(first[0], at(first[0], 6), at(last[0], 2)))
        .expect("a selection across three texts is accepted");
    t.pump();
    t.replace_root(at_the_corner(view(
        "Alpha beta gamma",
        "Gamma delta epsilon",
    )));
    assert_eq!(
        painted_selections(&mut t),
        [Some(0..2), Some(0..19), Some(6..16)],
        "the edited texts highlight their new text"
    );
    t.replace_root(at_the_corner(view("Alpha", "Gamma")));
    assert_eq!(
        painted_selections(&mut t),
        [None, Some(0..2), Some(0..5)],
        "a text shrunk under the selection's start highlights nothing"
    );
    t.finish();
}

/// The highlight takes the area's own style, else the nearest
/// `DefaultSelectionStyle`'s, else the default.
///
/// Red-check: ignore the area's own style (the first case paints the
/// inherited colour).
/// ```diff
/// src/text/selection_area/mod.rs
/// -            .or_else(|| DefaultSelectionStyle::maybe_of(ctx))
/// +            .filter(|_| false)
/// +            .or_else(|| DefaultSelectionStyle::maybe_of(ctx))
/// ```
#[test]
pub(crate) fn the_highlight_colour_follows_the_area_style() {
    use flui_painting::styling::Color;
    use flui_widgets::{DefaultSelectionStyle, SelectionStyle};

    let own = SelectionStyle::new(Color::RED, Color::BLACK);
    let inherited = SelectionStyle::new(Color::GREEN, Color::BLACK);
    for (wrap, own_style, expected) in [
        (true, true, own.active),
        (true, false, inherited.active),
        (false, false, SelectionStyle::default().active),
    ] {
        let area = SelectionArea::new(Text::new("Alpha"));
        let area = if own_style { area.style(own) } else { area };
        let mut t = if wrap {
            mounted(DefaultSelectionStyle::new(inherited, area))
        } else {
            mounted(area)
        };
        let runs = {
            let tree = consumer(&mut t);
            runs_of(&paragraph(tree.state(), "Alpha"))
        };
        t.platform()
            .accessibility_action(selection_request(runs[0], at(runs[0], 0), at(runs[0], 3)))
            .expect("a selection is accepted");
        t.pump();
        let colors = t
            .frame()
            .read_all::<RenderParagraph, _>(RenderParagraph::selection_color);
        assert_eq!(
            colors[0].1, expected,
            "own style {own_style}, inherited {wrap}"
        );
        t.finish();
    }
}

/// An area's selection is offered as the primary selection and read when
/// asked, so it answers with what the area holds selected then; another
/// application selecting takes it, the next selection claims again, and a
/// collapsed selection lets go.
///
/// Fails without the change: nothing claimed the primary selection.
#[test]
pub(crate) fn selection_area_offers_its_selection_as_the_primary_selection() {
    let mut t = mounted(SelectionArea::new(Column::new((
        Text::new("Alpha beta"),
        Text::new("Gamma delta"),
    ))));
    let (first, second) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        (
            runs_of(&paragraph(state, "Alpha beta")),
            runs_of(&paragraph(state, "Gamma delta")),
        )
    };
    let primary = t.platform().primary_selection();
    let mut select = |anchor: TextPosition, focus: TextPosition| {
        t.platform()
            .accessibility_action(selection_request(first[0], anchor, focus))
            .expect("the selection is accepted");
        t.pump();
    };

    select(at(first[0], 0), at(first[0], 5));
    assert_eq!(primary.text().as_deref(), Some("Alpha"));
    select(at(first[0], 6), at(second[0], 5));
    assert_eq!(
        primary.text().as_deref(),
        Some("beta\nGamma"),
        "the claim reads the selection when asked"
    );

    primary.select("elsewhere");
    assert!(!primary.is_claimed(), "another application selected");
    select(at(second[0], 6), at(second[0], 11));
    assert_eq!(primary.text().as_deref(), Some("delta"), "claimed again");

    select(at(second[0], 2), at(second[0], 2));
    assert!(!primary.is_claimed(), "a collapsed selection lets go");
    t.finish();
}

/// A paragraph rebuilt with other text keeps the selection's stored ends,
/// which may now split a character: the primary selection answers with the
/// ends snapped against the text as it is, as the highlight paints it.
#[test]
pub(crate) fn the_primary_selection_snaps_to_a_paragraph_rebuilt_since() {
    let mut t = mounted(SelectionArea::new(Column::new((Text::new("Hello"),))));
    let first = runs_of(&paragraph(consumer(&mut t).state(), "Hello"));
    let primary = t.platform().primary_selection();
    t.platform()
        .accessibility_action(selection_request(
            first[0],
            at(first[0], 0),
            at(first[0], 4),
        ))
        .expect("the selection is accepted");
    t.pump();
    assert_eq!(primary.text().as_deref(), Some("Hell"));

    t.replace_root(at_the_corner(SelectionArea::new(Column::new((Text::new(
        "東京",
    ),)))));
    t.pump();
    assert_eq!(
        primary.text().as_deref(),
        Some("東"),
        "byte 4 splits 京, so the end moves down to the boundary before it"
    );
    t.finish();
}

/// The values of the text runs a node holds, in order.
fn run_values(node: &accesskit_consumer::NodeRef<'_>) -> Vec<String> {
    node.children()
        .filter(|child| child.role() == Role::TextRun)
        .map(|child| child.data().value().unwrap_or_default().to_owned())
        .collect()
}

/// "Read the terms and the privacy notice", its two stretches of link
/// routed, in an area that records what it selects.
fn linked_area(width: f64) -> (Tester, Rc<RefCell<Vec<Option<String>>>>) {
    use flui_painting::typography::TextSpan;
    use flui_widgets::Text;

    let (area, seen) = recorded_area(
        SizedBox::new(width, 400.0).child(
            Text::rich(TextSpan::with_children(vec![
                TextSpan::new("Read the "),
                TextSpan::new("terms").with_link("app://terms"),
                TextSpan::new(" and the "),
                TextSpan::new("privacy notice").with_link("app://privacy"),
            ]))
            .on_link(|_ctx, _link| {}),
        ),
    );
    (mounted(area), seen)
}

/// Selectable text with links publishes runs too: each link and each
/// stretch between links holds the runs of its own text, so an assistive
/// selection reaches into a link and past it, and the links keep their
/// nodes.
///
/// Red-check: cut no runs at link edges (a run spans "Read the terms", so
/// no region holds runs).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -            self.interaction().runs.region_edges(self.cuts())
/// +            Vec::new()
/// ```
/// Red-check: leave the runs on the paragraph (a link holds none).
/// ```diff
/// /crates/flui-objects/src/text/paragraph/links.rs
/// -            host_runs(&mut regions, &spans, run_ranges);
/// +            drop(spans);
/// ```
#[test]
pub(crate) fn links_in_selectable_text_hold_their_own_runs() {
    let (mut t, seen) = linked_area(4000.0);
    let (document, before, privacy) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        let links = find_all(state, Role::Link);
        assert_eq!(run_values(&links[0]), ["terms"]);
        assert_eq!(run_values(&links[1]), ["privacy notice"]);
        let before = find_all(state, Role::Label)
            .into_iter()
            .find(|node| run_values(node) == ["Read the "])
            .expect("the text before the first link holds its runs");
        let text = before.parent().expect("the stretch is in its text");
        assert_eq!(
            (text.data().value(), run_values(&text).len()),
            (None, 0),
            "the text's reading is its regions'"
        );
        (
            find_all(state, Role::Document)[0].locate().0,
            runs_of(&before)[0],
            runs_of(&links[1])[0],
        )
    };
    t.platform()
        .accessibility_action(selection_request(document, at(before, 5), at(privacy, 7)))
        .expect("a selection into a link is accepted");
    t.pump();
    assert_eq!(
        seen.borrow().last().cloned().flatten().as_deref(),
        Some("the terms and the privacy")
    );
    t.finish();
}

/// A link that wraps holds a run on each of its lines, and an assistive
/// selection from one to the other selects the whole link.
///
/// Red-check: leave the runs on the paragraph (the link holds none).
/// ```diff
/// /crates/flui-objects/src/text/paragraph/links.rs
/// -            host_runs(&mut regions, &spans, run_ranges);
/// +            drop(spans);
/// ```
#[test]
pub(crate) fn a_wrapped_link_holds_a_run_on_each_line() {
    let (mut t, seen) = linked_area(60.0);
    let (document, runs) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        let privacy = find_all(state, Role::Link)
            .into_iter()
            .find(|link| link.label().as_deref() == Some("privacy notice"))
            .expect("the second link is published");
        let values = run_values(&privacy);
        assert!(values.len() >= 2, "the link wraps: {values:?}");
        assert_eq!(values.concat(), "privacy notice");
        (
            find_all(state, Role::Document)[0].locate().0,
            runs_of(&privacy),
        )
    };
    let last = *runs.last().expect("runs");
    t.platform()
        .accessibility_action(selection_request(document, at(runs[0], 0), at(last, 99)))
        .expect("a selection across the link's lines is accepted");
    t.pump();
    assert_eq!(
        seen.borrow().last().cloned().flatten().as_deref(),
        Some("privacy notice")
    );
    t.finish();
}

/// Text that moved takes the runs its links hold along: each lies on its link, which is a node
/// between the text the run is laid out in and the run.
///
/// Red-check: give the node of a region an origin of its own (its runs move off it).
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/semantics/placing.rs
/// -        let window = above.unwrap_or(Offset::ZERO) + origin;
/// +        let own = matches!(node.source, SemanticsSource::Region(_));
/// +        let origin = if own { Offset::new(0.0, 5.0) } else { origin };
/// +        let window = above.unwrap_or(Offset::ZERO) + origin;
/// ```
#[test]
pub(crate) fn the_runs_a_link_holds_lie_on_it_wherever_the_text_moved() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::Transform;

    let moved = |dy: f64| {
        SelectionArea::new(
            Transform::translate(0.0, dy).child(
                Text::rich(TextSpan::with_children(vec![
                    TextSpan::new("Read the "),
                    TextSpan::new("terms").with_link("app://terms"),
                ]))
                .on_link(|_ctx, _link| {}),
            ),
        )
    };
    let mut t = mounted(moved(0.0));
    let mut top = None;
    for dy in [0.0, 30.0, 70.0] {
        t.replace_root(at_the_corner(moved(dy)));
        t.pump();
        let tree = consumer(&mut t);
        let link = find_all(tree.state(), Role::Link)[0];
        let run = link.children().next().expect("the link holds its run");
        let [link, run] = [link, run].map(|node| node.bounding_box().expect("it has an area"));
        assert!(
            (link.x0 - run.x0).abs() < 1.0 && (link.y0 - run.y0).abs() < 1.0,
            "moved by {dy}: the link lies at {link:?}, its run at {run:?}"
        );
        let first = *top.get_or_insert(run.y0);
        assert!((run.y0 - first - dy).abs() < 0.01, "moved by {dy}: {run:?}");
    }
    t.finish();
}

/// The text of `linked_area`, its links routed to a handler that does
/// nothing.
fn linked_text() -> flui_widgets::LinkedText {
    use flui_painting::typography::TextSpan;

    flui_widgets::Text::rich(TextSpan::with_children(vec![
        TextSpan::new("Read the "),
        TextSpan::new("terms").with_link("app://terms"),
        TextSpan::new(" and the "),
        TextSpan::new("privacy notice").with_link("app://privacy"),
    ]))
    .on_link(|_ctx, _link| {})
}

/// A link a clip leaves out of the tree leaves its runs with no region, so
/// the text keeps every run, in an update to a live adapter as in a full
/// tree, and no run is listed under two nodes.
///
/// Red-check: let the regions the clip kept hold their runs (the dropped
/// link's runs reach no node, which the adapter refuses).
/// ```diff
/// /crates/flui-semantics/src/tree.rs
/// -        !ranges.is_empty() && next == runs
/// +        !ranges.is_empty()
/// ```
#[test]
pub(crate) fn a_clipped_link_leaves_its_runs_with_the_text() {
    use flui_foundation::geometry::Rect;
    use flui_widgets::ClipRect;

    let view = |height: f64| {
        recorded_area(
            SizedBox::new(60.0, 400.0).child(
                ClipRect::new()
                    .clipper(Rect::from_ltwh(0.0, 0.0, 60.0, height))
                    .child(linked_text()),
            ),
        )
        .0
    };
    let mut t = mounted(view(400.0));
    let live = Rc::new(std::cell::RefCell::new(consumer(&mut t)));
    let delivered = Rc::clone(&live);
    t.platform().pipeline_owner().with_mut(|owner| {
        owner.set_semantics_update_callback(Rc::new(move |packet| {
            delivered
                .borrow_mut()
                .update_and_process_changes(packet.clone(), &mut NoChanges);
        }));
    });
    t.replace_root(at_the_corner(view(18.0)));
    t.pump();
    // The same page built as it ends up, whose tree is published whole.
    let mut whole = mounted(view(18.0));
    let full = consumer(&mut whole);
    whole.finish();
    let live = live.borrow();
    for (tree, name) in [(&full, "full"), (&*live, "live")] {
        let state = tree.state();
        let links = find_all(state, Role::Link);
        assert!(links.len() < 2, "{name}: the clip drops a link");
        assert!(
            links.iter().all(|link| run_values(link).is_empty()),
            "{name}: no link holds runs while another lost its node"
        );
        let text = find_all(state, Role::Label)
            .into_iter()
            .find(|node| !run_values(node).is_empty())
            .expect("one static text holds the runs");
        assert_eq!(
            run_values(&text).concat(),
            "Read the terms and the privacy notice",
            "{name}: the text holds every run"
        );
        assert_eq!(
            find_all(state, Role::TextRun).len(),
            run_values(&text).len(),
            "{name}: each run is listed once"
        );
    }
    t.finish();
}

/// A link that starts inside a grapheme cluster (a combining accent after
/// plain text) cannot hold whole runs, so the text keeps them all.
///
/// Red-check: give each run to the region holding its first byte (the run
/// "é" crosses into the link but is held by the text before it).
/// ```diff
/// /crates/flui-objects/src/text/paragraph/links.rs
/// -            .position(|span| span.contains(&run.start) && run.end <= span.end)
/// +            .position(|span| span.contains(&run.start))
/// ```
#[test]
pub(crate) fn a_link_inside_a_cluster_leaves_the_runs_with_the_text() {
    use flui_painting::typography::TextSpan;

    let mut t = mounted(SelectionArea::new(
        flui_widgets::Text::rich(TextSpan::with_children(vec![
            TextSpan::new("Cafe"),
            TextSpan::new("\u{301} menu").with_link("app://menu"),
        ]))
        .on_link(|_ctx, _link| {}),
    ));
    let tree = consumer(&mut t);
    let state = tree.state();
    let links = find_all(state, Role::Link);
    assert_eq!(links.len(), 1);
    assert_eq!(run_values(&links[0]), Vec::<String>::new());
    let text = links[0].parent().expect("the link is in its text");
    assert_eq!(run_values(&text).concat(), "Cafe\u{301} menu");
    t.finish();
}

/// Linked selectable text under a merging ancestor keeps its node, its link
/// nodes and their runs: the merge stops at the text.
///
/// Red-check: let a linked selectable text be a plain boundary (the merge
/// absorbs it and its links, and no run is published).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -                    config.set_merge_boundary(true);
/// ```
#[test]
pub(crate) fn linked_text_under_a_merging_ancestor_keeps_its_runs() {
    let mut t = mounted(SelectionArea::new(
        MergeSemantics::new().child(linked_text()),
    ));
    let tree = consumer(&mut t);
    let state = tree.state();
    let links = find_all(state, Role::Link);
    assert_eq!(links.len(), 2, "each link keeps its node");
    assert_eq!(run_values(&links[0]), ["terms"]);
    assert_eq!(run_values(&links[1]), ["privacy notice"]);
    t.finish();
}

/// Linked selectable text whose runs no transform can place publishes no
/// runs, and its regions hold none, rather than tripping the assembly.
///
/// Red-check: check the regions' ranges against the published text (the
/// debug assertion fires on the withheld runs).
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/semantics.rs
/// -    debug_assert_hosted_runs(authored_runs, &authored);
/// +    let published = config.text_content().map(|content| content.run_count());
/// +    debug_assert_hosted_runs(published, &authored);
/// ```
#[test]
pub(crate) fn linked_text_too_large_to_place_withholds_its_runs() {
    use flui_widgets::Transform;

    let mut t = mounted(SelectionArea::new(
        Transform::scale(1e39, 1.0).child(linked_text()),
    ));
    let tree = consumer(&mut t);
    let state = tree.state();
    assert_eq!(find_all(state, Role::TextRun).len(), 0);
    t.expect_finding(AuditRule::Unreachable, "no place holds the links");
    t.finish();
}

/// A change handler that ignores the changes.
struct NoChanges;

impl accesskit_consumer::TreeChangeHandler for NoChanges {
    fn node_added(&mut self, _: &accesskit_consumer::NodeRef<'_>) {}
    fn node_updated(
        &mut self,
        _: &accesskit_consumer::NodeRef<'_>,
        _: &accesskit_consumer::NodeRef<'_>,
    ) {
    }
    fn focus_moved(
        &mut self,
        _: Option<&accesskit_consumer::NodeRef<'_>>,
        _: Option<&accesskit_consumer::NodeRef<'_>>,
    ) {
    }
    fn node_removed(&mut self, _: &accesskit_consumer::NodeRef<'_>) {}
}

/// The character a widget stands at is a run of its own over the widget's box, held by the piece
/// of text it ends, which has no label where it holds nothing else. An assistive selection
/// reaches across it, and into a text inside a widget.
#[test]
fn a_selectable_paragraph_hosts_a_placeholders_run_in_a_region() {
    let content = flui_widgets::InlineContentBuilder::new()
        .text("by ")
        .widget(SizedBox::new(24.0, 10.0))
        .widget(Text::new("Ada"))
        .text(" today")
        .build();
    let (area, seen) = recorded_area(Column::new((Text::rich(content), Text::new("Second"))));
    let mut t = mounted(area);
    let (document, first, name, last) = {
        let tree = consumer(&mut t);
        let state = tree.state();
        let mut holding: Vec<_> = Vec::new();
        for role in [Role::Label, Role::GenericContainer, Role::Unknown] {
            holding.extend(find_all(state, role));
        }
        holding.retain(|node| !run_values(node).is_empty());
        let holder = |values: &[&str]| {
            *holding
                .iter()
                .find(|node| run_values(node) == values)
                .unwrap_or_else(|| {
                    let all: Vec<_> = holding.iter().map(run_values).collect();
                    panic!("no node holds {values:?}: {all:?}")
                })
        };
        let first = holder(&["by ", "\u{fffc}"]);
        let boxed = first.children().nth(1).and_then(|run| run.bounding_box());
        let boxed = boxed.expect("the run has a box");
        assert!((boxed.width() - 24.0).abs() < 0.01, "{boxed:?}");
        let bare = holder(&["\u{fffc}"]);
        assert_eq!((bare.data().value(), bare.data().label()), (None, None));
        (
            find_all(state, Role::Document)[0].locate().0,
            runs_of(&first)[0],
            runs_of(&holder(&["Ada"]))[0],
            runs_of(&holder(&[" today"]))[0],
        )
    };
    for (anchor, focus, expected) in [
        (at(first, 0), at(last, 6), "by Ada today"),
        (at(first, 0), at(name, 2), "by Ad"),
    ] {
        t.platform()
            .accessibility_action(selection_request(document, anchor, focus))
            .expect("the selection is accepted");
        t.pump();
        assert_eq!(
            seen.borrow().last().cloned().flatten().as_deref(),
            Some(expected)
        );
    }
    t.finish();
}

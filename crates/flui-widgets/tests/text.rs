//! Layout test for [`Text`] — proves the widget measures real text headlessly
//! through `RenderParagraph` (a non-empty box), and that it composes as a leaf
//! inside other widgets.
//!
//! The tests run on the scenario tester, except those that need a read it does
//! not give: a paragraph's intrinsics, the window's cursor and an assistive
//! technology's focus request. Those stay
//! on the `lay_out` harness, and each says which read it waits for.

use std::cell::RefCell;
use std::rc::Rc;

use crate::common::{lay_out, loose};
use flui_foundation::geometry::{Rect, Size};
use flui_objects::RenderParagraph;
use flui_painting::typography::TextStyle;
use flui_platform::SystemPreferences;
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::HeldPointer;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::matcher::exists;
use flui_testing::scenario::{Find, Tester, find};
use flui_view::IntoView;
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_widgets::{DefaultTextStyle, Text};

/// `view` under loose constraints of `side` by `side`.
fn loose_space(side: f64, view: impl IntoView) -> Constrain {
    Constrain::loose(Size::new(side, side)).child(view)
}

/// Report a system text scale of `scale` and present the frame that lays the
/// text out at it.
fn scale_system_text(t: &mut Tester, scale: f64) {
    t.platform().set_system_preferences(
        SystemPreferences::default()
            .with_text_scale(scale)
            .expect("supported scale"),
    );
    t.pump();
}

/// The glyph boxes of the plain-text bytes `START..END` of a paragraph, in its
/// own coordinates, one per line: a read [`Frame::read_all`] copies out.
///
/// [`Frame::read_all`]: flui_testing::frame::Frame::read_all
fn selection<const START: usize, const END: usize>(paragraph: &RenderParagraph) -> Vec<Rect<f64>> {
    paragraph
        .painter()
        .boxes_for_selection(START, END)
        .into_iter()
        .map(|text_box| text_box.rect)
        .collect()
}

/// The window rectangles of the glyph boxes `boxes` reads from the `nth`
/// paragraph of the window, in tree order, as it laid them out last.
fn glyph_rects(
    t: &mut Tester,
    nth: usize,
    boxes: fn(&RenderParagraph) -> Vec<Rect<f64>>,
) -> Vec<Rect<f64>> {
    let read = t.frame().read_all::<RenderParagraph, _>(boxes);
    let (geometry, boxes) = read
        .into_iter()
        .nth(nth)
        .unwrap_or_else(|| panic!("the window holds a paragraph at {nth}"));
    let origin = geometry
        .rect()
        .expect("the paragraph is laid out and placed");
    boxes
        .into_iter()
        .map(|rect| {
            Rect::from_ltwh(
                origin.left() + rect.left(),
                origin.top() + rect.top(),
                rect.width(),
                rect.height(),
            )
        })
        .collect()
}

/// The window point in the middle of the glyphs `boxes` reads from the `nth`
/// paragraph.
fn glyph_middle(
    t: &mut Tester,
    nth: usize,
    boxes: fn(&RenderParagraph) -> Vec<Rect<f64>>,
) -> LogicalPoint {
    let middle = glyph_rects(t, nth, boxes)
        .into_iter()
        .reduce(|bounds, rect| bounds.union(&rect))
        .expect("the range has glyphs")
        .center();
    LogicalPoint::new(middle.x, middle.y)
}

/// An icon's authored sizing policy applies to its box and painted glyph once.
#[test]
pub(crate) fn icon_text_sizing_keeps_box_and_glyph_together() {
    use flui_foundation::{TextScaleProfile, TextSize, TextSizeRequest};
    use flui_painting::DrawOp;
    use flui_painting::TextSizing;
    use flui_painting::glyphs::FontRegistry;
    use flui_view::ViewExt;
    use flui_widgets::{Icon, IconData, IconTheme, IconThemeData};

    for (code, theme_size, explicit_size, scaling, side) in [
        (Some(0xe88a), None, None, None, 24.0),
        (Some(0xe88a), Some(18.0), None, Some(false), 18.0),
        (Some(0xe88a), Some(18.0), Some(27.5), Some(false), 27.5),
        (Some(0xe88a), Some(18.0), None, Some(true), 18.0),
        (Some(0xe88a), Some(18.0), Some(27.5), Some(true), 27.5),
        (None, Some(18.0), None, Some(false), 18.0),
        (None, Some(18.0), None, Some(true), 18.0),
        (Some(0xd800), Some(18.0), None, Some(true), 18.0),
    ] {
        let content = || {
            let icon = match code {
                Some(code) => Icon::new(IconData::new(code).with_font_family("Material Icons")),
                None => Icon::none(),
            };
            let icon = match explicit_size {
                Some(size) => icon.size(size),
                None => icon,
            };
            IconTheme::new(
                {
                    let mut theme = IconThemeData::default();
                    theme.size = theme_size;
                    theme.apply_text_scaling = scaling;
                    theme
                },
                crate::media_query_fields::StaticChild {
                    inner: icon.boxed(),
                },
            )
        };
        let view = |text_sizing| {
            MediaQuery::new(
                MediaQueryData {
                    text_sizing,
                    ..MediaQueryData::default()
                },
                content(),
            )
        };
        let exact = |answers: [f64; 3]| {
            TextSizing::exact([18.0, 24.0, 27.5].into_iter().zip(answers).map(
                |(authored, answer)| {
                    (
                        TextSizeRequest {
                            size: TextSize::try_new(authored).expect("icon authored size"),
                            profile: TextScaleProfile::Body,
                        },
                        TextSize::try_new(answer).expect("resolved icon size"),
                    )
                },
            ))
            .expect("distinct icon requests")
        };
        for tight in [false, true] {
            let space = |text_sizing| {
                let space = if tight {
                    Constrain::tight(Size::new(40.25, 33.75))
                } else {
                    Constrain::loose(Size::new(10_000.0, 10_000.0))
                };
                space.child(view(text_sizing))
            };
            let icon = |t: &mut Tester| {
                t.frame()
                    .only::<flui_objects::RenderIcon>()
                    .expect("the view forms one icon")
            };
            let mut t = Tester::mount(space(TextSizing::fixed()));
            let icon_id = icon(&mut t).render;
            let answer_index = [18.0, 24.0, 27.5]
                .iter()
                .position(|size| *size == side)
                .expect("authored fixture size");
            let mut policies: Vec<_> = [1.0, 2.0, 0.75, 1.0 / 64.0, 64.0, 1.0]
                .into_iter()
                .map(|factor| {
                    (
                        TextSizing::linear(factor).expect("linear icon policy"),
                        side * factor,
                    )
                })
                .collect();
            for answers in [[29.0, 36.0, 43.25], [31.5, 37.0, 49.0]] {
                policies.push((exact(answers), answers[answer_index]));
            }
            policies.push((TextSizing::fixed(), side));
            for (policy, resolved) in policies {
                t.replace_root(space(policy));
                let expected = if scaling == Some(true) {
                    resolved
                } else {
                    side
                };
                let laid_icon = icon(&mut t);
                let box_size = laid_icon.size.expect("laid out box");
                // BoxProtocol normalizes constraints to hundredths. The actual
                // raster size must retain the authored fractional value below.
                let allocated = if tight {
                    crate::common::size(40.25, 33.75)
                } else {
                    crate::common::size(expected, expected)
                };
                assert!(
                    (box_size.width - allocated.width).abs() <= 0.005 + f64::EPSILON
                        && (box_size.height - allocated.height).abs() <= 0.005 + f64::EPSILON,
                    "icon box must use resolved size within constraints: actual={box_size:?}, allocated={allocated:?}"
                );
                assert_eq!(laid_icon.render, icon_id);
                let mut registry = FontRegistry::new();
                let mut painted = 0;
                for command in t.frame().draw_list() {
                    if let DrawOp::Paragraph { paragraph, .. } = command.op {
                        for run in paragraph.runs() {
                            let key = registry.prepare_run(&run).expect("real icon face");
                            for glyph in run.placed_glyphs(key, (0.0, 0.0), (0.0, 0.0), 1.0) {
                                assert_ne!(glyph.key.glyph_id(), 0, "the icon must not be tofu");
                                // The painted key holds the run's size,
                                // rounded to the key's step.
                                assert_eq!(
                                    glyph.key.size(),
                                    flui_painting::glyphs::GlyphKey::rounded_size(run.font_size()),
                                    "the painted icon is keyed at its run's size"
                                );
                                assert_eq!(
                                    f64::from(run.font_size()),
                                    expected,
                                    "painted icon retains resolved size under constraints: theme={theme_size:?}, explicit={explicit_size:?}, scaling={scaling:?}, tight={tight}"
                                );
                                painted += 1;
                            }
                        }
                    }
                }
                assert_eq!(
                    painted,
                    usize::from(code.is_some_and(|point| char::from_u32(point).is_some())),
                    "one actual glyph must reach paint; absent or invalid icons only reserve space"
                );
            }
            t.finish();
        }
    }
}

/// Only an authored icon description is exposed to assistive technology.
#[test]
pub(crate) fn icon_labels_reach_the_assembled_accessibility_tree() {
    use flui_protocol::tree::Node;
    use flui_protocol::wire::Role;
    use flui_testing::scenario::tree::nodes_below_window;
    use flui_widgets::{Icon, IconData};

    for code in [Some(0xe88a), None, Some(0xd800)] {
        let view = |label: Option<&str>| {
            let icon = match code {
                Some(code) => Icon::new(IconData::new(code).with_font_family("Material Icons")),
                None => Icon::none(),
            };
            match label {
                Some(label) => icon.semantic_label(label),
                None => icon,
            }
        };
        let icon = |t: &mut Tester| {
            t.frame()
                .only::<flui_objects::RenderIcon>()
                .expect("the view forms one icon")
                .render
        };
        let mut t = Tester::mount(loose_space(100.0, view(None)));
        let id = icon(&mut t);
        for label in [None, Some("Open home"), Some("Go home"), None] {
            t.replace_root(loose_space(100.0, view(label)));
            assert_eq!(icon(&mut t), id);
            let tree = t.snapshot();
            let named: Vec<&Node> = nodes_below_window(&tree)
                .into_iter()
                .filter(|node| node.name.is_some())
                .collect();
            assert!(
                named
                    .iter()
                    .all(|node| node.name.as_deref() != Some("\u{e88a}")),
                "a codepoint is not an icon description"
            );
            match label {
                Some(label) => {
                    assert_eq!(
                        named.len(),
                        1,
                        "a labelled icon is one node, including an absent glyph: {named:?}"
                    );
                    assert_eq!(named[0].name.as_deref(), Some(label));
                    assert_ne!(
                        named[0].role,
                        Role::Image,
                        "an icon names what holds it, with no role of its own"
                    );
                }
                None => assert!(
                    named.is_empty(),
                    "decorative icons are not announced: {named:?}"
                ),
            }
        }
        t.finish();
    }
}

/// The system text scale grows each span once, from that span's own size.
///
/// Spans of different sizes, unstyled text, ambient styles and a fixed span
/// sit under the runtime's root policy with no provider of their own. The
/// paragraph's intrinsics agree with its layout under every scale, and
/// clearing the observation restores the authored geometry.
///
/// Stays on the widget harness: the scenario tester reads no intrinsic
/// dimension of a render object.
#[test]
pub(crate) fn the_system_text_scale_grows_each_span_once() {
    use flui_foundation::TextSizingIntent;
    use flui_painting::DrawOp;
    use flui_painting::glyphs::FontRegistry;
    use flui_painting::typography::TextSpan;
    use flui_platform::SystemPreferences;
    use flui_rendering::storage::IntrinsicDimension;
    use flui_view::ViewExt;

    fn fixed(size: f64) -> TextStyle {
        sized(size).with_sizing(TextSizingIntent::Fixed)
    }
    fn sized(size: f64) -> TextStyle {
        TextStyle::default().with_font_size(size)
    }
    let cases = [
        (
            "spans of different sizes, unstyled text and a fixed span",
            Text::rich(TextSpan::with_children(vec![
                TextSpan::new("unstyled "),
                TextSpan::styled("fixed ", fixed(20.0)),
                TextSpan::styled("small ", sized(12.0)),
                TextSpan::styled("large", sized(20.0)),
            ]))
            .boxed(),
            vec![14.0, 20.0, 12.0, 20.0],
            vec![28.0, 20.0, 24.0, 40.0],
        ),
        (
            "an ambient style is scaled by the paragraph, not before it",
            DefaultTextStyle::new(sized(18.0), Text::new("ambient")).boxed(),
            vec![18.0],
            vec![36.0],
        ),
        (
            "an ambient fixed style keeps its subtree at the authored size",
            DefaultTextStyle::new(fixed(18.0), Text::new("ambient")).boxed(),
            vec![18.0],
            vec![18.0],
        ),
        (
            "a RichText keeps its spans' authored sizes, as Flutter's scales by none",
            flui_widgets::RichText::new(TextSpan::styled("rich", sized(16.0))).boxed(),
            vec![16.0],
            vec![16.0],
        ),
    ];
    // Painted glyph sizes span by span: runs come in visual order, and a
    // fallback face can split one span into neighbouring runs of one size.
    let glyph_sizes = |laid: &crate::common::LaidOut| {
        let mut registry = FontRegistry::new();
        let mut sizes = Vec::new();
        for command in laid.draw_ops() {
            let DrawOp::Paragraph { paragraph, .. } = command.op else {
                continue;
            };
            for run in paragraph.runs() {
                let key = registry.prepare_run(&run).expect("real text face");
                sizes.extend(
                    run.placed_glyphs(key, (0.0, 0.0), (0.0, 0.0), 1.0)
                        .map(|glyph| glyph.key.size()),
                );
            }
        }
        sizes.dedup();
        sizes
    };
    // Intrinsics and layout must measure the same resolved sizes.
    let geometry = |laid: &crate::common::LaidOut, id| {
        let size = laid.size(id);
        let max_width = laid.intrinsic_dimension(id, IntrinsicDimension::MaxWidth, f64::INFINITY);
        let height = laid.intrinsic_dimension(id, IntrinsicDimension::MinHeight, size.width);
        assert!(
            (max_width - size.width).abs() < 0.01 && (height - size.height).abs() < 0.01,
            "intrinsics measure what layout laid out: size={size:?}, max width={max_width}, height={height}"
        );
        size
    };

    for (case, view, authored, doubled) in cases {
        let mut laid = lay_out(view, loose(10_000.0));
        let id = laid.find_by_render_type("RenderParagraph");
        assert_eq!(glyph_sizes(&laid), authored, "{case}");
        let original = geometry(&laid, id);

        laid.set_system_preferences(
            SystemPreferences::default()
                .with_text_scale(2.0)
                .expect("supported scale"),
        );
        laid.tick();
        assert_eq!(laid.find_by_render_type("RenderParagraph"), id, "{case}");
        assert_eq!(glyph_sizes(&laid), doubled, "{case}");
        let scaled = geometry(&laid, id);
        if authored == doubled {
            assert_eq!(scaled, original, "{case}");
        } else {
            assert!(
                scaled.width > original.width && scaled.height > original.height,
                "{case}: original={original:?}, scaled={scaled:?}"
            );
        }

        laid.set_system_preferences(SystemPreferences::default());
        laid.tick();
        assert_eq!(glyph_sizes(&laid), authored, "{case}");
        assert_eq!(geometry(&laid, id), original, "{case}");
    }
}

/// The size of the one paragraph `view` lays out under loose constraints of
/// `side` by `side`.
fn paragraph_size(side: f64, view: impl IntoView) -> Size {
    let mut t = Tester::mount(loose_space(side, view));
    let size = t
        .frame()
        .only::<RenderParagraph>()
        .expect("the view forms one paragraph")
        .size
        .expect("the paragraph is laid out");
    t.finish();
    size
}

/// A preference must reach paragraph layout, not merely a data-reader widget.
#[test]
pub(crate) fn media_text_scaling_changes_the_laid_out_text() {
    /// `view` under a `MediaQuery` that scales text by `factor`.
    fn scaled_by(factor: f64, view: impl IntoView) -> MediaQuery {
        MediaQuery::new(
            MediaQueryData {
                text_sizing: flui_painting::TextSizing::linear(factor)
                    .expect("admitted preference"),
                ..MediaQueryData::default()
            },
            view,
        )
    }
    // Invalid policies cannot be authored through a writable scalar field.
    // Finite arithmetic overflow is separately refused by measurement.
    for factor in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        assert!(flui_painting::TextSizing::linear(factor).is_err());
    }
    // Exercise snapshot admission through the actual paragraph consumer. A
    // failed native observation falls back to unknown, never a non-finite size.
    let text =
        |content: &'static str| Text::new(content).style(TextStyle::default().with_font_size(16.0));
    for observed in [f64::MAX, f64::from_bits(1)] {
        let preferences = SystemPreferences::default()
            .with_text_scale(observed)
            .unwrap_or_default();
        let scale = preferences.text_scale().unwrap_or(1.0);
        assert_eq!(
            paragraph_size(1000.0, scaled_by(scale, text("safe preference"))),
            paragraph_size(1000.0, text("safe preference"))
        );
    }
    for observed in [1.0 / 64.0, 64.0] {
        let preferences = SystemPreferences::default()
            .with_text_scale(observed)
            .expect("supported scale boundary");
        let scale = preferences.text_scale().expect("observed scale");
        let size = paragraph_size(100_000.0, scaled_by(scale, text("boundary")));
        assert!(size.width.is_finite() && size.width > 0.0);
        assert!(size.height.is_finite() && size.height > 0.0);
    }
    let normal_size = paragraph_size(
        1000.0,
        MediaQuery::new(MediaQueryData::default(), text("accessibility sizing")),
    );
    let enlarged_size = paragraph_size(1000.0, scaled_by(2.0, text("accessibility sizing")));
    assert!(normal_size.width > 0.0 && normal_size.height > 0.0);
    assert!(
        enlarged_size.width > normal_size.width * 1.5
            && enlarged_size.height > normal_size.height * 1.5,
        "text scaling must enlarge the shaped paragraph: normal={normal_size:?}, enlarged={enlarged_size:?}"
    );

    // A `RichText` reads no `MediaQuery`, as Flutter's reads none: it scales
    // by the sizing it is given, which `Text` takes from the `MediaQuery`.
    let rich = |sizing: Option<flui_painting::TextSizing>| {
        let paragraph = flui_widgets::RichText::new(flui_painting::typography::TextSpan::styled(
            "accessibility sizing",
            TextStyle::default().with_font_size(16.0),
        ));
        let paragraph = match sizing {
            Some(sizing) => paragraph.text_sizing(sizing),
            None => paragraph,
        };
        paragraph_size(1000.0, scaled_by(2.0, paragraph))
    };
    assert_eq!(
        rich(None),
        normal_size,
        "a RichText under an enlarging MediaQuery keeps its size"
    );
    assert_eq!(
        rich(Some(
            flui_painting::TextSizing::linear(2.0).expect("valid test policy")
        )),
        enlarged_size,
        "a RichText given the sizing scales by it"
    );
}

// ============================================================================
// Directionality
// ============================================================================

/// A rich `Text` puts its span tree beneath the ambient style and passes the
/// ambient weight adjustment on; a `RichText` keeps its spans as authored and
/// the adjustment it is given, none by default.
#[test]
pub(crate) fn a_rich_text_reads_the_style_and_weight_around_it() {
    use flui_objects::RenderParagraph;
    use flui_painting::typography::{InlineSpan, TextSpan};
    use flui_view::{BoxedView, ViewExt};
    use flui_widgets::RichText;

    fn sized(size: f64) -> TextStyle {
        TextStyle::default().with_font_size(size)
    }
    let tree = || TextSpan::new("ab").with_child(TextSpan::styled("cd", sized(12.0)));
    // The laid-out paragraph's text and weight adjustment.
    let read = |view: BoxedView| {
        let mut t = Tester::mount(loose_space(1000.0, view));
        let read = t
            .frame()
            .read_all::<RenderParagraph, _>(|paragraph: &RenderParagraph| {
                let painter = paragraph.painter();
                (painter.text().cloned(), painter.font_weight_adjustment())
            });
        let [(_, (text, adjustment))] = <[_; 1]>::try_from(read)
            .unwrap_or_else(|read| panic!("the view forms {} paragraphs, not one", read.len()));
        t.finish();
        (text.expect("the paragraph has text"), adjustment)
    };
    let root_size = |text: &InlineSpan| match text {
        InlineSpan::Text(span) => span
            .style
            .as_ref()
            .and_then(flui_painting::typography::TextStyle::font_size),
        InlineSpan::Placeholder(_) => None,
    };
    let bold = |view: BoxedView| {
        MediaQuery::new(
            MediaQueryData {
                font_weight_adjustment: 300,
                ..MediaQueryData::default()
            },
            view,
        )
        .boxed()
    };

    let (text, adjustment) = read(DefaultTextStyle::new(sized(18.0), Text::rich(tree())).boxed());
    assert_eq!(text.to_plain_text(), "abcd", "the tree's text, and only it");
    assert_eq!(root_size(&text), Some(18.0), "beneath the ambient style");
    assert_eq!(adjustment, 0, "no MediaQuery adjusts no weight");

    let (text, _) = read(Text::rich(tree()).boxed());
    assert_eq!(
        text,
        InlineSpan::from(tree()),
        "no ambient style leaves the tree as authored"
    );

    let (_, adjustment) = read(bold(Text::rich(tree()).boxed()));
    assert_eq!(
        adjustment, 300,
        "a rich Text passes the ambient adjustment on"
    );

    let (text, adjustment) =
        read(DefaultTextStyle::new(sized(18.0), bold(RichText::new(tree()).boxed())).boxed());
    assert_eq!(
        (text, adjustment),
        (InlineSpan::from(tree()), 0),
        "a RichText reads neither the style nor the adjustment around it"
    );
    let (_, adjustment) = read(RichText::new(tree()).font_weight_adjustment(300).boxed());
    assert_eq!(
        adjustment, 300,
        "a RichText takes the adjustment it is given"
    );

    let described = format!(
        "{:?}",
        Text::rich(tree())
            .style(sized(31.5))
            .align(flui_painting::typography::TextAlign::Center)
            .direction(flui_foundation::TextDirection::Rtl)
            .max_lines(7)
            .on_link(|_ctx, _link| {})
    );
    // The tree's own spans name no such values, so each comes from its field.
    assert!(
        described.starts_with("LinkedText { text: Text {")
            && described.contains("content: Rich(")
            && ["31.5", "Center", "Rtl", "Some(7)"]
                .iter()
                .all(|field| described.contains(field)),
        "a text describes its content, style and layout, and that its links open: {described}"
    );
}

/// A run with no direction of its own reads the ambient `Directionality`: in RTL
/// its paragraph is right-to-left and start-aligned glyphs sit at the right
/// edge, flipping the ambient direction re-lays the same paragraph, and with no
/// `Directionality` above it the run is left-to-right. A linked run and a run
/// in a selection area follow it too.
#[test]
pub(crate) fn a_text_run_reads_the_ambient_direction_unless_it_names_one() {
    use flui_foundation::TextDirection;
    use flui_painting::typography::TextSpan;
    use flui_view::{BoxedView, ViewExt};
    use flui_widgets::{Directionality, RichText, SelectionArea};

    // The paragraph's render object, its direction and the left edge of its glyphs.
    let read = |t: &mut Tester| {
        let read = t
            .frame()
            .read_all::<RenderParagraph, _>(|paragraph: &RenderParagraph| {
                let glyphs = paragraph.painter().boxes_for_selection(0, 3);
                let left = glyphs
                    .iter()
                    .map(|text_box| text_box.rect.left())
                    .fold(f64::INFINITY, f64::min);
                (
                    paragraph.painter().text_direction(),
                    left,
                    glyphs.is_empty(),
                )
            });
        let [(geometry, (direction, left, empty))] = <[_; 1]>::try_from(read)
            .unwrap_or_else(|read| panic!("the view forms {} paragraphs, not one", read.len()));
        assert!(!empty, "the run has glyphs");
        (geometry.render, direction, left)
    };
    let space = |view: BoxedView| Constrain::tight(Size::new(400.0, 50.0)).child(view);
    let under = |direction, view: BoxedView| Directionality::new(direction, view).boxed();

    for (name, view) in [
        ("Text", Text::new("abc").boxed()),
        ("RichText", RichText::new(TextSpan::new("abc")).boxed()),
        (
            "a linked rich Text",
            Text::rich(TextSpan::new("abc").with_link("app://abc"))
                .on_link(|_ctx, _link| {})
                .boxed(),
        ),
        (
            "Text in a SelectionArea",
            SelectionArea::new(Text::new("abc")).boxed(),
        ),
    ] {
        let mut alone = Tester::mount(space(view.clone()));
        let (_, direction, left) = read(&mut alone);
        assert_eq!(
            direction,
            Some(TextDirection::Ltr),
            "{name}: left-to-right with no Directionality above it"
        );
        assert!(
            left < 200.0,
            "{name}: start-aligned glyphs at the left edge, got {left}"
        );
        alone.finish();

        let mut t = Tester::mount(space(under(TextDirection::Rtl, view.clone())));
        let (paragraph, direction, left) = read(&mut t);
        assert_eq!(
            direction,
            Some(TextDirection::Rtl),
            "{name}: the ambient direction"
        );
        assert!(
            left > 200.0,
            "{name}: start-aligned glyphs at the right edge, got {left}"
        );

        t.replace_root(space(under(TextDirection::Ltr, view)));
        let (flipped, direction, left) = read(&mut t);
        assert_eq!(flipped, paragraph, "{name}: the paragraph is preserved");
        assert_eq!(
            direction,
            Some(TextDirection::Ltr),
            "{name}: the flipped direction"
        );
        assert!(
            left < 200.0,
            "{name}: start-aligned glyphs at the left edge, got {left}"
        );
        t.finish();
    }
}

/// An explicit direction wins over the ambient one, and a run with it is not built when the ambient
/// one turns; a run with none is.
#[test]
pub(crate) fn a_named_direction_takes_no_dependency_on_the_ambient_one() {
    use flui_foundation::TextDirection;
    use flui_painting::typography::TextSpan;
    use flui_view::{BoxedView, ViewExt};
    use flui_widgets::{Directionality, RichText, SizedBox};

    // The elements built when the direction above the same `view` turns, and what its run then has.
    let turned = |view: BoxedView| {
        let under = |direction| loose_space(400.0, Directionality::new(direction, view.clone()));
        let mut t = Tester::mount(under(TextDirection::Ltr));
        t.replace_root(under(TextDirection::Rtl));
        let built = t.frame().report().build.elements_built;
        let directions = t
            .frame()
            .read_all::<RenderParagraph, _>(|run: &RenderParagraph| run.painter().text_direction());
        t.finish();
        let directions = directions.into_iter().map(|(_, direction)| direction);
        (built, directions.collect::<Vec<_>>())
    };
    let (unread, _) = turned(SizedBox::square(10.0).boxed());
    let (ltr, rtl) = (TextDirection::Ltr, TextDirection::Rtl);
    for (name, view, expected, built) in [
        ("Text", Text::new("abc").boxed(), rtl, unread + 1),
        (
            "Text with a direction",
            Text::new("abc").direction(ltr).boxed(),
            ltr,
            unread,
        ),
        (
            "RichText with a direction",
            RichText::new(TextSpan::new("abc")).direction(ltr).boxed(),
            ltr,
            unread,
        ),
    ] {
        assert_eq!(turned(view), (built, vec![Some(expected)]), "{name}");
    }
}

// ============================================================================
// DefaultTextStyle (text.dart:55-136, consumed by Text.build :716-765)
// ============================================================================

/// An enclosing `DefaultTextStyle` styles a bare `Text` run: the ambient
/// `font_size` shapes the glyphs, so the box grows with it (`text.dart:720`).
///
/// Red-check: drop the `depend_on::<DefaultTextStyle, _>` read from `Text`'s paragraph,
/// and both boxes measure identically.
/// ```diff
/// src/text/text.rs
/// -.depend_on::<DefaultTextStyle, _>(DefaultTextStyle::ambient)
/// +.depend_on::<DefaultTextStyle, _>(DefaultTextStyle::ambient).filter(|_| false)
/// ```
#[test]
pub(crate) fn an_enclosing_default_text_style_styles_a_bare_run() {
    let bare = paragraph_size(1000.0, Text::new("ambient type"));
    let styled = paragraph_size(
        1000.0,
        DefaultTextStyle::new(
            TextStyle::default().with_font_size(40.0),
            Text::new("ambient type"),
        ),
    );

    assert!(
        styled.height > bare.height,
        "the ambient 40pt style must produce a taller box than the default type"
    );
}

// ============================================================================
// Links
// ============================================================================

/// The bytes of [`linked_paragraph`]'s runs in its plain text.
const PLAIN: std::ops::Range<usize> = 0..6;
const LINK: std::ops::Range<usize> = 6..10;
const HELP: std::ops::Range<usize> = 10..15;

/// A text with one link between plain runs: "plain ", "link" (to
/// `app://terms`), then " help", whose span asks for the help cursor.
fn linked_paragraph(opened: &Rc<RefCell<Vec<String>>>) -> flui_widgets::LinkedText {
    use flui_painting::typography::TextSpan;
    use flui_platform::CursorIcon;

    let opened = Rc::clone(opened);
    flui_widgets::Text::rich(
        TextSpan::new("plain ")
            .with_child(TextSpan::new("link").with_link("app://terms"))
            .with_child(TextSpan::new(" help").with_mouse_cursor(CursorIcon::Help)),
    )
    .on_link(move |_ctx, link| opened.borrow_mut().push(link.to_string()))
}

/// The window rectangles of the paragraph's glyphs for the plain-text bytes
/// `range`, one per line, as the paragraph laid them out last.
fn glyph_boxes(
    laid: &crate::common::LaidOut,
    paragraph: flui_foundation::RenderId,
    range: std::ops::Range<usize>,
) -> Vec<flui_foundation::geometry::Rect<f64>> {
    use flui_objects::RenderParagraph;

    let boxes = laid.pipeline_owner().with(|owner| {
        // The one concrete render object a text mounts, reached through
        // the storage layer's erasure.
        let render = owner
            .render_tree()
            .get(paragraph)
            .and_then(|node| node.as_box())
            .and_then(|node| node.render_object().downcast_ref::<RenderParagraph>())
            .expect("a mounted paragraph");
        render.painter().boxes_for_selection(range.start, range.end)
    });
    let origin = laid.absolute_offset(paragraph);
    boxes
        .into_iter()
        .map(|text_box| {
            let rect = text_box.rect;
            flui_foundation::geometry::Rect::from_ltwh(
                origin.dx + rect.left(),
                origin.dy + rect.top(),
                rect.width(),
                rect.height(),
            )
        })
        .collect()
}

/// The window position of the middle of the paragraph's glyphs for the
/// plain-text bytes `range`, as the paragraph laid them out last.
fn glyph_center(
    laid: &crate::common::LaidOut,
    paragraph: flui_foundation::RenderId,
    range: std::ops::Range<usize>,
) -> (f64, f64) {
    let center = glyph_boxes(laid, paragraph, range)
        .into_iter()
        .reduce(|bounds, rect| bounds.union(&rect))
        .expect("the range has glyphs")
        .center();
    (center.x, center.y)
}

fn scale_text(laid: &mut crate::common::LaidOut, scale: f64) {
    laid.set_system_preferences(
        flui_platform::SystemPreferences::default()
            .with_text_scale(scale)
            .expect("supported scale"),
    );
    laid.tick();
}

/// An icon theme's shadows paint under the glyph, and its opacity scales the
/// icon colour's alpha: half of an explicit colour's, half of the default
/// black's, none when out of range or not finite (ADR-0309 §1, §5).
#[test]
pub(crate) fn an_icon_theme_shadow_and_opacity_paint() {
    use flui_foundation::geometry::Offset;
    use flui_painting::DrawOp;
    use flui_painting::PaintValue;
    use flui_painting::styling::{Color, Shadow};
    use flui_view::ViewExt;
    use flui_widgets::{Icon, IconData, IconTheme, IconThemeData};

    let shadow = Shadow::new(Color::RED, Offset::new(2.0, 3.0), 4.0);
    let half_blue = Color::rgba(0, 0, 255, 64);
    let rows: [(Option<Color>, Option<f64>, f32); 6] = [
        (Some(Color::BLUE), None, 1.0),
        (Some(Color::BLUE), Some(0.5), 0.5),
        (Some(half_blue), Some(0.5), half_blue.opacity() * 0.5),
        (None, Some(0.5), 0.5),
        (Some(Color::BLUE), Some(-1.0), 0.0),
        (Some(Color::BLUE), Some(f64::NAN), 1.0),
    ];
    for (color, opacity, alpha) in rows {
        let mut theme = IconThemeData::default();
        theme.color = color.map(PaintValue::from);
        theme.opacity = opacity;
        theme.shadows = Some([shadow].into());
        let view = IconTheme::new(
            theme,
            crate::media_query_fields::StaticChild {
                inner: Icon::new(IconData::new(0xe88a).with_font_family("Material Icons")).boxed(),
            },
        );
        let mut t = Tester::mount(loose_space(100.0, view));
        let ops = t.frame().draw_list().commands().to_vec();
        t.finish();
        let shadows = ops
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::ParagraphShadow { offset, color, .. } => Some((*offset, *color)),
                _ => None,
            })
            .collect::<Vec<(Offset<f64>, Color)>>();
        let glyph = ops
            .iter()
            .position(|command| matches!(command.op, DrawOp::Paragraph { .. }))
            .expect("the icon paints its glyph");
        let first_shadow = ops
            .iter()
            .position(|command| matches!(command.op, DrawOp::ParagraphShadow { .. }));
        assert!(
            first_shadow.is_some_and(|at| at < glyph) && shadows.len() == 1,
            "theme {color:?}/{opacity:?}: one shadow under the glyph: {shadows:?}"
        );
        assert_eq!(shadows[0].1, Color::RED, "the shadow keeps its own colour");
        let DrawOp::Paragraph { fill, .. } = &ops[glyph].op else {
            unreachable!("found by position above");
        };
        let painted = fill.color().expect("an icon has one colour");
        assert!(
            (painted.opacity() - alpha).abs() < 0.01,
            "theme {color:?}/{opacity:?}: glyph alpha {} instead of {alpha}",
            painted.opacity()
        );
        let base = color.unwrap_or(Color::BLACK);
        assert_eq!(
            painted.with_opacity(1.0),
            base.with_opacity(1.0),
            "opacity scales the alpha alone"
        );
    }
}

/// A tap on a link's glyphs calls `on_link` with that link; a tap on the
/// text around it calls nothing. Both hold after the system text scale
/// doubles the glyphs, because the paragraph answers from the layout it
/// committed: the link's old position is then inside the enlarged plain run.
///
/// Red-check: drop the pointer target from the paragraph's hit (no tap reaches
/// `on_link`).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -ctx.set_self_hit_pointer_target(route.pointer_target());
/// ```
#[test]
pub(crate) fn a_tap_on_a_link_reaches_on_link_at_the_current_text_scale() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::mount(loose_space(10_000.0, linked_paragraph(&opened)));
    let link = selection::<{ LINK.start }, { LINK.end }>;

    let unscaled = glyph_middle(&mut t, 0, link);
    let plain = glyph_middle(&mut t, 0, selection::<{ PLAIN.start }, { PLAIN.end }>);
    t.perform(&tap_at(plain));
    assert!(opened.borrow().is_empty(), "plain text is not a link");
    t.perform(&tap_at(unscaled));
    assert_eq!(
        *opened.borrow(),
        ["app://terms"],
        "a tap on the link opens it"
    );

    scale_system_text(&mut t, 2.0);
    let scaled = glyph_middle(&mut t, 0, link);
    assert!(
        scaled.x > unscaled.x * 1.5,
        "precondition: the scale moved the link: unscaled={unscaled:?}, scaled={scaled:?}"
    );
    t.perform(&tap_at(unscaled));
    assert_eq!(
        opened.borrow().len(),
        1,
        "the link's unscaled position is plain text at twice the size"
    );
    t.perform(&tap_at(scaled));
    assert_eq!(
        *opened.borrow(),
        ["app://terms", "app://terms"],
        "a tap on the scaled link opens it"
    );
    t.finish();
}

/// The pointer over a link is a pointing hand, over a span that sets a
/// cursor that cursor, and elsewhere the arrow, at a text scale that moves
/// every run from where it would be unscaled.
///
/// Red-check: drop the cursor from the paragraph's hit (every position shows
/// the arrow).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -ctx.set_self_hit_cursor(CursorRequest::Show(Cursor::Icon(cursor)));
/// ```
#[test]
pub(crate) fn a_link_shows_a_pointing_hand_and_a_span_its_own_cursor() {
    use flui_platform::{Cursor, CursorIcon};

    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut laid = lay_out(linked_paragraph(&opened), loose(10_000.0));
    scale_text(&mut laid, 1.5);
    let paragraph = laid.find_by_render_type("RenderParagraph");
    for (range, expected) in [
        (LINK, CursorIcon::Pointer),
        (PLAIN, CursorIcon::Default),
        (HELP, CursorIcon::Help),
        (LINK, CursorIcon::Pointer),
    ] {
        let (x, y) = glyph_center(&laid, paragraph, range.clone());
        laid.dispatch_pointer_hover(x, y);
        assert_eq!(
            laid.cursor(),
            Cursor::Icon(expected),
            "hovering bytes {range:?}"
        );
    }
    assert!(opened.borrow().is_empty(), "hovering opens nothing");
}

/// A paragraph with a handled link publishes the link as a link node that
/// assistive technology clicks to reach `on_link`, between nodes for the
/// text around it, so no text is read twice; each node is bounded by its
/// glyphs at the current text scale. Without a handler the paragraph is one
/// plain label.
///
/// Red-check: drop the paragraph's semantics regions (no link node).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -if !is_in_parts || !self.painter.has_layout() {
/// +if true {
/// ```
/// Red-check: keep the whole-text label beside them (the link is read twice).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -(Reading::Regions, _) => {
/// +(Reading::Regions, _) => {
/// +    if let Some(span) = self.painter.text() {
/// +        config.set_label(span.to_semantics_text());
/// +    }
/// ```
#[test]
pub(crate) fn a_handled_link_is_a_link_node_assistive_technology_clicks() {
    use flui_painting::typography::TextSpan;
    use flui_protocol::locator::Locator;
    use flui_protocol::wire::{ActionName, Role};

    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::mount(loose_space(10_000.0, linked_paragraph(&opened)));
    let link = Find::from_locator(Locator::role(Role::Link).name("link"));
    // The link node's width, once its node and the text nodes around it are checked.
    let link_width = |t: &mut Tester| {
        let node = t.read(&link);
        assert!(node.actions.contains(&ActionName::Invoke), "{node:?}");
        t.expect(&find::text(" help"), exists());
        assert!(
            t.find_all(&find::text("plain link help").all()).is_empty(),
            "the link is not read twice"
        );
        let (link_bounds, plain_bounds) = (t.rect(&link), t.rect(&find::text("plain ")));
        assert!(
            link_bounds.x >= plain_bounds.x + plain_bounds.width - 0.5,
            "the link follows the text before it: link={link_bounds:?}, plain={plain_bounds:?}"
        );
        link_bounds.width
    };
    let unscaled = link_width(&mut t);
    scale_system_text(&mut t, 2.0);
    let scaled = link_width(&mut t);
    assert!(
        scaled > unscaled * 1.5,
        "the link node is bounded by its scaled glyphs: unscaled={unscaled}, scaled={scaled}"
    );

    t.with(assistive_technology()).tap(&link);
    assert_eq!(
        *opened.borrow(),
        ["app://terms"],
        "the click opens the link"
    );
    t.finish();

    let mut unhandled = Tester::mount(loose_space(
        10_000.0,
        Text::rich(
            TextSpan::new("plain ").with_child(TextSpan::new("link").with_link("app://terms")),
        ),
    ));
    unhandled.expect(&find::text("plain link"), exists());
    assert!(
        unhandled.find_all(&find::role(Role::Link).all()).is_empty(),
        "an unhandled link is plain text"
    );
    unhandled.finish();
}

/// Options for the next verb that play it as assistive technology does: a
/// semantics action on the element's node, with no pointer or key.
fn assistive_technology() -> flui_protocol::input::GestureOptions {
    use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};

    let mut options = GestureOptions::default();
    options.via = Some(InputPolicy::require(InputPath::Semantic));
    options
}

/// Two links between two buttons: "go to ", "first" (`app://first`), " or ",
/// "second link" (`app://second`), and the presses of the button after them.
fn links_between_buttons(
    opened: &Rc<RefCell<Vec<String>>>,
    after: &Rc<std::cell::Cell<u32>>,
    width: f64,
) -> impl flui_view::View {
    use flui_painting::typography::TextSpan;
    use flui_view::ViewExt;
    use flui_widgets::{Column, RawButton, SizedBox};

    let (opened, after) = (Rc::clone(opened), Rc::clone(after));
    Column::new(vec![
        RawButton::new(Text::new("before"))
            .on_pressed(|_ctx| {})
            .boxed(),
        SizedBox::new(width, 100.0)
            .child(
                flui_widgets::Text::rich(
                    TextSpan::new("go to ")
                        .with_child(TextSpan::new("first").with_link("app://first"))
                        .with_child(TextSpan::new(" or "))
                        .with_child(TextSpan::new("second link").with_link("app://second")),
                )
                .on_link(move |_ctx, link| opened.borrow_mut().push(link.to_string())),
            )
            .boxed(),
        RawButton::new(Text::new("after"))
            .on_pressed(move |_ctx| after.set(after.get() + 1))
            .boxed(),
    ])
}

/// Press `key` as the platform delivers it; then a frame.
fn press_key(laid: &mut crate::common::LaidOut, pressed: flui_platform::input::keyboard::Key) {
    let manager = laid.focus_manager();
    laid.enter_owner_scope(|| crate::keyboard_focus::to_manager::press(&manager, &pressed));
    laid.pump();
}

/// Tab stops on each link of a paragraph in reading order between the
/// controls around it, Shift+Tab walks back, and Enter opens the focused
/// link while Space does not (a link is not a button), at a text scale other
/// than 1.0.
///
/// Red-check: make no link's `Focus` focusable (Tab goes from the first button
/// to the second, and Enter presses it).
/// ```diff
/// src/text/linked_text.rs
/// -.can_request_focus(self.shown)
/// +.can_request_focus(false)
/// ```
#[test]
pub(crate) fn tab_stops_on_each_link_and_enter_opens_it() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let after = Rc::new(std::cell::Cell::new(0));
    let mut t = Tester::mount(loose_space(
        400.0,
        links_between_buttons(&opened, &after, 400.0),
    ));
    scale_system_text(&mut t, 1.5);
    let open = |t: &mut Tester| {
        t.press_keys(&["Enter"]);
        opened.borrow().last().cloned()
    };

    t.press_keys(&["Tab", "Tab"]);
    assert_eq!(
        open(&mut t).as_deref(),
        Some("app://first"),
        "the first link is the stop after the button"
    );
    t.press_keys(&[" "]);
    assert_eq!(opened.borrow().len(), 1, "Space does not open a link");
    t.press_keys(&["Tab"]);
    assert_eq!(
        open(&mut t).as_deref(),
        Some("app://second"),
        "then the second link"
    );
    t.press_keys(&["Tab", "Enter"]);
    assert_eq!(after.get(), 1, "then the button after the paragraph");
    assert_eq!(
        opened.borrow().len(),
        2,
        "Enter on the button opens no link"
    );
    t.press_keys(&["Shift+Tab"]);
    assert_eq!(
        open(&mut t).as_deref(),
        Some("app://second"),
        "Shift+Tab walks back to the second link"
    );
    assert_eq!(opened.borrow().len(), 3);
    t.finish();
}

/// The plain-text bytes of the second link of [`links_between_buttons`]'s
/// paragraph, "second link".
const SECOND_LINK: std::ops::Range<usize> = 15..26;

/// A link focused from the keyboard draws the ring just outside each line of
/// its glyphs, at a text scale that moves and wraps them; focus moving on
/// takes the ring away.
///
/// Red-check: drop the ring from the paragraph's paint (no band).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -style.paint_around(ctx.canvas(), text_box.rect);
/// ```
/// Red-check: draw it around the paragraph's box (one band, not one per line).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -style.paint_around(ctx.canvas(), text_box.rect);
/// +let whole = Rect::from_ltwh(0.0, 0.0, ctx.size().width, ctx.size().height);
/// +let _ = text_box;
/// +style.paint_around(ctx.canvas(), whole);
/// ```
#[test]
pub(crate) fn a_focused_link_rings_each_line_of_its_glyphs() {
    use flui_objects::FocusRingStyle;
    use flui_painting::DrawOp;
    use flui_painting::styling::Color;
    use flui_widgets::DefaultFocusRingStyle;

    const STYLE: FocusRingStyle = FocusRingStyle {
        outer: Color::rgb(200, 0, 0),
        inner: Color::rgb(0, 200, 0),
        outer_width: 2.0,
        inner_width: 1.0,
    };
    // The inner band of every ring painted, in window coordinates.
    let rings = |t: &mut Tester| -> Vec<Rect<f64>> {
        t.frame()
            .draw_list()
            .into_iter()
            .filter_map(|command| match &command.op {
                DrawOp::DRRect { rrects, paint } if paint.color == STYLE.inner => Some(
                    command
                        .transform
                        .transform_rect(&command.payload(*rrects).inner.rect),
                ),
                _ => None,
            })
            .collect()
    };
    let opened = Rc::new(RefCell::new(Vec::new()));
    let after = Rc::new(std::cell::Cell::new(0));
    // At 1.5 the words of "second link" do not fit one 90 px line.
    let mut t = Tester::mount(loose_space(
        400.0,
        DefaultFocusRingStyle::new(STYLE, links_between_buttons(&opened, &after, 90.0)),
    ));
    scale_system_text(&mut t, 1.5);
    t.press_keys(&["Tab", "Tab", "Tab"]);
    // The paragraphs in tree order: "before", the links, "after".
    let second = glyph_rects(
        &mut t,
        1,
        selection::<{ SECOND_LINK.start }, { SECOND_LINK.end }>,
    );
    assert!(
        second.len() >= 2,
        "precondition: the link wraps: {second:?}"
    );
    let painted = rings(&mut t);
    assert_eq!(
        painted.len(),
        second.len(),
        "one ring per line of the focused link: painted={painted:?}, glyphs={second:?}"
    );
    for (ring, glyphs) in painted.iter().zip(&second) {
        for (edge, (got, want)) in [
            ("left", (ring.left(), glyphs.left())),
            ("top", (ring.top(), glyphs.top())),
            ("right", (ring.right(), glyphs.right())),
            ("bottom", (ring.bottom(), glyphs.bottom())),
        ] {
            assert!(
                (got - want).abs() < 0.01,
                "the ring's {edge} edge hugs the glyphs: ring={ring:?}, glyphs={glyphs:?}"
            );
        }
    }

    t.press_keys(&["Tab"]);
    let painted = rings(&mut t);
    assert!(
        painted.len() <= 1,
        "focus moved on: the link's ring is gone"
    );
    assert!(
        painted
            .iter()
            .all(|ring| second.iter().all(|glyphs| ring != glyphs)),
        "no ring is left around the link"
    );
    t.finish();
}

/// Assistive technology finds each link focusable, focuses one through its
/// node, sees it focused, and Enter then opens it.
///
/// Red-check: drop the Focus action from the link node (the request is
/// refused and Enter opens nothing).
///
/// Stays on the widget harness: the scenario tester has no accessibility
/// focus action.
/// ```diff
/// /crates/flui-objects/src/text/paragraph/links.rs
/// -config.add_action(SemanticsAction::Focus, handler.clone());
/// ```
#[test]
pub(crate) fn assistive_technology_focuses_a_link() {
    use flui_platform::input::keyboard::{Key, NamedKey};
    use flui_testing::a11y::{Action, ActionRequest, Role, TreeId};

    let opened = Rc::new(RefCell::new(Vec::new()));
    let after = Rc::new(std::cell::Cell::new(0));
    let mut laid = lay_out(links_between_buttons(&opened, &after, 400.0), loose(400.0));
    laid.enable_semantics();
    laid.pump();
    let tree = laid.a11y_tree().expect("semantics enabled");
    let second = tree
        .find_by_role_and_label(Role::Link, "second link")
        .unwrap_or_else(|error| panic!("{error}\n{}", tree.describe()));
    assert!(second.supports_action(Action::Focus), "{}", tree.describe());
    let node = second.id();

    laid.invoke_semantics_action(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: node,
        data: None,
    })
    .expect("a focus request on a link node resolves");
    laid.pump();
    let tree = laid.a11y_tree().expect("semantics enabled");
    let focused = tree
        .focus()
        .map(|focused| focused.label().map(str::to_owned));
    assert_eq!(
        focused,
        Some(Some("second link".to_owned())),
        "the link node holds the focus:\n{}",
        tree.describe()
    );
    press_key(&mut laid, Key::Named(NamedKey::Enter));
    assert_eq!(
        *opened.borrow(),
        ["app://second"],
        "Enter opens the focused link"
    );
}

/// The words between the two links of
/// [`tab_to_a_link_below_the_view_scrolls_it_into_view`]'s paragraph.
const FILLER: &str = "words to scroll past ";
/// How many times the paragraph repeats [`FILLER`].
const FILLER_REPEATS: usize = 40;
/// The plain-text bytes of that paragraph's last link, "bottom", after
/// "start top" and the filler.
const BOTTOM_LINK: std::ops::Range<usize> = {
    let start = "start top".len() + FILLER.len() * FILLER_REPEATS;
    start..start + "bottom".len()
};

/// Tab to a link far down a paragraph taller than its scroll view scrolls
/// the link's glyphs, not the paragraph's top, into view, at a text scale
/// other than 1.0.
///
/// Red-check: measure a link's focus node by the paragraph's box (the
/// paragraph's top is already visible, so nothing scrolls).
/// ```diff
/// src/text/linked_text.rs
/// -.and_then(|glyphs| glyphs.intersect(&own))
/// +.filter(|_| false)
/// ```
#[test]
pub(crate) fn tab_to_a_link_below_the_view_scrolls_it_into_view() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::{SingleChildScrollView, SizedBox};

    const VIEWPORT: f64 = 120.0;
    let bottom = selection::<{ BOTTOM_LINK.start }, { BOTTOM_LINK.end }>;
    let mut t = Tester::mount(loose_space(
        400.0,
        SizedBox::new(200.0, VIEWPORT).child(
            SingleChildScrollView::new().child(
                Text::rich(
                    TextSpan::new("start ")
                        .with_child(TextSpan::new("top").with_link("app://top"))
                        .with_child(TextSpan::new(FILLER.repeat(FILLER_REPEATS)))
                        .with_child(TextSpan::new("bottom").with_link("app://bottom")),
                )
                .on_link(|_ctx, _link| {}),
            ),
        ),
    ));
    scale_system_text(&mut t, 1.5);
    let below = glyph_rects(&mut t, 0, bottom);
    assert!(
        !below.is_empty() && below.iter().all(|glyphs| glyphs.top() > VIEWPORT),
        "precondition: the last link starts below the view: {below:?}"
    );

    t.press_keys(&["Tab", "Tab"]);
    t.pump_for(std::time::Duration::from_secs(2));
    let shown = glyph_rects(&mut t, 0, bottom);
    assert!(
        shown
            .iter()
            .all(|glyphs| glyphs.top() >= -0.5 && glyphs.bottom() <= VIEWPORT + 0.5),
        "the focused link is in view: {shown:?}"
    );
    t.finish();
}

/// A link whose only text is a child's own link links nothing: Tab skips it
/// and Enter never opens it. A textless span's semantics label is still read
/// beside the routed link inside it.
///
/// Red-check: count every span that sets a link (Tab stops on the outer
/// link first and Enter opens it).
/// ```diff
/// /crates/flui-painting/src/typography/text_spans.rs
/// -Self::Text(span) if span.link_covers_content() => span.link(),
/// +Self::Text(span) => span.link(),
/// ```
/// Red-check: drop a stretch with no glyphs (the label "Read " is not
/// published).
/// ```diff
/// /crates/flui-objects/src/text/paragraph/links.rs
/// -None if range.is_empty() || (goes_on && is_shown) => bounds,
/// ```
#[test]
pub(crate) fn a_shadowed_link_takes_no_stop_and_a_textless_label_is_still_read() {
    use flui_painting::typography::TextSpan;
    use flui_protocol::locator::Locator;
    use flui_protocol::wire::Role;
    use flui_view::ViewExt;
    use flui_widgets::{Column, RawButton};

    let opened = Rc::new(RefCell::new(Vec::new()));
    let after = Rc::new(std::cell::Cell::new(0));
    let (record, pressed) = (Rc::clone(&opened), Rc::clone(&after));
    let mut t = Tester::mount(loose_space(
        400.0,
        Column::new(vec![
            RawButton::new(Text::new("before"))
                .on_pressed(|_ctx| {})
                .boxed(),
            Text::rich(
                TextSpan::with_children(vec![TextSpan::new("inner").with_link("app://inner")])
                    .with_link("app://outer"),
            )
            .on_link(move |_ctx, link| record.borrow_mut().push(link.to_string()))
            .boxed(),
            Text::rich(
                TextSpan::with_children(vec![TextSpan::new("terms").with_link("app://terms")])
                    .with_semantics_label("Read "),
            )
            .on_link(|_ctx, _link| {})
            .boxed(),
            RawButton::new(Text::new("after"))
                .on_pressed(move |_ctx| pressed.set(pressed.get() + 1))
                .boxed(),
        ]),
    ));
    t.expect(&find::text("Read "), exists());
    t.expect(
        &Find::from_locator(Locator::role(Role::Link).name("terms")),
        exists(),
    );

    t.press_keys(&["Tab", "Tab", "Enter"]);
    assert_eq!(
        *opened.borrow(),
        ["app://inner"],
        "the first stop after the button is the link with text"
    );
    t.press_keys(&["Tab", "Tab", "Enter"]);
    assert_eq!(after.get(), 1, "then the terms link, then the button after");
    assert_eq!(opened.borrow().len(), 1, "the shadowed link never opened");
    t.finish();
}

/// A focused link inside a button opens on Select as on Enter
/// (`ActivateLinkIntent`, ADR-0079's amendment for links), and Space neither
/// opens it nor presses the button around it.
///
/// Red-check: drop the paragraph's Select binding (Select opens nothing).
/// ```diff
/// src/text/linked_text.rs
/// -.shortcut(open(NamedKey::Select), ActivateLinkIntent)
/// ```
/// Red-check: drop the link's declined `ActivateIntent` (Space's release
/// presses the button).
/// ```diff
/// src/text/linked_text.rs
/// -.action::<ActivateIntent>(DeclineActivation)
/// ```
#[test]
pub(crate) fn select_opens_a_link_and_space_activates_nothing_around_it() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::RawButton;

    let opened = Rc::new(RefCell::new(Vec::new()));
    let pressed = Rc::new(std::cell::Cell::new(0));
    let (record, count) = (Rc::clone(&opened), Rc::clone(&pressed));
    let mut t = Tester::mount(loose_space(
        400.0,
        RawButton::new(
            Text::rich(
                TextSpan::new("see ").with_child(TextSpan::new("help").with_link("app://help")),
            )
            .on_link(move |_ctx, link| record.borrow_mut().push(link.to_string())),
        )
        .on_pressed(move |_ctx| count.set(count.get() + 1)),
    ));
    // The button, then the link inside it.
    t.press_keys(&["Tab", "Tab", " "]);
    assert_eq!(pressed.get(), 0, "Space on the link presses no button");
    assert!(opened.borrow().is_empty(), "Space opens no link");
    t.press_keys(&["Select"]);
    assert_eq!(*opened.borrow(), ["app://help"], "Select opens the link");
    t.press_keys(&["Enter"]);
    assert_eq!(opened.borrow().len(), 2, "and so does Enter");
    assert_eq!(pressed.get(), 0, "the button is never pressed");
    t.finish();
}

/// A link that `max_lines` cut is no Tab stop: it shows nothing to focus,
/// ring or announce. The link the line keeps still is one.
///
/// It stays none when it links elsewhere: no glyph moves, but the paragraph
/// is laid out for its new links and reports them.
///
/// Red-check: leave every link focusable (Tab stops on the cut link and
/// Enter opens it).
/// ```diff
/// src/text/linked_text.rs
/// -.can_request_focus(self.shown)
/// +.can_request_focus(true)
/// ```
/// Red-check: ask for no layout when only the links change (the link that
/// replaced the cut one is a stop).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
///  self.interaction_mut().shown_links.clear();
/// -impact |= flui_rendering::RenderUpdateImpact::LAYOUT;
/// ```
/// Red-check: keep the paragraph's report when the links change (the stop before the button is
/// not the kept link).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
///  if links_changed {
/// -self.interaction_mut().shown_links.clear();
/// ```
#[test]
pub(crate) fn a_link_the_layout_cut_takes_no_focus() {
    use flui_painting::typography::TextSpan;
    use flui_view::ViewExt;
    use flui_widgets::{Column, RawButton, SizedBox};

    let opened = Rc::new(RefCell::new(Vec::new()));
    let after = Rc::new(std::cell::Cell::new(0));
    let page = |cut: &'static str| {
        let (record, pressed) = (Rc::clone(&opened), Rc::clone(&after));
        loose_space(
            400.0,
            Column::new(vec![
                RawButton::new(Text::new("before"))
                    .on_pressed(|_ctx| {})
                    .boxed(),
                SizedBox::new(80.0, 100.0)
                    .child(
                        Text::rich(
                            TextSpan::new("")
                                .with_child(TextSpan::new("shown").with_link("app://shown"))
                                .with_child(TextSpan::new(" and a long run of words before "))
                                .with_child(TextSpan::new("cut").with_link(cut)),
                        )
                        .max_lines(1)
                        .on_link(move |_ctx, link| record.borrow_mut().push(link.to_string())),
                    )
                    .boxed(),
                RawButton::new(Text::new("after"))
                    .on_pressed(move |_ctx| pressed.set(pressed.get() + 1))
                    .boxed(),
            ]),
        )
    };
    let mut t = Tester::mount(page("app://cut"));

    t.press_keys(&["Tab", "Tab", "Enter"]);
    assert_eq!(*opened.borrow(), ["app://shown"], "the kept link is a stop");
    t.press_keys(&["Tab", "Enter"]);
    assert_eq!(after.get(), 1, "the next stop is the button after");
    assert_eq!(opened.borrow().len(), 1, "the cut link never opened");

    t.replace_root(page("app://elsewhere"));
    t.settle();
    t.press_keys(&["Shift+Tab", "Enter"]);
    assert_eq!(
        *opened.borrow(),
        ["app://shown", "app://shown"],
        "the stop before the button is the kept link still"
    );
    t.expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    t.finish();
}

/// Which links a layout shows is each link's own, also when others join or
/// leave the text: on one line that shows a word before the cut, the focus
/// stays on a link that stays in sight, a link that comes into sight becomes
/// a stop, and one that is cut stops being one.
///
/// Red-check: ask for no layout when only the links change (the cut words
/// that became a link are a stop).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
///  self.interaction_mut().shown_links.clear();
/// -impact |= flui_rendering::RenderUpdateImpact::LAYOUT;
/// ```
#[test]
pub(crate) fn a_link_is_a_stop_while_the_layout_shows_it() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::SizedBox;

    let opened = Rc::new(RefCell::new(Vec::new()));
    // "terms", "help" and "more" fit the line; whatever follows the filler
    // is cut.
    let page = |names: &[&'static str], cut: Option<&'static str>| {
        let linked = |name: &'static str| TextSpan::new(name).with_link(format!("app://{name}"));
        let mut spans: Vec<TextSpan> = Vec::new();
        for name in names {
            spans.extend([linked(name), TextSpan::new(" ")]);
        }
        spans.push(TextSpan::new(
            "and a long run of words that fills the line ",
        ));
        spans.push(match cut {
            Some(name) => linked(name),
            None => TextSpan::new("cut"),
        });
        let record = Rc::clone(&opened);
        loose_space(
            400.0,
            SizedBox::new(200.0, 100.0).child(
                Text::rich(TextSpan::with_children(spans))
                    .max_lines(1)
                    .on_link(move |_ctx, link| record.borrow_mut().push(link.to_string())),
            ),
        )
    };
    let mut t = Tester::mount(page(&["terms"], Some("cut")));
    t.settle();
    let opens = |t: &mut Tester, keys: &[&str]| {
        opened.borrow_mut().clear();
        t.press_keys(keys);
        opened.borrow().clone()
    };
    assert_eq!(opens(&mut t, &["Tab", "Enter"]), ["app://terms"]);

    t.replace_root(page(&["help", "terms"], Some("cut")));
    t.settle();
    assert_eq!(opens(&mut t, &["Enter"]), ["app://terms"], "in sight still");
    assert_eq!(
        opens(&mut t, &["Shift+Tab", "Enter"]),
        ["app://help"],
        "the new link in sight is a stop"
    );
    assert_eq!(
        opens(&mut t, &["Tab", "Enter", "Tab", "Enter"]),
        ["app://terms", "app://help"],
        "the cut link is none"
    );

    // Neither change moves a glyph: the text is the same.
    for cut in [None, Some("cut")] {
        t.replace_root(page(&["help", "terms"], cut));
        t.settle();
        assert_eq!(
            opens(&mut t, &["Tab", "Enter", "Tab", "Enter"]),
            ["app://terms", "app://help"],
            "the cut words are no stop, a link or not"
        );
    }

    t.replace_root(page(&["cut", "terms"], None));
    t.settle();
    let mut stops = opens(&mut t, &["Tab", "Enter", "Tab", "Enter"]);
    stops.sort();
    assert_eq!(
        stops,
        ["app://cut", "app://terms"],
        "a link that comes into sight is a stop"
    );
    t.expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    t.finish();
}

/// A text whose links are `names`, each linking `app://<name>`, between
/// single spaces.
fn named_links(opened: &Rc<RefCell<Vec<String>>>, names: &[&str]) -> flui_widgets::LinkedText {
    use flui_painting::typography::TextSpan;

    let mut spans = Vec::new();
    for (position, name) in names.iter().enumerate() {
        if position > 0 {
            spans.push(TextSpan::new(" "));
        }
        spans.push(TextSpan::new(*name).with_link(format!("app://{name}")));
    }
    let opened = Rc::clone(opened);
    flui_widgets::Text::rich(TextSpan::with_children(spans))
        .on_link(move |_ctx, link| opened.borrow_mut().push(link.to_string()))
}

/// A link is the same link across rebuilds by what it links to: a link
/// added before the focused one, or removed from before it, leaves the focus
/// on it.
///
/// Red-check: match links to their focus nodes by their place in the text
/// (Enter opens the link now at the focused place).
/// ```diff
/// src/text/linked_text.rs
/// -let kept = outgoing
/// -.iter_mut()
/// -.find_map(|slot| slot.take_if(|slot| slot.identity == identity));
/// +let kept = outgoing.get_mut(position).and_then(Option::take).map(|mut slot| {
/// +    slot.identity = identity.clone();
/// +    slot
/// +});
/// ```
#[test]
pub(crate) fn links_keep_their_focus_when_links_before_them_change() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::mount(loose_space(
        400.0,
        named_links(&opened, &["terms", "privacy"]),
    ));
    t.press_keys(&["Tab", "Tab"]);

    t.replace_root(loose_space(
        400.0,
        named_links(&opened, &["cookies", "terms", "privacy"]),
    ));
    t.press_keys(&["Enter"]);
    assert_eq!(*opened.borrow(), ["app://privacy"], "a link added before");

    t.replace_root(loose_space(
        400.0,
        named_links(&opened, &["terms", "privacy"]),
    ));
    t.press_keys(&["Enter"]);
    assert_eq!(
        *opened.borrow(),
        ["app://privacy", "app://privacy"],
        "a link removed before: Enter opens it once more"
    );
    t.finish();
}

/// A press on a link that spans a rebuild adding a link before it opens the
/// link it began on.
///
/// Red-check: in `LinkRouting::sync`, take each link's route from the
/// paragraph's existing routes by its place in the text instead of the one
/// the link holds (the frame fails before the release reaches a link).
/// ```diff
/// src/text/linked_text.rs
/// -let held = routed.route.borrow().clone();
/// +let held = existing.get(routes.len()).cloned();
/// ```
#[test]
pub(crate) fn a_press_spanning_a_rebuild_opens_the_link_it_began_on() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::mount(loose_space(
        400.0,
        named_links(&opened, &["terms", "privacy"]),
    ));
    let at = glyph_middle(&mut t, 0, selection::<0, 5>);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, at);
    t.replace_root(loose_space(
        400.0,
        named_links(&opened, &["cookies", "terms", "privacy"]),
    ));
    mouse.release(&mut t);
    assert_eq!(
        opened.borrow().last().map(String::as_str),
        Some("app://terms"),
        "the press opens the link it began on"
    );
    t.finish();
}

/// Unmounting a paragraph with links releases what its links registered in
/// the owner lane, with the handler they hold, and a press on a link that
/// spans the unmount opens nothing.
///
/// Red-check: leave the links' lane registrations behind at unmount (the
/// handler outlives the paragraph).
/// ```diff
/// src/text/linked_text.rs
/// -for route in routes {
/// -release_route(ctx, route);
/// -}
/// +let _ = (ctx, routes);
/// ```
#[test]
pub(crate) fn unmounting_a_linked_paragraph_releases_its_links() {
    use flui_widgets::SizedBox;

    let captured = Rc::new(());
    let witness = Rc::downgrade(&captured);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&opened);
    let mut t = Tester::mount(loose_space(
        400.0,
        flui_widgets::Text::rich(
            flui_painting::typography::TextSpan::new("read ").with_child(
                flui_painting::typography::TextSpan::new("more").with_link("app://more"),
            ),
        )
        .on_link(move |_ctx, link| {
            std::hint::black_box(&captured);
            record.borrow_mut().push(link.to_string());
        }),
    ));
    let at = glyph_middle(&mut t, 0, selection::<5, 9>);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, at);
    t.replace_root(loose_space(400.0, SizedBox::shrink()));
    mouse.release(&mut t);
    t.pump();
    assert!(
        opened.borrow().is_empty(),
        "the press in flight opened nothing"
    );
    assert!(
        witness.upgrade().is_none(),
        "the links' handler leaves the owner lane with the paragraph"
    );
    t.finish();
}

/// An agent's tap reaches each link of a paragraph that wraps, through the
/// window's input and as assistive technology alike: a link on the line after
/// wrapped text, and a link that itself wraps over two lines, whose bounds hold
/// text that is not the link's.
///
/// Red-check: map a hit to the paragraph's own node alone (every tap is
/// refused: the hit-test reaches the window).
/// ```diff
/// /crates/flui-semantics/src/agent/actionability.rs
/// -.filter(|region| region.host == *render)
/// +.filter(|_| false)
/// ```
/// Red-check: reach a region anywhere in its bounds (the tap aimed at the
/// wrapped link's bounds lands on the text between its lines and opens
/// nothing).
/// ```diff
/// /crates/flui-objects/src/text/paragraph/links.rs
/// -region.hit_rects = Some(boxes);
/// +drop(boxes);
/// ```
#[test]
pub(crate) fn an_agent_taps_each_link_of_a_wrapped_paragraph() {
    use flui_painting::typography::TextSpan;
    use flui_protocol::locator::Locator;
    use flui_protocol::wire::Role;

    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = Rc::clone(&opened);
    let mut t = Tester::mount(
        Constrain::loose(Size::new(120.0, 1000.0)).child(
            Text::rich(
                TextSpan::new("read these words first, then ")
                    .with_child(TextSpan::new("the wrapped policy text").with_link("app://wrapped"))
                    .with_child(TextSpan::new(" and after more words "))
                    .with_child(TextSpan::new("help").with_link("app://help")),
            )
            .on_link(move |_ctx, link| record.borrow_mut().push(link.to_string())),
        ),
    );
    let link = |name: &str| Find::from_locator(Locator::role(Role::Link).name(name));
    let (wrapped, help) = (link("the wrapped policy text"), link("help"));
    let (wrapped_rect, help_rect) = (t.rect(&wrapped), t.rect(&help));
    assert!(
        wrapped_rect.height > 1.5 * help_rect.height && help_rect.y > wrapped_rect.y,
        "precondition: the first link wraps and the second follows wrapped text: \
         wrapped={wrapped_rect:?}, help={help_rect:?}"
    );

    t.tap(&wrapped);
    t.tap(&help);
    t.with(assistive_technology()).tap(&wrapped);
    t.with(assistive_technology()).tap(&help);
    assert_eq!(
        *opened.borrow(),
        ["app://wrapped", "app://help", "app://wrapped", "app://help"],
        "each tap opens the link it was aimed at"
    );
    t.finish();
}

/// An agent's tap reaches a link beside a textless span's label: the label's
/// region spans the paragraph and has no glyphs, so no pointer reaches it and
/// it covers nothing.
///
/// Red-check: give a region with no glyph boxes its rect as where a pointer
/// reaches it (the label, first in the tree, is reached at the link's point
/// and the tap is refused as covered by "Read ").
/// ```diff
/// /crates/flui-objects/src/text/paragraph/links.rs
/// -if boxes.len() != 1 {
/// +if boxes.len() > 1 {
/// ```
#[test]
pub(crate) fn an_agent_taps_a_link_beside_a_textless_label() {
    use flui_painting::typography::TextSpan;
    use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};
    use flui_protocol::locator::Locator;
    use flui_protocol::wire::Role;
    use flui_testing::scenario::{Find, Tester};

    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = Rc::clone(&opened);
    let mut t = Tester::mount(
        Text::rich(
            TextSpan::with_children(vec![TextSpan::new("terms").with_link("app://terms")])
                .with_semantics_label("Read "),
        )
        .on_link(move |_ctx, link| record.borrow_mut().push(link.to_string())),
    );
    let terms = Find::from_locator(Locator::role(Role::Link).name("terms"));
    let mut assistive_technology = GestureOptions::default();
    assistive_technology.via = Some(InputPolicy::require(InputPath::Semantic));
    t.tap(&terms);
    t.with(assistive_technology).tap(&terms);
    assert_eq!(*opened.borrow(), ["app://terms", "app://terms"]);
    t.finish();
}

/// The string an application gives a [`Text`] is the one its paragraph reads, with no copy on
/// the way.
#[test]
pub(crate) fn a_text_and_its_paragraph_share_one_string() {
    use std::sync::Arc;

    use flui_painting::typography::SharedText;

    let given: Arc<str> = Arc::from("Delivered to the front door");
    let mut t = Tester::mount(loose_space(1000.0, Text::new(Arc::clone(&given))));
    let shown = t
        .frame()
        .read_all::<RenderParagraph, SharedText>(RenderParagraph::plain_text);
    let [(_, shown)] = shown.as_slice() else {
        panic!("one paragraph is shown: {shown:?}");
    };
    assert_eq!(shown.as_ptr(), given.as_ptr(), "{shown:?}");
    t.finish();
}

/// The lines a text's indent names stand in by its font size, as the system scales it.
#[test]
fn an_indent_grows_with_the_text() {
    use flui_painting::typography::TextIndent;

    let lefts = |t: &mut Tester| {
        let mut all = t.frame().read_all::<RenderParagraph, _>(|paragraph| {
            let lines = paragraph.painter().line_metrics();
            lines.iter().map(|line| line.left).collect::<Vec<f64>>()
        });
        all.remove(0).1
    };
    let text = Text::new("One paragraph\nand another")
        .style(TextStyle::new().with_font_size(20.0))
        .indent(TextIndent::EachParagraph(1.5));
    let mut t = Tester::mount(loose_space(600.0, text.clone()));
    assert_eq!(lefts(&mut t), [30.0, 30.0]);
    scale_system_text(&mut t, 2.0);
    assert_eq!(lefts(&mut t), [60.0, 60.0]);
    t.replace_root(loose_space(600.0, text.indent(TextIndent::FirstLine(1.0))));
    assert_eq!(lefts(&mut t), [40.0, 0.0]);
    t.finish();
}

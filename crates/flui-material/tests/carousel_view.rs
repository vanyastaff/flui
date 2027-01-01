//! `CarouselView`: M3 cards that follow each item's mask, the theme cascade, taps and button
//! semantics only with `on_tap`, and the snap a layout implies. Each item holds a label, as an
//! application's item shows content a reader can speak, so a card that is a button is named.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{CarouselView, CarouselViewThemeData, Theme, ThemeData};
use flui_objects::{RenderColoredBox, RenderPhysicalModel};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_sdk::painting::Alignment;
use flui_sdk::painting::styling::Color;
use flui_sdk::rendering::objects::CarouselLayout;
use flui_sdk::widgets::{CarouselItemScope, ColoredBox, KeylineSnap, Text};
use flui_testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

const WIDTH: f64 = 360.0;
const HEIGHT: f64 = 200.0;
/// The M3 inset of a card inside its mask, on each side.
const PADDING: f64 = 4.0;

type Scopes = Rc<RefCell<Vec<Option<CarouselItemScope>>>>;

/// A view of `count` coloured items, each labelled with its index, that records their scopes.
fn view(count: usize, scopes: &Scopes) -> CarouselView {
    scopes.borrow_mut().resize(count, None);
    let scopes = Rc::clone(scopes);
    CarouselView::builder(count, move |_ctx, scope, index| {
        scopes.borrow_mut()[index] = Some(scope.clone());
        ColoredBox::new(Color::rgb(30, 60, 90)).child(Text::new(format!("Item {index}")))
    })
}

fn mount_with(theme: ThemeData, view: CarouselView) -> Tester {
    Tester::mount_in(
        Theme::new(theme, view),
        TestWindow::new(WindowSpec::new(360, 200)),
    )
}

fn mount(view: CarouselView) -> Tester {
    mount_with(ThemeData::light(), view)
}

/// Two seconds of frames, longer than any snap.
fn settle(t: &mut Tester) {
    t.pump_for(Duration::from_millis(16 * 120));
}

/// A slow touch drag of `distance` to the left that comes to rest before it lifts.
fn slow_drag(t: &mut Tester, distance: f64) {
    let at = |x: f64| LogicalPoint::new(x, HEIGHT / 2.0);
    let mut contact = Pointer::touch(at(WIDTH / 2.0)).down();
    for step in 1..=10 {
        let x = WIDTH / 2.0 - distance * f64::from(step) / 10.0;
        contact = contact.move_to(at(x), Duration::from_millis(16));
    }
    let contact = contact.hold(Duration::from_millis(300)).up();
    t.perform(&Gesture::new().pointer(contact).build());
    settle(t);
}

fn shown(scopes: &Scopes, index: usize) -> Option<f64> {
    scopes.borrow()[index]
        .clone()?
        .mask()
        .map(|mask| mask.width())
}

/// The widths of the cards drawn, widest first.
fn card_widths(t: &mut Tester) -> Vec<f64> {
    let mut widths: Vec<f64> = t
        .frame()
        .render_all::<Mounted<RenderPhysicalModel>>()
        .iter()
        .map(|card| card.size.expect("a laid-out card").width)
        .collect();
    widths.sort_by(|a, b| b.total_cmp(a));
    widths
}

#[test]
fn every_layout_implies_its_snap() {
    let cases = [
        (
            "multi-browse",
            CarouselLayout::default(),
            Some(KeylineSnap::SingleAdvance),
        ),
        (
            "hero",
            CarouselLayout::hero(Alignment::CENTER).expect("in range"),
            Some(KeylineSnap::SingleAdvance),
        ),
        (
            "full screen",
            CarouselLayout::full_screen(),
            Some(KeylineSnap::SingleAdvance),
        ),
        (
            "weighted",
            CarouselLayout::weighted([3.0, 2.0, 1.0]).expect("positive weights"),
            Some(KeylineSnap::SingleAdvance),
        ),
        (
            "uncontained",
            CarouselLayout::uncontained(150.0).expect("a valid extent"),
            None,
        ),
    ];
    for (name, layout, snap) in cases {
        assert_eq!(KeylineSnap::for_layout(&layout), snap, "{name}");
    }
}

#[test]
fn the_implied_snap_settles_a_release_and_none_scrolls_freely() {
    // The default multi-browse view returns to its first item after a short slow drag.
    let scopes = Scopes::default();
    let mut t = mount(view(10, &scopes));
    let large = shown(&scopes, 0).expect("item 0 shows");
    slow_drag(&mut t, 30.0);
    assert_eq!(
        shown(&scopes, 0),
        Some(large),
        "snapped back onto the first item"
    );
    t.finish();

    // Set to none, the same drag leaves the first item part way off its keyline.
    let scopes = Scopes::default();
    let mut t = mount(view(10, &scopes).snap(None));
    slow_drag(&mut t, 30.0);
    let free = shown(&scopes, 0).expect("item 0 shows");
    assert!(free < large, "scrolled freely: {free} < {large}");
    t.finish();

    // An uncontained view scrolls freely by default.
    let layout = CarouselLayout::uncontained(150.0).expect("a valid extent");
    let scopes = Scopes::default();
    let mut t = mount(view(10, &scopes).layout(layout));
    let progress = |scopes: &Scopes| scopes.borrow()[1].clone().expect("item 1 built").progress();
    let resting = progress(&scopes);
    slow_drag(&mut t, 30.0);
    let moved = progress(&scopes);
    assert!(
        moved != resting,
        "left between keylines: {moved} vs {resting}"
    );
    t.finish();
}

#[test]
fn cards_cover_the_shown_part_of_each_item() {
    let scopes = Scopes::default();
    let mut t = mount(view(10, &scopes));
    let expected: Vec<f64> = (0..3)
        .map(|index| shown(&scopes, index).expect("a shown item") - 2.0 * PADDING)
        .collect();
    let widths = card_widths(&mut t);
    assert_eq!(&widths[..3], &expected[..], "{widths:?}");
    // The content behind each card keeps the item's full extent, the large item's, and does
    // not reflow as its card narrows.
    let large = shown(&scopes, 0).expect("item 0 shows");
    for content in t.frame().render_all::<RenderColoredBox>() {
        assert_eq!(content.size.expect("laid-out content").width, large);
    }
    t.finish();
}

/// The widget's color beats the theme's, which beats the tokens, as the card paints it, and
/// the theme's elevation reaches the card. Each case shows one item, so its one card is read.
#[test]
fn the_widget_beats_the_theme_which_beats_the_tokens() {
    let themed = Color::rgb(11, 22, 33);
    let mine = Color::rgb(44, 55, 66);
    let mut theme = ThemeData::light();
    theme.carousel_view_theme = Some(CarouselViewThemeData {
        background_color: Some(themed),
        elevation: Some(3.0),
        ..Default::default()
    });
    let surface = ThemeData::light().color_scheme.surface;
    let cases = [
        ("tokens", Box::new(ThemeData::light()), None, surface, 0.0),
        ("theme", Box::new(theme.clone()), None, themed, 3.0),
        ("widget", Box::new(theme), Some(mine), mine, 3.0),
    ];
    for (name, theme, color, expected, elevation) in cases {
        let scopes = Scopes::default();
        let mut carousel = view(1, &scopes);
        if let Some(color) = color {
            carousel = carousel.background_color(color);
        }
        let mut t = mount_with(*theme, carousel);
        let card = t
            .frame()
            .read::<Mounted<RenderPhysicalModel>, (Color, f64)>(&find::root(), |card| {
                let card = card.configuration();
                (card.color(), card.elevation())
            })
            .expect("one card");
        assert_eq!(card, (expected, elevation), "{name}");
        t.finish();
    }
}

#[test]
fn a_tap_reports_its_card_and_cards_are_buttons_only_with_on_tap() {
    let taps = Rc::new(RefCell::new(Vec::new()));
    let scopes = Scopes::default();
    let tapped = {
        let taps = Rc::clone(&taps);
        view(10, &scopes).on_tap(move |_ctx, index| taps.borrow_mut().push(index))
    };
    let mut t = mount(tapped);
    let large = shown(&scopes, 0).expect("item 0 shows");
    let at = LogicalPoint::new(large / 2.0, HEIGHT / 2.0);
    t.perform(&tap_at(at));
    settle(&mut t);
    assert_eq!(*taps.borrow(), [0]);
    let buttons = t.find_all(&find::role(Role::Button).all()).len();
    assert!(buttons >= 3, "each shown card is a button: {buttons}");
    t.finish();

    let scopes = Scopes::default();
    let mut t = mount(view(10, &scopes));
    let buttons = t.find_all(&find::role(Role::Button).all()).len();
    assert_eq!(buttons, 0, "without on_tap a card is a plain surface");
    t.finish();
}

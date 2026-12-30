//! Panes of one backdrop group against each pane alone.

use super::*;
use flui_painting::paint::ColorMatrix;

const PAGE: (u32, u32) = (320, 240);

/// Panes 8 pixels apart in three rows, the first at the page's edges, each with a mark inside.
fn panes() -> Vec<Rect<f64>> {
    let at = |index: i32| (f64::from(index % 3), f64::from(index / 3));
    (0..9)
        .map(|index| {
            let (column, row) = at(index);
            Rect::from_xywh(3.0 + column * 105.0, 0.0 + row * 71.0, 97.0, 63.0)
        })
        .collect()
}

/// Stripes under panes of one group, each with a filter of its own.
fn page<'a>(panes: impl IntoIterator<Item = (Rect<f64>, &'a ImageFilter)>) -> LayerTree {
    let mut canvas = Canvas::new();
    let whole = Rect::from_xywh(0.0, 0.0, 320.0, 240.0);
    canvas.draw_rect(whole, &Paint::fill(Color::rgb(250, 240, 210)));
    for stripe in 0..20 {
        let ink = Color::rgb(20 + stripe * 11, 200 - stripe * 9, 90);
        let left = f64::from(stripe) * 16.0;
        let rect = Rect::from_xywh(left, left * 0.5, 9.0, 130.0);
        canvas.draw_rect(rect, &Paint::fill(ink));
    }
    let mut tree = LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
    let group = BackdropGroupKey::new();
    for (pane, filter) in panes {
        let glass = BackdropFilterLayer::new(filter.clone(), BlendMode::SrcOver, pane)
            .with_group(Some(group.clone()));
        let at = tree.push_child(tree.root(), Layer::from(glass));
        let mark = Rect::from_xywh(pane.left() + 60.0, pane.top() + 40.0, 30.0, 20.0);
        tree.push_child(at, picture(mark, Color::rgb(255, 0, 0)));
    }
    tree
}

/// A pane of a group shows what it shows with the group to itself: the panes share the runs of
/// their filter, or the passes of unlike blurs, and none reads what another drew.
pub(super) fn a_pane_shows_what_it_shows_alone(renderer: &HeadlessRenderer) {
    let render = |tree: &LayerTree| {
        renderer
            .render_layer_tree(tree, PAGE)
            .expect("the page draws")
    };
    let panes = panes();
    let modes = [
        TileMode::Decal,
        TileMode::Clamp,
        TileMode::Mirror,
        TileMode::Repeat,
    ];
    let blurs = [1.0, 5.0, 14.0].map(|sigma| (sigma, TileMode::Decal));
    let blurs = blurs.into_iter().chain(modes.map(|mode| (9.0, mode)));
    let blurs = blurs.map(|(sigma, mode)| {
        let length = FilterLength::new(sigma);
        ImageFilter::blur_with_tile_mode(length, length, mode)
    });
    let others = [
        ImageFilter::dilate(FilterLength::new(5.0)),
        ImageFilter::matrix(ColorMatrix::grayscale()),
    ];
    let blurs: Vec<ImageFilter> = blurs.collect();
    let alike = (blurs.iter().chain(&others)).map(|filter| vec![filter; panes.len()]);
    let unlike = blurs.iter().cycle().take(panes.len()).collect();
    for filters in alike.chain([unlike]) {
        let together = render(&page(panes.iter().copied().zip(filters.iter().copied())));
        for (index, (pane, filter)) in panes.iter().zip(filters).enumerate() {
            let alone = render(&page([(*pane, filter)]));
            let mut furthest = 0;
            for y in pane.top() as u32..(pane.bottom() as u32).min(PAGE.1) {
                for x in pane.left() as u32..(pane.right() as u32).min(PAGE.0) {
                    let at = ((y * PAGE.0 + x) * 4) as usize;
                    for channel in at..at + 4 {
                        furthest = furthest.max(together[channel].abs_diff(alone[channel]));
                    }
                }
            }
            assert!(
                furthest <= 1,
                "{filter:?}: pane {index} is {furthest} of 255 off what it shows alone"
            );
        }
    }
}

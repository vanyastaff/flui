//! A page drawn at random and the edits made to it, as plain descriptions: what a scene of it
//! holds is made by [`Stage`](super::stage::Stage).

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{
    paint::{BlendMode, Clip, TileMode},
    styling::Color,
};

use crate::tests::support::Numbers;

pub(super) const SIDE: u32 = 128;

/// A thing on the page, told from every other by its number for as long as it stands.
#[derive(Clone, Debug)]
pub(super) struct Item {
    pub(super) id: usize,
    pub(super) kind: Kind,
}

#[derive(Clone, Debug)]
pub(super) enum Kind {
    /// Commands recorded once and drawn again while they are unchanged.
    Ink(Ink),
    /// An effect over the items in it.
    Under(Under, Vec<Item>),
    /// A repaint boundary, a node of the scene that moves without what is in it.
    Node { at: (f64, f64), items: Vec<Item> },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Ink {
    pub(super) shape: Shape,
    pub(super) area: Rect<f64>,
    pub(super) color: Color,
    pub(super) mode: BlendMode,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Shape {
    Rect,
    Rounded,
    Oval,
    Outline,
    Star,
    Wave,
    Shadow,
    Ramp,
    Rings,
    Picture,
    Words,
    /// A rectangle and an oval over it, seen through one alpha.
    Faded,
    /// A rectangle turned under a rounded clip.
    Turned,
    /// The shadow inside a box.
    Hollow,
    Slice,
    /// A rounded rectangle blurred by its paint.
    Soft,
    /// An area with a hole, of triangles kept on the GPU.
    Land,
    /// A word along a bend, over its halo.
    Street,
}

const SHAPES: [Shape; 18] = [
    Shape::Rect,
    Shape::Rounded,
    Shape::Oval,
    Shape::Outline,
    Shape::Star,
    Shape::Wave,
    Shape::Shadow,
    Shape::Ramp,
    Shape::Rings,
    Shape::Picture,
    Shape::Words,
    Shape::Faded,
    Shape::Turned,
    Shape::Hollow,
    Shape::Slice,
    Shape::Soft,
    Shape::Land,
    Shape::Street,
];

#[derive(Clone, Copy, Debug)]
pub(super) enum Under {
    Group {
        alpha: f64,
        mode: BlendMode,
        isolated: bool,
    },
    Cut(Rect<f64>, Clip),
    CutRound(Rect<f64>, f64, Clip),
    CutSmooth(Rect<f64>, f64, Clip),
    CutStar(Rect<f64>, Clip),
    Map(Matrix4),
    /// A map a finger or an animation holds, whose text is not put on the pixel grid.
    Moving(Matrix4),
    Blur(f64, TileMode),
    Filter(Steps),
    /// A program over where a pixel stands in the box of what is under it.
    Shade,
    Tint(Color, BlendMode),
    Glass {
        area: Rect<f64>,
        filter: Steps,
        mode: BlendMode,
    },
    Mask(Rect<f64>),
}

/// A filter of one step to three, each over what the one before it made.
pub(super) type Steps = [Option<Step>; 3];

#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    Blur(f64, TileMode),
    Grow(f64),
    Shrink(f64),
    /// Turns the hue by degrees.
    Hue(f64),
    /// Inverts by a table of colours.
    Table,
}

/// The modes a draw and a group are mixed in: the usual one half of the time.
const MODES: [BlendMode; 8] = [
    BlendMode::Multiply,
    BlendMode::Overlay,
    BlendMode::Plus,
    BlendMode::Src,
    BlendMode::DstIn,
    BlendMode::DstOut,
    BlendMode::Xor,
    BlendMode::Difference,
];

/// Draws pages and their edits.
pub(super) struct Hand {
    numbers: Numbers,
    next: usize,
}

impl Hand {
    pub(super) fn new(seed: u64) -> Self {
        // Seeds beside each other start far apart.
        let scattered = seed.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        Self {
            numbers: Numbers::new(scattered | 1),
            next: 0,
        }
    }

    fn one_in(&mut self, count: u32) -> bool {
        self.numbers.below(count) == 0
    }

    fn any<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.numbers.below(of.len() as u32) as usize]
    }

    /// A length below `bound` in quarters of a pixel, a whole one half of the time.
    fn length(&mut self, bound: u32) -> f64 {
        if self.one_in(2) {
            f64::from(self.numbers.below(bound))
        } else {
            f64::from(self.numbers.below(bound * 4)) / 4.0
        }
    }

    fn area(&mut self) -> Rect<f64> {
        let (x, y) = (self.length(110) - 10.0, self.length(110) - 10.0);
        Rect::from_xywh(x, y, 4.0 + self.length(70), 4.0 + self.length(50))
    }

    fn color(&mut self) -> Color {
        let mut byte = || self.numbers.below(256) as u8;
        let (red, green, blue) = (byte(), byte(), byte());
        Color::rgba(red, green, blue, self.any(&[255, 255, 140, 40]))
    }

    fn mode(&mut self) -> BlendMode {
        if self.one_in(2) {
            self.any(&MODES)
        } else {
            BlendMode::SrcOver
        }
    }

    fn ink(&mut self) -> Ink {
        Ink {
            shape: self.any(&SHAPES),
            area: self.area(),
            color: self.color(),
            // Added light alone is not in tiles: its paths open a pass of four samples, whose edges
            // are a part of a level apart from the tiles a partial frame draws (ADR-0515), and
            // where Mesa's software driver lets a scissor out by half a pixel.
            mode: match self.mode() {
                BlendMode::Plus => BlendMode::SrcOver,
                mode if self.one_in(2) => mode,
                _ => BlendMode::SrcOver,
            },
        }
    }

    fn map(&mut self) -> Matrix4 {
        let middle = f64::from(SIDE) / 2.0;
        let turn = self.length(40) / 20.0 - 1.0;
        let about = |map| {
            Matrix4::translation(middle, middle, 0.0)
                * map
                * Matrix4::translation(-middle, -middle, 0.0)
        };
        match self.numbers.below(4) {
            0 => Matrix4::translation(self.length(20) - 10.0, self.length(20) - 10.0, 0.0),
            1 => about(Matrix4::rotation_z(turn)),
            2 => {
                let scale = 0.5 + self.length(20) / 10.0;
                about(Matrix4::scaling(scale, scale, 1.0))
            }
            _ => {
                let mut camera = Matrix4::IDENTITY;
                camera.m[11] = -1.0 / 300.0;
                about(camera * Matrix4::rotation_y(turn))
            }
        }
    }

    fn under(&mut self) -> Under {
        let clip = self.any(&[
            Clip::HardEdge,
            Clip::AntiAlias,
            Clip::AntiAliasWithSaveLayer,
        ]);
        match self.numbers.below(12) {
            0 => Under::Group {
                alpha: self.any(&[0.0, 0.4, 0.75, 1.0]),
                mode: self.mode(),
                isolated: self.one_in(3),
            },
            1 => Under::Cut(self.area(), clip),
            2 => Under::CutRound(self.area(), self.length(16), clip),
            3 => Under::CutSmooth(self.area(), self.length(16), clip),
            4 => Under::CutStar(self.area(), clip),
            5 => Under::Map(self.map()),
            6 => Under::Moving(self.map()),
            7 => Under::Blur(
                0.5 + self.length(5),
                self.any(&[TileMode::Decal, TileMode::Clamp, TileMode::Mirror]),
            ),
            8 => Under::Tint(
                self.color(),
                self.any(&[BlendMode::SrcIn, BlendMode::Modulate, BlendMode::SrcOver]),
            ),
            9 => Under::Mask(self.area()),
            10 if self.one_in(2) => Under::Shade,
            10 => Under::Filter(self.steps()),
            _ => Under::Glass {
                area: self.area(),
                filter: if self.one_in(2) {
                    self.steps()
                } else {
                    [
                        Some(Step::Blur(1.0 + self.length(5), TileMode::Decal)),
                        None,
                        None,
                    ]
                },
                mode: self.any(&[BlendMode::SrcOver, BlendMode::SrcOver, BlendMode::Src]),
            },
        }
    }

    fn steps(&mut self) -> Steps {
        let count = 1 + self.numbers.below(3);
        [0, 1, 2].map(|at| (at < count).then(|| self.step()))
    }

    fn step(&mut self) -> Step {
        let radius = f64::from(self.numbers.below(4));
        match self.numbers.below(5) {
            0 => Step::Blur(0.5 + radius, self.any(&[TileMode::Decal, TileMode::Clamp])),
            1 => Step::Grow(radius),
            2 => Step::Shrink(radius),
            3 => Step::Hue(30.0 + radius * 60.0),
            _ => Step::Table,
        }
    }

    /// An item with nothing deeper than `depth` levels in it.
    fn item(&mut self, depth: u32) -> Item {
        let kind = match self.numbers.below(if depth == 0 { 3 } else { 6 }) {
            0..=2 => Kind::Ink(self.ink()),
            3 | 4 => Kind::Under(self.under(), self.items(depth - 1)),
            _ => Kind::Node {
                at: self.place(),
                items: self.items(depth - 1),
            },
        };
        self.numbered(kind)
    }

    fn numbered(&mut self, kind: Kind) -> Item {
        self.next += 1;
        let id = self.next;
        Item { id, kind }
    }

    fn items(&mut self, depth: u32) -> Vec<Item> {
        (0..=self.numbers.below(3))
            .map(|_| self.item(depth))
            .collect()
    }

    fn place(&mut self) -> (f64, f64) {
        (self.length(30) - 15.0, self.length(30) - 15.0)
    }

    /// A page of a ground and a few items over it.
    pub(super) fn page(&mut self) -> Vec<Item> {
        let ground = Ink {
            shape: Shape::Rect,
            area: Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
            color: Color::rgb(230, 232, 240),
            mode: BlendMode::SrcOver,
        };
        let mut page = vec![self.numbered(Kind::Ink(ground))];
        for _ in 0..4 {
            let item = self.item(3);
            page.push(item);
        }
        page
    }

    /// Changes one thing of `page`.
    pub(super) fn edit(&mut self, page: &mut Vec<Item>) {
        match self.numbers.below(10) {
            0..=5 => {
                let at = self.numbers.below(count(page) as u32) as usize;
                let mut at = at;
                let mut change = |item: &mut Item| self.change(item);
                let _found = visit(page, &mut at, &mut change);
            }
            6 | 7 => {
                let item = self.item(2);
                self.list(page, |hand, list| {
                    let at = hand.numbers.below(list.len() as u32 + 1) as usize;
                    list.insert(at, item);
                });
            }
            8 => {
                let mut taken = None;
                self.list(page, |hand, list| {
                    if !list.is_empty() {
                        taken = Some(list.remove(hand.numbers.below(list.len() as u32) as usize));
                    }
                });
                // Half of the time it goes to another place of the page as it is.
                if let Some(item) = taken
                    && self.one_in(2)
                {
                    self.list(page, |hand, list| {
                        let at = hand.numbers.below(list.len() as u32 + 1) as usize;
                        list.insert(at, item);
                    });
                }
            }
            _ => self.list(page, |hand, list| {
                if list.len() > 1 {
                    let (one, other) = (
                        hand.numbers.below(list.len() as u32),
                        hand.numbers.below(list.len() as u32),
                    );
                    list.swap(one as usize, other as usize);
                }
            }),
        }
    }

    fn change(&mut self, item: &mut Item) {
        match &mut item.kind {
            Kind::Ink(ink) => match self.numbers.below(3) {
                0 => ink.color = self.color(),
                1 => ink.area = self.area(),
                _ => *ink = self.ink(),
            },
            Kind::Under(under, _) => *under = self.under(),
            Kind::Node { at, .. } => *at = self.place(),
        }
    }

    /// Hands one of the lists of `page`, itself or one within an item, to `with`.
    fn list(&mut self, page: &mut Vec<Item>, with: impl FnOnce(&mut Self, &mut Vec<Item>)) {
        let mut lists = Vec::new();
        paths(page, &mut Vec::new(), &mut lists);
        let path = lists.swap_remove(self.numbers.below(lists.len() as u32) as usize);
        let list = path.iter().fold(page, |list, &at| {
            list[at].inside_mut().expect("a path goes through lists")
        });
        with(self, list);
    }
}

impl Item {
    pub(super) fn inside(&self) -> Option<&Vec<Item>> {
        match &self.kind {
            Kind::Ink(_) => None,
            Kind::Under(_, items) | Kind::Node { items, .. } => Some(items),
        }
    }

    fn inside_mut(&mut self) -> Option<&mut Vec<Item>> {
        match &mut self.kind {
            Kind::Ink(_) => None,
            Kind::Under(_, items) | Kind::Node { items, .. } => Some(items),
        }
    }
}

fn paths(list: &[Item], here: &mut Vec<usize>, found: &mut Vec<Vec<usize>>) {
    found.push(here.clone());
    for (at, item) in list.iter().enumerate() {
        if let Some(items) = item.inside() {
            here.push(at);
            paths(items, here, found);
            here.pop();
        }
    }
}

/// Whether a filter that goes by the box of what it holds has a clip under it that a map turns. The
/// box of a turned clip is known to the pixels around it alone, so what the clip hides whole may
/// still count, and a change of it repaints nothing (docs/gaps.md, "A hidden draw under a turned clip
/// moves the box of a filter").
pub(super) fn boxes_a_turned_clip(items: &[Item]) -> bool {
    turned_clip(items, false, false)
}

fn turned_clip(items: &[Item], turned: bool, boxed: bool) -> bool {
    items.iter().any(|item| {
        let (mut turned, mut boxed) = (turned, boxed);
        if let Kind::Under(under, _) = &item.kind {
            match under {
                Under::Map(map) | Under::Moving(map) => {
                    turned |= map.m[1] != 0.0 || map.m[4] != 0.0;
                }
                Under::Shade => boxed = true,
                Under::Blur(_, tile) => boxed |= *tile != TileMode::Decal,
                Under::Filter(steps) => {
                    boxed |= (steps.iter().flatten()).any(
                        |step| matches!(step, Step::Blur(_, tile) if *tile != TileMode::Decal),
                    );
                }
                Under::Cut(..)
                | Under::CutRound(..)
                | Under::CutSmooth(..)
                | Under::CutStar(..)
                    if turned && boxed =>
                {
                    return true;
                }
                _ => {}
            }
        }
        (item.inside()).is_some_and(|items| turned_clip(items, turned, boxed))
    })
}

fn count(items: &[Item]) -> usize {
    let inside = |item: &Item| item.inside().map_or(0, |items| count(items));
    items.iter().map(|item| 1 + inside(item)).sum()
}

/// Hands the item number `at`, counted from the outside in, to `with`.
fn visit(items: &mut [Item], at: &mut usize, with: &mut impl FnMut(&mut Item)) -> bool {
    items.iter_mut().any(|item| {
        if *at == 0 {
            with(item);
            return true;
        }
        *at -= 1;
        item.inside_mut()
            .is_some_and(|items| visit(items, at, with))
    })
}

/// Every number a page has.
pub(super) fn ids(items: &[Item], found: &mut Vec<usize>) {
    for item in items {
        found.push(item.id);
        ids(item.inside().map_or(&[], Vec::as_slice), found);
    }
}

/// `items` without the one numbered `id`; `keeping` what was in it leaves that in its place.
pub(super) fn without(items: &[Item], id: usize, keeping: bool) -> Vec<Item> {
    let mut left = Vec::new();
    for item in items {
        if item.id == id {
            if keeping {
                left.extend(item.inside().into_iter().flatten().cloned());
            }
            continue;
        }
        let mut item = item.clone();
        if let Some(inside) = item.inside_mut() {
            *inside = without(inside, id, keeping);
        }
        left.push(item);
    }
    left
}

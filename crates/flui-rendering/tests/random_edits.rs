//! Random trees of clips, repaint boundaries, scales, opacities, blurs, tints and groups under random edits:
//! a scrolled window, a faded group, another blur, a strip that draws farther, a subtree taken out,
//! put in or moved to another parent. Each frame shows what a fresh owner's of the same tree does,
//! and once the owner owes no frame its scene is the fresh one's: the same layers, the same rects, as
//! many scene nodes, and as many boundary records (ADR-0406, ADR-0490 §6).
//!
//! What the passes before left behind (a record of a boundary that is hidden now, an orphan of one
//! that was removed, a boundary served alone and taken back) shows as a node or a record too many,
//! or as a picture that is missing once it comes back into view. The trees hold no paint anchor and
//! no turn or shear, and hits are not compared: `paint_reach` and `nested_turns` have those.
//!
//! Most strips state a bound for what they draw (ADR-0490 §4). In the runs after the first
//! [`SEEDS`] it is any bound, so ink may lie outside it: the scene that owes no frame is the fresh
//! one's all the same.

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_foundation::testing::goals::Goals;
use flui_foundation::{RenderId, Variable};
use flui_layer::{Layer, ResyncReason, StaysWithin};
use flui_objects::{
    RenderBlendGroup, RenderColorFiltered, RenderImageFiltered, RenderOpacity,
    RenderRepaintBoundary, RenderTransform,
};
use flui_painting::DrawOp;
use flui_painting::paint::{
    BlendMode, BlurAxis, Clip, ColorFilter, FilterLength, ImageFilter, TileMode,
};
use flui_painting::styling::Color;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::PaintContext;
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{
    DrawList, SceneHost, TreeNode, box_node, tree, update_render_object,
};

use flui_rendering::traits::PaintOpacity;

use crate::hidden_blocks::Column;
use crate::measured_children::drawn;
use crate::nested_boundary_capture::{Lcg, fingerprint};
use crate::paint_reach::{Strip, Window};

const SEEDS: u64 = 600;
/// The runs whose strips may draw outside the bounds they state.
const CARELESS: std::ops::Range<u64> = SEEDS..SEEDS + 200;
/// The runs over a column of [`ROWS`] subtrees, which a paint steps over by blocks (ADR-0490 §5).
const LONG: std::ops::Range<u64> = CARELESS.end..CARELESS.end + 200;
/// The runs over such a column whose rows are painted in spaces of their own at times (ADR-0622 §5).
const APART: std::ops::Range<u64> = LONG.end..LONG.end + 200;
const ROWS: usize = 40;
const FRAMES: usize = 14;

/// Room for all a filter fills.
const EVERYTHING: Rect<f64> = Rect::from_ltrb(-1e6, -1e6, 1e6, 1e6);

/// How far a strip draws above its box: not, inside a window that hides its box, and past a kept
/// boundary's margin.
const RISES: [f64; 4] = [0.0, 5.0, 30.0, 400.0];
const SCROLLS: [f64; 4] = [0.0, 15.0, 45.0, 400.0];
const ALPHAS: [f64; 4] = [0.0, 0.3, 0.7, 1.0];
const TOPS: [f64; 4] = [0.0, 30.0, 60.0, 400.0];
/// How far apart a column lays its rows out: over each other, touching, and past a margin.
const PITCHES: [f64; 4] = [0.0, 20.0, 35.0, 300.0];
const SCALES: [f64; 4] = [0.0, 0.5, 1.0, 2.0];
/// Sigmas of no blur, of one on the shortest step, on a later one and past a kept boundary's margin.
const SIGMAS: [f64; 4] = [0.0, 3.0, 15.0, 100.0];

/// What a node of the random tree is.
#[derive(Clone, Debug)]
enum Kind {
    /// A leaf that draws a rect of `color` from `rise` px above its box, and `stated` px as its
    /// bound says.
    Strip {
        rise: f64,
        stated: Option<f64>,
        color: Color,
    },
    /// A leaf that clips to its box and fills whatever the clip leaves it.
    Fill,
    /// A repaint boundary of one child.
    Boundary,
    /// An opacity of one child; at 0 it paints none.
    Opacity { alpha: f64 },
    /// A clip over its children, 20 px apart from `-scroll`.
    Window { scroll: f64 },
    /// A transform of one child, which draws it `scale` times as large; at 0 it draws nothing.
    Scaled { scale: f64 },
    /// A blur of one child. `tiled`, it smears the child over all its clips show.
    Blurred { sigma: f64, tiled: bool },
    /// A tint of one child, which paints every pixel its clips show if it `fills`.
    Tinted { fills: bool },
    /// A group of one child in a mode that multiplies, or in one that `erases` what its clips show.
    Grouped { alpha: f64, erases: bool },
    /// A box that lays its children out `pitch` px apart.
    Column { pitch: f64, paints: Paints },
    /// A box that paints its children `top` px down. The cell is the live render object's.
    Lowered { top: Rc<Cell<f64>> },
}

#[derive(Debug)]
struct Item {
    kind: Kind,
    parent: Option<usize>,
    children: Vec<usize>,
    /// The render object the retained owner holds for it.
    live: Option<RenderId>,
}

/// The tree as it should be, and the retained owner's nodes of it.
struct Model {
    items: Vec<Item>,
    rng: Lcg,
    /// Whether a strip may draw outside the bound it states.
    careless: bool,
    /// Whether it is a column of [`ROWS`] subtrees.
    long: bool,
    paints: &'static [Paints],
}

/// How a [`Kind::Column`] paints its rows.
#[derive(Clone, Copy, Debug)]
enum Paints {
    Once,
    /// Every row, then every row over them.
    Twice,
    /// The first 20 rows at half opacity, the others under a clip of their own.
    InScopes,
    /// Rows 8 to 30 alone.
    Some,
    /// Each row in a space of its own.
    Apart,
    /// Each second row in a space of its own.
    SomeApart,
    /// The last row first.
    Reversed,
}

const PAINTS: [Paints; 5] = [
    Paints::Once,
    Paints::Twice,
    Paints::InScopes,
    Paints::Some,
    Paints::Reversed,
];

/// How the columns of an [`APART`] run paint. A boundary in a row painted twice keeps its last place.
const PAINTS_APART: [Paints; 6] = [
    Paints::Once,
    Paints::Apart,
    Paints::SomeApart,
    Paints::InScopes,
    Paints::Twice,
    Paints::Reversed,
];

fn column(pitch: f64, paints: Paints) -> Column {
    Column::new(pitch, move |ctx| {
        let count = ctx.child_count();
        let paint = |ctx: &mut PaintContext<'_, Variable>, rows: std::ops::Range<usize>| {
            for row in rows {
                if row < count {
                    ctx.paint_child(row);
                }
            }
        };
        match paints {
            Paints::Once => ctx.paint_children(),
            Paints::Twice => {
                ctx.paint_children();
                ctx.paint_children();
            }
            Paints::InScopes => {
                ctx.with_opacity(PaintOpacity::new(0.5), |ctx| paint(ctx, 0..20));
                let half = Rect::from_ltrb(0.0, 0.0, 50.0, 1e4);
                ctx.with_clip_rect(half, Clip::HardEdge, |ctx| paint(ctx, 20..count));
            }
            Paints::Some => paint(ctx, 8..30),
            Paints::Apart => {
                (0..count).for_each(|row| ctx.paint_child_in_own_space(row, StaysWithin::ALWAYS));
            }
            Paints::SomeApart => (0..count).for_each(|row| match row % 2 {
                0 => ctx.paint_child_in_own_space(row, StaysWithin::ALWAYS),
                _ => ctx.paint_child(row),
            }),
            Paints::Reversed => ctx.paint_children_reverse(),
        }
    })
}

fn scaling(scale: f64) -> Matrix4 {
    Matrix4::scaling(scale, scale, 1.0)
}

fn blur(sigma: f64, tiled: bool) -> ImageFilter {
    let sigma = FilterLength::new(sigma);
    let edges = if tiled {
        TileMode::Clamp
    } else {
        TileMode::Decal
    };
    ImageFilter::blur_with_tile_mode(sigma, sigma, edges)
}

fn tint(fills: bool) -> ColorFilter {
    let mode = if fills {
        BlendMode::SrcOver
    } else {
        BlendMode::SrcIn
    };
    ColorFilter::mode(Color::rgba(0, 0, 255, 128), mode)
}

fn mode(erases: bool) -> BlendMode {
    if erases {
        BlendMode::DstIn
    } else {
        BlendMode::Multiply
    }
}

pub(crate) fn strip(rise: f64, stated: Option<f64>) -> Strip {
    Strip {
        paints: Arc::default(),
        rise,
        unplaced: false,
        sunk: 0.0,
        anchored: false,
        flood: false,
        ruled: false,
        clipped: false,
        fails: false,
        by_ratio: false,
        stated,
        color: Color::rgb(255, 0, 0),
    }
}

impl Model {
    /// A window over three random subtrees, item 0; in a [`LONG`] or [`APART`] run, over a column of small ones.
    fn new(seed: u64) -> Self {
        let mut model = Self {
            items: Vec::new(),
            rng: Lcg(seed),
            careless: CARELESS.contains(&seed),
            long: seed >= LONG.start,
            paints: if APART.contains(&seed) {
                &PAINTS_APART
            } else {
                &PAINTS
            },
        };
        let root = model.push(Kind::Window { scroll: 0.0 });
        if model.long {
            let column = model.push(Kind::Column {
                pitch: 20.0,
                paints: Paints::Once,
            });
            for _ in 0..ROWS {
                let row = model.subtree(1);
                model.attach(column, row, usize::MAX);
            }
            model.attach(root, column, 0);
            return model;
        }
        for _ in 0..3 {
            let child = model.subtree(3);
            model.attach(root, child, usize::MAX);
        }
        model
    }

    fn push(&mut self, kind: Kind) -> usize {
        self.items.push(Item {
            kind,
            parent: None,
            children: Vec::new(),
            live: None,
        });
        self.items.len() - 1
    }

    fn attach(&mut self, parent: usize, child: usize, at: usize) {
        let children = &mut self.items[parent].children;
        children.insert(at.min(children.len()), child);
        self.items[child].parent = Some(parent);
    }

    fn detach(&mut self, child: usize) {
        if let Some(parent) = self.items[child].parent.take() {
            self.items[parent].children.retain(|&other| other != child);
        }
    }

    fn one_of(&mut self, values: [f64; 4]) -> f64 {
        values[self.rng.next(values.len())]
    }

    /// How a strip draws: [`Kind::Strip`].
    fn risen(&mut self) -> (f64, Option<f64>) {
        let rise = self.one_of(RISES);
        let stated = (self.rng.next(3) > 0).then(|| {
            let any = self.one_of(RISES);
            if self.careless { any } else { any.max(rise) }
        });
        (rise, stated)
    }

    /// The colour of a strip: [`Kind::Strip`].
    fn color(&mut self) -> Color {
        let red = u8::try_from(self.rng.next(200)).expect("below 200");
        Color::rgb(red, 0, 0)
    }

    /// How a node blurs: [`Kind::Blurred`].
    fn blurred(&mut self) -> (f64, bool) {
        (self.one_of(SIGMAS), self.rng.next(4) == 0)
    }

    /// How a node groups: [`Kind::Grouped`].
    fn grouped(&mut self) -> (f64, bool) {
        (self.one_of(ALPHAS), self.rng.next(2) == 0)
    }

    /// A random subtree at most `depth` levels above its strips, attached to nothing.
    fn subtree(&mut self, depth: usize) -> usize {
        let roll = if depth == 0 { 0 } else { self.rng.next(12) };
        let (kind, children) = match roll {
            0 | 1 if self.rng.next(4) == 0 => (Kind::Fill, 0),
            0 | 1 => {
                let (rise, stated) = self.risen();
                let color = self.color();
                (
                    Kind::Strip {
                        rise,
                        stated,
                        color,
                    },
                    0,
                )
            }
            2..=4 => (Kind::Boundary, 1),
            5 => {
                let alpha = self.one_of(ALPHAS);
                (Kind::Opacity { alpha }, 1)
            }
            6 => {
                let scale = self.one_of(SCALES);
                (Kind::Scaled { scale }, 1)
            }
            7 => {
                let scroll = self.one_of(SCROLLS);
                (Kind::Window { scroll }, 1 + self.rng.next(3))
            }
            8 => {
                let (sigma, tiled) = self.blurred();
                (Kind::Blurred { sigma, tiled }, 1)
            }
            9 => {
                let fills = self.rng.next(2) == 0;
                (Kind::Tinted { fills }, 1)
            }
            10 => {
                let (alpha, erases) = self.grouped();
                (Kind::Grouped { alpha, erases }, 1)
            }
            _ => {
                let top = Rc::new(Cell::new(self.one_of(TOPS)));
                (Kind::Lowered { top }, 1 + self.rng.next(2))
            }
        };
        let item = self.push(kind);
        for _ in 0..children {
            let child = self.subtree(depth - 1);
            self.attach(item, child, usize::MAX);
        }
        item
    }

    /// The render objects of `item` and what is under it, each labelled by its number.
    fn spec(&self, item: usize, labels: &[&'static str]) -> TreeNode {
        let node = match &self.items[item].kind {
            Kind::Strip {
                rise,
                stated,
                color,
            } => box_node(Strip {
                color: *color,
                ..strip(*rise, *stated)
            }),
            Kind::Fill => box_node(Strip {
                flood: true,
                ruled: false,
                clipped: true,
                ..strip(0.0, None)
            }),
            Kind::Boundary => box_node(Mounted::new(RenderRepaintBoundary)),
            Kind::Opacity { alpha } => box_node(Mounted::new(RenderOpacity::new(*alpha))),
            Kind::Scaled { scale } => box_node(Mounted::new(RenderTransform::new(scaling(*scale)))),
            Kind::Blurred { sigma, tiled } => {
                box_node(Mounted::new(RenderImageFiltered::new(blur(*sigma, *tiled))))
            }
            Kind::Tinted { fills } => {
                box_node(Mounted::new(RenderColorFiltered::new(tint(*fills))))
            }
            Kind::Grouped { alpha, erases } => box_node(Mounted::new(
                RenderBlendGroup::new(mode(*erases)).with_opacity(*alpha),
            )),
            Kind::Window { scroll } => box_node(Window {
                scroll: *scroll,
                ..Window::new()
            }),
            Kind::Column { pitch, paints } => box_node(column(*pitch, *paints)),
            Kind::Lowered { top } => {
                let top = Rc::clone(top);
                drawn(move |ctx| {
                    for i in 0..ctx.child_count() {
                        ctx.paint_child_at(i, Offset::new(0.0, top.get()));
                    }
                })
            }
        };
        self.items[item]
            .children
            .iter()
            .fold(node.label(labels[item]), |node, &child| {
                node.child(self.spec(child, labels))
            })
    }

    /// `item` and everything under it.
    fn under(&self, item: usize) -> Vec<usize> {
        let mut found = vec![item];
        let mut read = 0;
        while let Some(&next) = found.get(read) {
            found.extend(&self.items[next].children);
            read += 1;
        }
        found
    }

    /// One item of the tree `is` holds of, if there is any.
    fn pick(&mut self, is: impl Fn(&Item) -> bool) -> Option<usize> {
        let mut found = self.under(0);
        found.retain(|&item| is(&self.items[item]));
        (!found.is_empty()).then(|| found[self.rng.next(found.len())])
    }

    fn live(&self, item: usize) -> RenderId {
        self.items[item]
            .live
            .expect("an item of the tree is mounted")
    }
}

/// An item that takes any number of children.
fn is_a_list(item: &Item) -> bool {
    matches!(
        item.kind,
        Kind::Window { .. } | Kind::Lowered { .. } | Kind::Column { .. }
    )
}

/// A retained owner under the edits of a model.
struct Retained {
    model: Model,
    owner: PipelineOwner,
    scene: SceneHost,
    labels: Vec<&'static str>,
    /// What was done, for a failure to print.
    log: String,
}

impl Retained {
    fn mount(seed: u64, labels: Vec<&'static str>) -> Self {
        let model = Model::new(seed);
        let mut retained = Self {
            owner: owner(),
            scene: SceneHost::new(),
            model,
            labels,
            log: String::new(),
        };
        let root = retained.mount_item(0);
        retained.owner.set_root_id(Some(root));
        retained
    }

    /// Mounts `item`'s subtree under no parent.
    fn mount_item(&mut self, item: usize) -> RenderId {
        let spec = self.model.spec(item, &self.labels);
        let (id, registry) = tree::mount(&mut self.owner, spec);
        for item in self.model.under(item) {
            self.model.items[item].live = registry.get(self.labels[item]);
        }
        id
    }

    /// Hands the owner the children of `parent` as the model has them.
    fn sync(&mut self, parent: usize) {
        let children: Vec<RenderId> = self.model.items[parent]
            .children
            .iter()
            .map(|&child| self.model.live(child))
            .collect();
        let _ = self
            .owner
            .set_render_children(self.model.live(parent), &children);
    }

    /// Makes one random edit, of the model and of the retained owner alike.
    fn edit(&mut self) {
        let roll = self.model.rng.next(45);
        let done = match roll {
            0..=2 => self.mark(),
            3..=5 => self.scroll(),
            6..=8 => self.fade(),
            9..=11 => self.lower().or_else(|| self.space()),
            12..=14 => self.rise(),
            15 | 16 => self.take_out(),
            17 | 18 => self.put_in(),
            19 | 20 => self.move_to_another(),
            21 => self.turn_over(),
            22 => self.unwrap(),
            23 => Some(self.renew()),
            24..=27 => self.blur(),
            28 | 29 => self.tint(),
            33 | 34 => self.regroup(),
            35..=44 => self.recolor(),
            _ => self.scale(),
        };
        if let Some(done) = done {
            let _ = write!(self.log, " {done};");
        }
    }

    fn mark(&mut self) -> Option<String> {
        let item = self.model.pick(|_| true)?;
        self.owner.mark_needs_paint(self.model.live(item));
        Some(format!("mark {item}"))
    }

    fn scroll(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Window { .. }))?;
        let scroll = self.model.one_of(SCROLLS);
        self.model.items[item].kind = Kind::Window { scroll };
        update_render_object::<Window>(&mut self.owner, self.model.live(item), |window| {
            window.scroll = scroll;
            RenderUpdateImpact::PAINT
        });
        Some(format!("scroll {item} to {scroll}"))
    }

    fn fade(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Opacity { .. }))?;
        let alpha = self.model.one_of(ALPHAS);
        self.model.items[item].kind = Kind::Opacity { alpha };
        update_render_object::<Mounted<RenderOpacity>>(
            &mut self.owner,
            self.model.live(item),
            |opacity| opacity.update(&mut RenderOpacity::new(alpha)),
        );
        Some(format!("fade {item} to {alpha}"))
    }

    fn scale(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Scaled { .. }))?;
        let scale = self.model.one_of(SCALES);
        self.model.items[item].kind = Kind::Scaled { scale };
        update_render_object::<Mounted<RenderTransform>>(
            &mut self.owner,
            self.model.live(item),
            |node| node.update(&mut RenderTransform::new(scaling(scale))),
        );
        Some(format!("scale {item} to {scale}"))
    }

    fn blur(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Blurred { .. }))?;
        let (sigma, tiled) = self.model.blurred();
        self.model.items[item].kind = Kind::Blurred { sigma, tiled };
        let id = self.model.live(item);
        update_render_object::<Mounted<RenderImageFiltered>>(&mut self.owner, id, |node| {
            node.update(&mut RenderImageFiltered::new(blur(sigma, tiled)))
        });
        Some(format!("blur {item} by {sigma}, tiled {tiled}"))
    }

    fn tint(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Tinted { .. }))?;
        let fills = self.model.rng.next(2) == 0;
        self.model.items[item].kind = Kind::Tinted { fills };
        let id = self.model.live(item);
        update_render_object::<Mounted<RenderColorFiltered>>(&mut self.owner, id, |node| {
            node.update(&mut RenderColorFiltered::new(tint(fills)))
        });
        Some(format!("tint {item}, filling {fills}"))
    }

    fn regroup(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Grouped { .. }))?;
        let (alpha, erases) = self.model.grouped();
        self.model.items[item].kind = Kind::Grouped { alpha, erases };
        let id = self.model.live(item);
        update_render_object::<Mounted<RenderBlendGroup>>(&mut self.owner, id, |group| {
            group.update(&mut RenderBlendGroup::new(mode(erases)).with_opacity(alpha))
        });
        Some(format!("group {item} at {alpha}, erasing {erases}"))
    }

    fn space(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Column { .. }))?;
        let pitch = self.model.one_of(PITCHES);
        let of = self.model.paints;
        let paints = of[self.model.rng.next(of.len())];
        self.model.items[item].kind = Kind::Column { pitch, paints };
        update_render_object::<Column>(&mut self.owner, self.model.live(item), |live| {
            *live = column(pitch, paints);
            RenderUpdateImpact::LAYOUT
        });
        Some(format!("space {item} by {pitch}, painted {paints:?}"))
    }

    fn lower(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Lowered { .. }))?;
        let to = self.model.one_of(TOPS);
        if let Kind::Lowered { top } = &self.model.items[item].kind {
            top.set(to);
        }
        self.owner.mark_needs_paint(self.model.live(item));
        Some(format!("lower {item} to {to}"))
    }

    fn rise(&mut self) -> Option<String> {
        let item = self
            .model
            .pick(|item| matches!(item.kind, Kind::Strip { .. }))?;
        let (rise, stated) = self.model.risen();
        if let Kind::Strip {
            rise: old,
            stated: bound,
            ..
        } = &mut self.model.items[item].kind
        {
            (*old, *bound) = (rise, stated);
        }
        update_render_object::<Strip>(&mut self.owner, self.model.live(item), |strip| {
            (strip.rise, strip.stated) = (rise, stated);
            RenderUpdateImpact::PAINT
        });
        Some(format!("rise {item} to {rise}, stated {stated:?}"))
    }

    /// Draws one to three strips in other colours: each reaches as far as it did, so that its
    /// boundary can be painted in place.
    fn recolor(&mut self) -> Option<String> {
        let mut done = String::from("recolor");
        for _ in 0..=self.model.rng.next(3) {
            let item = self
                .model
                .pick(|item| matches!(item.kind, Kind::Strip { .. }))?;
            let to = self.model.color();
            if let Kind::Strip { color, .. } = &mut self.model.items[item].kind {
                *color = to;
            }
            update_render_object::<Strip>(&mut self.owner, self.model.live(item), |strip| {
                strip.color = to;
                RenderUpdateImpact::PAINT
            });
            let _ = write!(done, " {item}");
        }
        Some(done)
    }

    /// Removes a child of a list, with everything under it.
    fn take_out(&mut self) -> Option<String> {
        let list = self
            .model
            .pick(|item| is_a_list(item) && !item.children.is_empty())?;
        let at = self.model.rng.next(self.model.items[list].children.len());
        let child = self.model.items[list].children[at];
        self.model.detach(child);
        self.owner.remove_render_object(self.model.live(child));
        for gone in self.model.under(child) {
            self.model.items[gone].live = None;
        }
        self.sync(list);
        Some(format!("take {child} out of {list}"))
    }

    /// Puts a new subtree into a list.
    fn put_in(&mut self) -> Option<String> {
        // The labels are a fixed stock.
        if self.model.items.len() + 40 > self.labels.len() {
            return None;
        }
        let list = self.model.pick(is_a_list)?;
        let child = self.model.subtree(2);
        let at = self.model.rng.next(4);
        self.mount_item(child);
        self.model.attach(list, child, at);
        self.sync(list);
        Some(format!("put {child} into {list} at {at}"))
    }

    /// Moves a child of a list into another list that is not under it.
    fn move_to_another(&mut self) -> Option<String> {
        let from = self
            .model
            .pick(|item| is_a_list(item) && !item.children.is_empty())?;
        let at = self.model.rng.next(self.model.items[from].children.len());
        let child = self.model.items[from].children[at];
        let inside = self.model.under(child);
        let to = self.model.pick(is_a_list)?;
        if inside.contains(&to) {
            return None;
        }
        let at = self.model.rng.next(4);
        self.model.detach(child);
        self.model.attach(to, child, at);
        self.sync(to);
        self.sync(from);
        Some(format!("move {child} from {from} to {to} at {at}"))
    }

    /// Turns the children of a list over.
    fn turn_over(&mut self) -> Option<String> {
        let list = self
            .model
            .pick(|item| is_a_list(item) && item.children.len() > 1)?;
        self.model.items[list].children.reverse();
        self.sync(list);
        Some(format!("turn {list} over"))
    }

    /// Moves the child of a boundary or an opacity into a list and removes what held it.
    fn unwrap(&mut self) -> Option<String> {
        let holder = self.model.pick(|item| {
            matches!(
                item.kind,
                Kind::Boundary
                    | Kind::Opacity { .. }
                    | Kind::Scaled { .. }
                    | Kind::Blurred { .. }
                    | Kind::Tinted { .. }
                    | Kind::Grouped { .. }
            )
        })?;
        let child = self.model.items[holder].children[0];
        let inside = self.model.under(holder);
        let to = self.model.pick(is_a_list)?;
        let parent = self.model.items[holder].parent?;
        if inside.contains(&to) || !is_a_list(&self.model.items[parent]) {
            return None;
        }
        self.model.detach(child);
        self.model.attach(to, child, 0);
        self.model.detach(holder);
        self.sync(to);
        self.owner.remove_render_object(self.model.live(holder));
        self.model.items[holder].live = None;
        self.sync(parent);
        Some(format!("unwrap {child} of {holder} into {to}"))
    }

    /// Starts the scene over, as a lost device does.
    fn renew(&mut self) -> String {
        let _ = self.scene.owner_mut().renew(ResyncReason::RasterReset);
        self.owner.mark_needs_paint(self.model.live(0));
        "renew the scene".to_owned()
    }

    fn frame(&mut self) {
        let _ = self
            .scene
            .run_frame(&mut self.owner)
            .unwrap_or_else(|error| panic!("{}: {error}", self.log));
    }

    /// What a fresh owner shows of the model's tree.
    fn afresh(&self) -> (Vec<Seen>, SceneSummary) {
        let mut owner = owner();
        let mut scene = SceneHost::new();
        let spec = self.model.spec(0, &self.labels);
        let (root, _) = tree::mount(&mut owner, spec);
        owner.set_root_id(Some(root));
        let _ = scene.run_frame(&mut owner).expect("a fresh owner's frame");
        (seen(&scene, &owner), SceneSummary::read(&scene, &owner))
    }
}

fn owner() -> PipelineOwner {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 50.0))));
    owner
}

/// A rect of the frame as it shows: what the clips around it leave of it, and how opaque the
/// groups around it are together.
type Seen = (Rect<f64>, f64);

/// What a layer around a drawing does to the pixels it shows.
#[derive(Clone, Copy)]
enum Around {
    /// Shows what is inside this rect.
    Clip(Rect<f64>),
    /// Spreads what there is by this much on each side.
    Halo(f64),
    /// Shows every pixel there is room for once anything is drawn.
    Smear,
}

/// What shows of `drawn` through `around`, outermost first.
fn shown_of(drawn: Rect<f64>, around: &[Around]) -> Option<Rect<f64>> {
    around.iter().rev().try_fold(drawn, |drawn, around| {
        if drawn.is_empty() {
            return None;
        }
        match *around {
            Around::Clip(clip) => drawn.intersect(&clip),
            Around::Halo(reach) => Some(drawn.expand(reach)),
            Around::Smear => Some(EVERYTHING),
        }
    })
}

/// Every rect of `scene`'s frame of which anything shows, in paint order: a rect drawn, or what a
/// tint or a group that erases writes.
fn seen(scene: &SceneHost, owner: &PipelineOwner) -> Vec<Seen> {
    let mut out = Vec::new();
    let Some(layers) = scene.frame_tree(owner) else {
        return out;
    };
    let mut stack = vec![(layers.root(), Matrix4::IDENTITY, Vec::<Around>::new(), 1.0)];
    while let Some((id, at, mut around, alpha)) = stack.pop() {
        let layer = layers.get(id).expect("a layer of the tree").layer();
        let mut faded = alpha;
        let offset = layer.local_translation();
        let mut below = at * Matrix4::translation(offset.dx, offset.dy, 0.0);
        let mut show = |drawn: Rect<f64>, around: &[Around]| {
            let left = shown_of(drawn, around).filter(|left| !left.is_empty());
            out.extend(left.map(|left| (left, alpha)));
        };
        match layer {
            Layer::Picture(picture) => {
                for command in picture.picture() {
                    if let DrawOp::Rect { rect, .. } = command.op {
                        show((at * *command.transform).transform_rect(rect), &around);
                    }
                }
            }
            Layer::ClipRect(layer) => {
                around.push(Around::Clip(at.transform_rect(&layer.clip_rect())));
            }
            Layer::ImageFilter(layer) => match layer.filter() {
                ImageFilter::Blur {
                    sigma_x,
                    sigma_y,
                    tile_mode: TileMode::Decal,
                } => {
                    // The scales are even, so the kernel is.
                    let kernel = ImageFilter::device_sigma([*sigma_x, *sigma_y], &at);
                    around.push(Around::Halo(BlurAxis::of(kernel.lengths()[0]).reach()));
                }
                ImageFilter::Blur { .. } => around.push(Around::Smear),
                other => panic!("the tree holds blurs alone: {other:?}"),
            },
            Layer::ColorFilter(layer) if layer.color_filter().modifies_transparent_black() => {
                show(EVERYTHING, &around);
            }
            Layer::Opacity(layer) => {
                if layer.composite().reaches_past_its_content() {
                    show(EVERYTHING, &around);
                }
                faded *= layer.alpha();
            }
            Layer::Transform(layer) => below = at * layer.transform().flattened(),
            _ => {}
        }
        let children = layers.children(id).expect("a live id has a child list");
        stack.extend(
            children
                .iter()
                .rev()
                .map(|&child| (child, below, around.clone(), faded)),
        );
    }
    out
}

/// A scene, as far as a retained one that owes no frame and a fresh one have to agree.
#[derive(Debug, PartialEq)]
struct SceneSummary {
    layers: Vec<(usize, String)>,
    rects: Vec<(Rect<f64>, Color)>,
    scene_nodes: usize,
    records: usize,
}

impl SceneSummary {
    fn read(scene: &SceneHost, owner: &PipelineOwner) -> Self {
        Self {
            layers: scene
                .frame_tree(owner)
                .map_or_else(Vec::new, |layers| fingerprint(&layers)),
            rects: DrawList::of_scene(Some(scene.version()), |_| true).rects(),
            scene_nodes: scene.version().len(),
            records: owner.boundary_record_count(),
        }
    }
}

/// Every retained frame of every random run shows what a fresh owner's does, and once it owes no
/// frame its scene is the fresh one's: a boundary whose own change hid it is left out by the next
/// frame, which it asks for (ADR-0490 §7).
#[test]
fn a_retained_scene_is_a_fresh_one_after_random_edits() {
    let labels: Vec<&'static str> = (0..400)
        .map(|item| &*Box::leak(format!("item {item}").into_boxed_str()))
        .collect();
    let (mut hidden, mut boundaries) = (0, 0);
    let goals = Goals::new();
    let in_place = goals.must_times(200, "a part was painted in place");
    let taken_over = goals.must_times(50, "a walk took over a part painted for it");
    let left = goals.must("a part was taken over with a change in it that its paint did not reach");
    let apart = goals.must("one boundary was patched in the frame another took its parts over");
    for seed in 0..APART.end {
        let mut retained = Retained::mount(seed, labels.clone());
        for frame in 0..FRAMES {
            let (fresh_seen, fresh) = retained.afresh();
            let after = format!("seed {seed}, frame {frame}, after{}", retained.log);
            let before = retained.owner.probes();
            retained.frame();
            let done = retained.owner.probes().since(before);
            in_place.reach_if(done.parts_painted_in_place > 0);
            taken_over.reach_if(done.parts_taken_over > 0);
            left.reach_if(done.parts_taken_over_with_a_change_left > 0);
            apart.reach_if(done.parts_taken_over > 0 && done.parts_painted_in_place > 0);
            // Of a boundary that a bound says is hidden, the frame before it is left out shows the
            // ink outside the bound.
            if !retained.model.careless {
                assert_eq!(
                    seen(&retained.scene, &retained.owner),
                    fresh_seen,
                    "{after}: the frame shows what no fresh one does of {:#?}",
                    retained.model.items,
                );
            }
            let mut owed = 0;
            while retained.owner.has_dirty_nodes() {
                retained.frame();
                owed += 1;
                assert!(owed < 4, "{after}: every frame owes another");
            }
            let scene_summary = SceneSummary::read(&retained.scene, &retained.owner);
            assert_eq!(
                scene_summary, fresh,
                "{after}: the retained scene is not a fresh one of {:#?}",
                retained.model.items,
            );
            let mounted = retained
                .model
                .under(0)
                .iter()
                .filter(|&&item| matches!(retained.model.items[item].kind, Kind::Boundary))
                .count();
            boundaries += mounted;
            hidden += mounted - scene_summary.records;
            for _ in 0..=retained.model.rng.next(3) {
                retained.edit();
            }
            retained.log.push_str(" frame;");
        }
    }
    assert!(
        hidden > 200 && boundaries > 2 * hidden,
        "the runs both show boundaries and hide them: {hidden} of {boundaries} hidden"
    );
}

//! Random widget trees under random edits. After each frame the window holds what a window that
//! never saw the edits holds: every seam of its frame, from the views built to the commands drawn,
//! is that of a fresh mount of the same tree (ADR-0406).
//!
//! An edit writes a signal, so a frame rebuilds the items it names and nothing else: a color, a
//! size, an item put in, taken out, moved or wrapped, an inherited value over a whole subtree, a
//! kind of widget replaced by another. What an edit fails to mark, a child list matched to the
//! wrong elements, or a render object left where its item was, shows as a seam the two windows
//! differ in.
//!
//! The state of an item is held to its own rule, which no comparison of frames shows: it is kept
//! while the item stands under the same parents, or goes anywhere by a global key, and is made
//! anew otherwise.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::testing::goals::{Goal, Goals};
use flui_foundation::{TextDirection, ValueKey};
use flui_painting::AlignmentDirectional;
use flui_painting::styling::Color;
use flui_painting::typography::TextStyle;
use flui_testing::frame::Seam;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey};
use flui_widgets::{
    Align, ClipRect, ColoredBox, Column, DefaultTextStyle, Directionality, ExcludeSemantics,
    LayoutBuilder, Offstage, Opacity, Padding, Positioned, RepaintBoundary, Row, Semantics,
    SizedBox, Stack, Text, Transform, Wrap,
};

const SEEDS: u64 = 60;
const FRAMES: usize = 10;
/// The item every tree hangs from, a column no edit removes.
const ROOT: usize = 0;

/// What an item shows, with the choices an edit makes anew.
#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Block {
        width: u8,
        height: u8,
        color: u8,
    },
    Words {
        text: u8,
    },
    Padded {
        by: u8,
    },
    Bounded,
    Faded {
        step: u8,
    },
    Shifted {
        by: u8,
    },
    Clipped,
    Sized {
        width: u8,
    },
    Aligned {
        end: bool,
    },
    Hidden {
        hidden: bool,
    },
    Labelled {
        label: u8,
    },
    Muted {
        muted: bool,
    },
    /// The size of the text under it, an inherited value.
    Lettered {
        size: u8,
    },
    /// The direction of what is under it, an inherited value.
    Directed {
        rtl: bool,
    },
    /// Pads its child by whether it has more room than this, asked at layout.
    Adaptive {
        above: u8,
    },
    Row {
        gap: u8,
    },
    Column {
        gap: u8,
    },
    Stack {
        pinned: bool,
    },
    Wrap {
        gap: u8,
    },
}

impl Kind {
    /// Any kind that takes `children`.
    fn any(rng: &mut Rng, children: Children) -> Self {
        let step = rng.below(4) as u8;
        let flag = rng.below(2) == 0;
        match children {
            Children::None => match rng.below(2) {
                0 => Self::Block {
                    width: step,
                    height: rng.below(4) as u8,
                    color: rng.below(4) as u8,
                },
                _ => Self::Words { text: step },
            },
            Children::One => match rng.below(13) {
                0 => Self::Padded { by: step },
                1 => Self::Bounded,
                2 => Self::Faded { step },
                3 => Self::Shifted { by: step },
                4 => Self::Clipped,
                5 => Self::Sized { width: step },
                6 => Self::Aligned { end: flag },
                7 => Self::Hidden { hidden: flag },
                8 => Self::Labelled { label: step },
                9 => Self::Muted { muted: flag },
                10 => Self::Lettered { size: step },
                11 => Self::Directed { rtl: flag },
                _ => Self::Adaptive { above: step },
            },
            Children::Any => match rng.below(4) {
                0 => Self::Row { gap: step },
                1 => Self::Column { gap: step },
                2 => Self::Stack { pinned: flag },
                _ => Self::Wrap { gap: step },
            },
        }
    }

    const fn takes(&self) -> Children {
        match self {
            Self::Block { .. } | Self::Words { .. } => Children::None,
            Self::Row { .. } | Self::Column { .. } | Self::Stack { .. } | Self::Wrap { .. } => {
                Children::Any
            }
            _ => Children::One,
        }
    }

    /// The widget over `children`.
    fn over(&self, mut children: Vec<BoxedView>) -> BoxedView {
        let px = |step: u8| f64::from(step) * 7.0;
        if self.takes() == Children::Any {
            return match *self {
                Self::Row { gap } => Row::new(children).spacing(px(gap)).boxed(),
                Self::Column { gap } => Column::new(children).spacing(px(gap)).boxed(),
                Self::Stack { pinned } => Stack::new(
                    children
                        .into_iter()
                        .enumerate()
                        .map(|(index, child)| {
                            let at = Positioned::new(child);
                            let at = if pinned && index > 0 {
                                at.left(5.0 * index as f64).top(3.0)
                            } else {
                                at
                            };
                            at.boxed()
                        })
                        .collect::<Vec<_>>(),
                )
                .boxed(),
                Self::Wrap { gap } => Wrap::new(children).spacing(px(gap)).boxed(),
                _ => unreachable!("BUG: every kind of many children is above"),
            };
        }
        let child = move || children.pop().expect("BUG: a kind of one child has one");
        self.over_one(child)
    }

    /// [`Self::over`] of a kind that takes at most one child.
    fn over_one(&self, mut child: impl FnMut() -> BoxedView) -> BoxedView {
        let px = |step: u8| f64::from(step) * 7.0;
        match *self {
            Self::Block {
                width,
                height,
                color,
            } => SizedBox::new(10.0 + px(width), 10.0 + px(height))
                .child(ColoredBox::new(Color::rgb(color * 60, 90, 200)))
                .boxed(),
            Self::Words { text } => {
                Text::new(["", "a", "two words", "a longer line of text"][usize::from(text)])
                    .boxed()
            }
            Self::Padded { by } => Padding::all(px(by)).child(child()).boxed(),
            Self::Bounded => RepaintBoundary::new().child(child()).boxed(),
            Self::Faded { step } => Opacity::new(f64::from(step) / 3.0).child(child()).boxed(),
            Self::Shifted { by } => Transform::translate(px(by), 2.0).child(child()).boxed(),
            Self::Clipped => ClipRect::new().child(child()).boxed(),
            Self::Sized { width } => SizedBox::width(30.0 + px(width)).child(child()).boxed(),
            Self::Aligned { end } => Align::new(if end {
                AlignmentDirectional::CENTER_END
            } else {
                AlignmentDirectional::CENTER_START
            })
            .child(child())
            .boxed(),
            Self::Hidden { hidden } => Offstage::new().offstage(hidden).child(child()).boxed(),
            Self::Labelled { label } => Semantics::new()
                .container(true)
                .label(format!("label {label}"))
                .child(child())
                .boxed(),
            Self::Muted { muted } => ExcludeSemantics::new()
                .excluding(muted)
                .child(child())
                .boxed(),
            Self::Lettered { size } => {
                DefaultTextStyle::new(TextStyle::new().with_font_size(10.0 + px(size)), child())
                    .boxed()
            }
            Self::Directed { rtl } => Directionality::new(
                if rtl {
                    TextDirection::Rtl
                } else {
                    TextDirection::Ltr
                },
                child(),
            )
            .boxed(),
            Self::Adaptive { above } => {
                let child = child();
                LayoutBuilder::new(move |_ctx, constraints| {
                    let roomy = constraints.max_width > 60.0 * f64::from(above);
                    Padding::all(if roomy { 6.0 } else { 1.0 }).child(child.clone())
                })
                .boxed()
            }
            _ => unreachable!("BUG: a kind of many children is not one of one"),
        }
    }
}

/// How many children a kind takes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Children {
    None,
    One,
    Any,
}

/// A generator of numbers one seed fixes (SplitMix64).
struct Rng(u64);

impl Rng {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) % bound as u64) as usize
    }
}

/// An item of the tree as the edits left it.
#[derive(Clone, Debug, PartialEq)]
struct Item {
    kind: Kind,
    children: Vec<Rc<Named>>,
}

/// How an item is told from the others.
#[derive(Debug, PartialEq)]
struct Named {
    id: usize,
    /// It carries a global key: its state goes with it to another parent.
    carried: bool,
}

/// What one window holds of the items: the signal each is read from, and the life of its state.
#[derive(Default)]
struct World {
    items: RefCell<BTreeMap<usize, Seat>>,
}

struct Seat {
    shown: SharedSignal<Item>,
    key: GlobalKey<ShownState>,
    lives: Rc<Lives>,
}

/// How many states of an item were made and how many of them stand.
#[derive(Debug, Default)]
struct Lives {
    made: Cell<u32>,
    standing: Cell<u32>,
}

impl World {
    /// The view of `item`.
    fn view(self: &Rc<Self>, item: &Named) -> BoxedView {
        let world = Rc::clone(self);
        if item.carried {
            let key = self.items.borrow()[&item.id].key.clone();
            let id = item.id;
            Carried { key, id, world }.boxed()
        } else {
            let key = ValueKey::new(item.id);
            Placed { key, world }.boxed()
        }
    }

    fn state(self: &Rc<Self>, id: usize, ctx: &dyn LifecycleContext) -> ShownState {
        let items = self.items.borrow();
        let seat = &items[&id];
        let lives = Rc::clone(&seat.lives);
        lives.made.set(lives.made.get() + 1);
        lives.standing.set(lives.standing.get() + 1);
        ShownState {
            shown: seat.shown.bind(ctx),
            world: Rc::clone(self),
            lives,
        }
    }
}

/// An item told from its siblings by its number.
#[derive(Clone, StatefulView)]
struct Placed {
    #[view(key)]
    key: ValueKey<usize>,
    world: Rc<World>,
}

/// An item told from every other of its window.
#[derive(Clone, StatefulView)]
struct Carried {
    #[view(key)]
    key: GlobalKey<ShownState>,
    id: usize,
    world: Rc<World>,
}

struct ShownState {
    shown: Signal<Item>,
    world: Rc<World>,
    lives: Rc<Lives>,
}

impl Drop for ShownState {
    fn drop(&mut self) {
        self.lives.standing.set(self.lives.standing.get() - 1);
    }
}

impl ShownState {
    fn show(&self, ctx: &dyn BuildContext) -> BoxedView {
        let item = self.shown.get(ctx);
        let children = item
            .children
            .iter()
            .map(|child| self.world.view(child))
            .collect();
        item.kind.over(children)
    }
}

impl StatefulView for Placed {
    type State = ShownState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> ShownState {
        self.world.state(*self.key.value(), ctx)
    }
}

impl ViewState<Placed> for ShownState {
    fn build(&self, _view: &Placed, ctx: &dyn BuildContext) -> impl IntoView {
        self.show(ctx)
    }
}

impl StatefulView for Carried {
    type State = ShownState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> ShownState {
        self.world.state(self.id, ctx)
    }
}

impl ViewState<Carried> for ShownState {
    fn build(&self, _view: &Carried, ctx: &dyn BuildContext) -> impl IntoView {
        self.show(ctx)
    }
}

/// The tree as the edits left it, which both windows show.
struct Model {
    /// By number; one out of the tree keeps its place here.
    items: Vec<Item>,
    /// What each parent holds of an item, one name an item.
    names: Vec<Rc<Named>>,
    rng: Rng,
    /// The items edited since the last frame.
    edited: Vec<usize>,
    /// What was done, for a failure to print.
    log: String,
}

/// Where the state of an item stands: it is kept while this is unchanged.
type Place = String;

impl Model {
    fn new(seed: u64) -> Self {
        let mut model = Self {
            items: Vec::new(),
            names: Vec::new(),
            rng: Rng(seed),
            edited: Vec::new(),
            log: String::new(),
        };
        let _root = model.push(Kind::Column { gap: 0 }, false);
        for _ in 0..3 {
            let child = model.subtree(3);
            model.attach(ROOT, child, usize::MAX);
        }
        model
    }

    fn push(&mut self, kind: Kind, carried: bool) -> usize {
        let id = self.items.len();
        self.items.push(Item {
            kind,
            children: Vec::new(),
        });
        self.names.push(Rc::new(Named { id, carried }));
        id
    }

    /// A new subtree at most `depth` levels above its leaves, attached to nothing.
    fn subtree(&mut self, depth: usize) -> usize {
        let children = match if depth == 0 { 0 } else { self.rng.below(6) } {
            0 | 1 => Children::None,
            2..=4 => Children::One,
            _ => Children::Any,
        };
        let kind = Kind::any(&mut self.rng, children);
        let carried = self.rng.below(3) == 0;
        let count = match children {
            Children::None => 0,
            Children::One => 1,
            Children::Any => 1 + self.rng.below(3),
        };
        let item = self.push(kind, carried);
        for _ in 0..count {
            let child = self.subtree(depth - 1);
            self.attach(item, child, usize::MAX);
        }
        item
    }

    fn attach(&mut self, parent: usize, child: usize, at: usize) {
        let name = Rc::clone(&self.names[child]);
        let children = &mut self.items[parent].children;
        children.insert(at.min(children.len()), name);
        self.edited.push(parent);
    }

    fn position(&self, child: usize) -> Option<(usize, usize)> {
        self.under(ROOT).into_iter().find_map(|parent| {
            let children = &self.items[parent].children;
            let at = children.iter().position(|name| name.id == child)?;
            Some((parent, at))
        })
    }

    /// `item` and everything under it.
    fn under(&self, item: usize) -> Vec<usize> {
        let mut found = vec![item];
        let mut read = 0;
        while let Some(&next) = found.get(read) {
            found.extend(self.items[next].children.iter().map(|name| name.id));
            read += 1;
        }
        found
    }

    /// One item of the tree `is` holds of, if there is any.
    fn pick(&mut self, is: impl Fn(usize, &Item) -> bool) -> Option<usize> {
        let mut found = self.under(ROOT);
        found.retain(|&item| is(item, &self.items[item]));
        (!found.is_empty()).then(|| found[self.rng.below(found.len())])
    }

    fn pick_list(&mut self) -> Option<usize> {
        self.pick(|_, item| item.kind.takes() == Children::Any)
    }

    /// Makes one random edit.
    fn edit(&mut self) {
        let done = match self.rng.below(16) {
            0..=5 => self.change(),
            6 => self.replace(),
            7 | 8 => self.put_in(),
            9 => self.take_out(),
            10..=12 => self.move_away(),
            13 => self.turn_over(),
            14 => self.wrap(),
            _ => self.unwrap(),
        };
        if let Some(done) = done {
            let _written = write!(self.log, " {done};");
        }
    }

    /// Makes the choices of an item's kind anew.
    fn change(&mut self) -> Option<String> {
        let item = self.pick(|_, _| true)?;
        let was = self.items[item].kind.clone();
        let kind = loop {
            let kind = Kind::any(&mut self.rng, was.takes());
            if std::mem::discriminant(&kind) == std::mem::discriminant(&was) {
                break kind;
            }
        };
        self.edited.push(item);
        let done = format!("change {item} to {kind:?}");
        self.items[item].kind = kind;
        Some(done)
    }

    /// Makes an item another kind over the same children.
    fn replace(&mut self) -> Option<String> {
        let item = self.pick(|item, _| item != ROOT)?;
        let kind = Kind::any(&mut self.rng, self.items[item].kind.takes());
        self.edited.push(item);
        let done = format!("replace {item} by {kind:?}");
        self.items[item].kind = kind;
        Some(done)
    }

    /// Puts a new subtree, or one that was taken out, into a list.
    fn put_in(&mut self) -> Option<String> {
        let list = self.pick_list()?;
        let standing = self.under(ROOT);
        if standing.len() > 40 {
            return None;
        }
        let out = (0..self.items.len())
            .filter(|&item| {
                let held = |other: &Item| other.children.iter().any(|name| name.id == item);
                let under = self.under(item);
                !self.items.iter().any(held) && !under.iter().any(|item| standing.contains(item))
            })
            .collect::<Vec<_>>();
        let child = if !out.is_empty() && self.rng.below(2) == 0 {
            out[self.rng.below(out.len())]
        } else {
            self.subtree(2)
        };
        let at = self.rng.below(4);
        self.attach(list, child, at);
        Some(format!("put {child} into {list} at {at}"))
    }

    /// A child of a list, taken out of it, and the list.
    fn detach_any(&mut self) -> Option<(usize, usize)> {
        let list =
            self.pick(|_, item| item.kind.takes() == Children::Any && !item.children.is_empty())?;
        let at = self.rng.below(self.items[list].children.len());
        let child = self.items[list].children.remove(at).id;
        self.edited.push(list);
        Some((child, list))
    }

    fn take_out(&mut self) -> Option<String> {
        let (child, list) = self.detach_any()?;
        Some(format!("take {child} out of {list}"))
    }

    /// Moves a child of a list to another place of it or into another list.
    fn move_away(&mut self) -> Option<String> {
        let (child, from) = self.detach_any()?;
        let to = self.pick_list()?;
        let at = self.rng.below(4);
        self.attach(to, child, at);
        Some(format!("move {child} from {from} to {to} at {at}"))
    }

    fn turn_over(&mut self) -> Option<String> {
        let list = self.pick(|_, item| item.children.len() > 1)?;
        self.items[list].children.reverse();
        self.edited.push(list);
        Some(format!("turn {list} over"))
    }

    /// Puts a new item of one child around an item.
    fn wrap(&mut self) -> Option<String> {
        let inner = self.pick(|item, _| item != ROOT)?;
        let (parent, at) = self.position(inner)?;
        let kind = Kind::any(&mut self.rng, Children::One);
        let done = format!("wrap {inner} by {} {kind:?}", self.items.len());
        let carried = self.rng.below(2) == 0;
        let outer = self.push(kind, carried);
        self.items[parent].children.remove(at);
        self.attach(parent, outer, at);
        self.attach(outer, inner, 0);
        Some(done)
    }

    /// Puts the child of an item of one child in its place.
    fn unwrap(&mut self) -> Option<String> {
        let outer = self.pick(|_, item| item.kind.takes() == Children::One)?;
        let (parent, at) = self.position(outer)?;
        // The item keeps its child: one item of one child is never without, in the tree or out.
        let inner = self.items[outer].children[0].id;
        self.items[outer].children.clear();
        let filler = self.subtree(0);
        self.attach(outer, filler, 0);
        self.items[parent].children.remove(at);
        self.attach(parent, inner, at);
        Some(format!("unwrap {inner} of {outer}"))
    }

    /// Where the state of each item of the tree stands.
    fn places(&self) -> BTreeMap<usize, Place> {
        let mut places = BTreeMap::new();
        self.place(ROOT, String::new(), &mut places);
        places
    }

    fn place(&self, item: usize, under: String, places: &mut BTreeMap<usize, Place>) {
        let name = &self.names[item];
        let place = if name.carried {
            format!("key {item}")
        } else {
            format!("{under}/{item}")
        };
        let Item { kind, children } = &self.items[item];
        for (index, child) in children.iter().enumerate() {
            let slot = match kind {
                // A pinned child is a child of its seat, which the stack knows by its order.
                Kind::Stack { .. } => index,
                _ => 0,
            };
            let under = format!("{place} {:?} {slot}", std::mem::discriminant(kind));
            self.place(child.id, under, places);
        }
        places.insert(item, place);
    }

    /// The parent of each item of the tree.
    fn parents(&self) -> BTreeMap<usize, usize> {
        self.under(ROOT)
            .into_iter()
            .flat_map(|parent| {
                let children = &self.items[parent].children;
                children.iter().map(move |child| (child.id, parent))
            })
            .collect()
    }

    /// A world that has seen no edit.
    fn afresh(&self) -> Rc<World> {
        let world = Rc::new(World::default());
        self.seat(&world);
        world
    }

    /// Gives every item of the tree `world` holds none of a seat of its own.
    fn seat(&self, world: &World) {
        let mut items = world.items.borrow_mut();
        for id in self.under(ROOT) {
            items.entry(id).or_insert_with(|| Seat {
                shown: SharedSignal::new(self.items[id].clone()),
                key: GlobalKey::new(),
                lives: Rc::default(),
            });
        }
    }

    /// Writes what was edited to the signals of `world`.
    fn write(&mut self, world: &World) {
        let edited = std::mem::take(&mut self.edited);
        {
            let items = world.items.borrow();
            for id in edited {
                if let Some(seat) = items.get(&id) {
                    seat.shown.set(self.items[id].clone());
                }
            }
        }
        self.seat(world);
    }
}

/// Prints how a window came to the panic that unwinds.
struct Told<'a> {
    seed: u64,
    model: &'a RefCell<Model>,
}

impl Drop for Told<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let model = self.model.borrow();
            eprintln!("seed {}:{}", self.seed, model.log);
            for id in model.under(ROOT) {
                let Item { kind, children } = &model.items[id];
                let children = children
                    .iter()
                    .map(|name| format!("{}{}", name.id, if name.carried { "*" } else { "" }))
                    .collect::<Vec<_>>();
                eprintln!("  {id} {kind:?} {children:?}");
            }
        }
    }
}

/// What the runs have to come to.
struct Reached {
    kept: Goal,
    carried: Goal,
    remade: Goal,
    left: Goal,
    resized: Goal,
    same: Goal,
}

/// What the state of an item was at a frame: where it stood, and how many the item had had.
type Life = (Place, u32);

/// Holds the states of the items to where they stand: one each, the one the last frame had
/// unless its place is another.
fn check_lives(
    world: &World,
    was: &BTreeMap<usize, Life>,
    places: BTreeMap<usize, Place>,
    reached: &Reached,
) -> BTreeMap<usize, Life> {
    let items = world.items.borrow();
    for (id, seat) in &*items {
        if !places.contains_key(id) {
            reached.left.reach();
            let standing = seat.lives.standing.get();
            assert_eq!(standing, 0, "item {id} left the tree, its state stands");
        }
    }
    places
        .into_iter()
        .map(|(id, place)| {
            let Lives { made, standing } = &*items[&id].lives;
            assert_eq!(standing.get(), 1, "item {id} has one state");
            let expected = match was.get(&id) {
                Some((before, made)) if *before == place => {
                    reached.kept.reach();
                    *made
                }
                Some((_, made)) => {
                    reached.remade.reach();
                    made + 1
                }
                None => 1,
            };
            assert_eq!(made.get(), expected, "states made for item {id} at {place}");
            (id, (place, expected))
        })
        .collect()
}

fn check(seed: u64, reached: &Reached) {
    let model = RefCell::new(Model::new(seed));
    let _told = Told {
        seed,
        model: &model,
    };
    let root = Named {
        id: ROOT,
        carried: false,
    };
    let mut size = (300, 200);
    let world = model.borrow().afresh();
    let mut kept = Tester::mount_in(world.view(&root), window(size));
    let places = model.borrow().places();
    let mut lives = check_lives(&world, &BTreeMap::new(), places, reached);
    let mut parents = model.borrow().parents();
    for frame in 0..FRAMES {
        let mut edited = model.borrow_mut();
        let _written = write!(edited.log, "\n frame {frame}:");
        for _ in 0..=edited.rng.below(3) {
            edited.edit();
        }
        edited.write(&world);
        let resize = edited.rng.below(8) == 0;
        if resize {
            size = (
                200 + 50 * edited.rng.below(4) as u32,
                100 + 50 * edited.rng.below(4) as u32,
            );
            let _written = write!(edited.log, " resize to {size:?};");
            reached.resized.reach();
        }
        drop(edited);
        if resize {
            kept.resize(size.0, size.1, NonZeroU32::MIN);
        } else {
            kept.pump();
        }

        let model = model.borrow();
        lives = check_lives(&world, &lives, model.places(), reached);
        world
            .items
            .borrow_mut()
            .retain(|id, _| lives.contains_key(id));
        let now = model.parents();
        reached.carried.reach_if(now.iter().any(|(id, parent)| {
            model.names[*id].carried && parents.get(id).is_some_and(|was| was != parent)
        }));
        parents = now;

        let mut fresh = Tester::mount_in(model.afresh().view(&root), window(size));
        let (ours, theirs) = (kept.frame().capture(), fresh.frame().capture());
        fresh.finish_unchecked("the kept window's end is the one checked");
        let parted = ours.divergence(&theirs).expect("windows of one size");
        assert!(
            parted.blamed.is_empty() && parted.absent.is_empty(),
            "the window under edits is not the fresh one\n{parted:#?}"
        );
        reached.same.reach_if(ours.record(Seam::Scene).is_some());
    }
    // Asked at the end alone: it rebuilds the whole tree, which would mend what an edit missed.
    drop(kept.recompute());
    kept.finish_unchecked("a random tree is not held to the rules of accessibility");
}

#[test]
fn a_tree_under_edits_shows_what_a_fresh_mount_of_it_does() {
    let goals = Goals::new();
    let reached = Reached {
        kept: goals.must_times(1000, "an item kept its state"),
        carried: goals.must_times(20, "an item went to another parent by its key"),
        remade: goals.must_times(20, "an item lost its state with its place"),
        left: goals.must_times(20, "an item left the tree"),
        resized: goals.must_times(20, "the window was resized"),
        same: goals.must_times(200, "a drawn frame was the fresh one's"),
    };
    let seeds = match std::env::var("RT") {
        Ok(range) => {
            let (from, to) = range.split_once("..").unwrap();
            from.parse().unwrap()..to.parse().unwrap()
        }
        Err(_) => 0..SEEDS,
    };
    for seed in seeds {
        check(seed, &reached);
    }
}

fn window((width, height): (u32, u32)) -> TestWindow {
    TestWindow::new(WindowSpec::new(width, height))
}

#[test]
fn zz_debug() {
    let mut model = Model {
        items: Vec::new(),
        names: Vec::new(),
        rng: Rng(0),
        edited: Vec::new(),
        log: String::new(),
    };
    let root = model.push(Kind::Column { gap: 0 }, false);
    let waits = model.push(Kind::Bounded, true);
    let row = model.push(Kind::Row { gap: 0 }, false);
    let carried = model.push(Kind::Row { gap: 0 }, true);
    let inner = model.push(Kind::Words { text: 1 }, true);
    let other = model.push(Kind::Words { text: 2 }, false);
    model.attach(root, waits, 9);
    model.attach(waits, row, 9);
    model.attach(row, carried, 9);
    model.attach(carried, other, 9);
    model.attach(carried, inner, 9);
    let world = model.afresh();
    let name = Named { id: 0, carried: false };
    let mut t = Tester::mount_in(world.view(&name), window((300, 200)));
    let lives = check_places(&world);
    eprintln!("{lives:?}");
    tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).init();
    model.items[root].children = vec![model.names[row].clone()];
    model.items[carried].children.pop();
    model.attach(row, inner, 9);
    model.edited = vec![root, row, carried];
    model.write(&world);
    t.pump();
    eprintln!("{:?}", check_places(&world));
    eprintln!("{}", t.frame().capture().record(Seam::Build).unwrap());
}

fn check_places(world: &World) -> Vec<(usize, u32, u32)> {
    let items = world.items.borrow();
    items.iter().map(|(id, s)| (*id, s.lives.made.get(), s.lives.standing.get())).collect()
}

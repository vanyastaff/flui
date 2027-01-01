//! `WatchedLeaders`: a new version names each watched leader it draws elsewhere, and none that
//! stands under nothing it changed.

use std::collections::BTreeMap;
use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::testing::goals::Goals;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_layer::{
    BoundaryContent, ClipRectLayer, EffectLayer, Entry, FollowerLayer, LayerLink, LeaderLayer,
    LeaderPlacement, Placement, SceneNodeId, SceneOp, SceneOwner, SceneVersion, SurfaceKey,
    TransformLayer, WatchedLeaders,
};
use flui_painting::paint::Clip;

const SURFACE: SurfaceKey = SurfaceKey::new((800, 600), flui_foundation::SurfaceGeneration::ZERO);

const LEADER: Size<f64> = Size::new(10.0, 10.0);

/// What a node's content holds: what each of its branches ends in, under its effects.
#[derive(Clone)]
struct Branch {
    over: Vec<EffectLayer>,
    end: End,
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    /// The child, by its place among the nodes ever made.
    Slot(usize),
    Leader(LayerLink),
}

impl Branch {
    /// The effects it pushes, outermost first.
    fn effects(&self) -> impl Iterator<Item = EffectLayer> + '_ {
        let leader = match self.end {
            End::Slot(_) => None,
            End::Leader(link) => Some(LeaderLayer::new(link, LEADER).into()),
        };
        self.over.iter().cloned().chain(leader)
    }
}

fn slot(child: usize) -> Branch {
    Branch {
        over: Vec::new(),
        end: End::Slot(child),
    }
}

fn leader(link: LayerLink) -> Branch {
    Branch {
        over: Vec::new(),
        end: End::Leader(link),
    }
}

fn shift(x: f64, y: f64) -> EffectLayer {
    EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(x, y, 0.0)))
}

/// A scene kept as the branches of its nodes, the root first, beside what watches its leaders.
struct Watched {
    owner: SceneOwner,
    /// Every node ever made; the patch it enters by mints its id.
    ids: Vec<Option<SceneNodeId>>,
    contents: BTreeMap<usize, Vec<Branch>>,
    /// The patch to apply next.
    changes: Vec<Change>,
    leaders: WatchedLeaders,
    read: SceneVersion,
}

enum Change {
    /// The node is painted as its branches are when the patch is applied.
    Publish(usize),
    /// The effects over its branches are what they are when the patch is applied: painted again
    /// where its branches are others.
    Effects(usize),
    /// The node is published with the very content it has.
    Repeat(usize),
    Place(usize, f64, f64),
    Retire(usize),
}

impl Watched {
    /// The scene of `contents`, which name each other by their place, read once.
    fn scene(contents: Vec<Vec<Branch>>) -> Self {
        let owner = SceneOwner::new();
        let mut scene = Self {
            ids: vec![Some(owner.current().root())],
            read: owner.current().clone(),
            owner,
            changes: (0..contents.len()).map(Change::Publish).collect(),
            contents: BTreeMap::new(),
            leaders: WatchedLeaders::default(),
        };
        scene.ids.resize(contents.len(), None);
        scene.contents = contents.into_iter().enumerate().collect();
        scene.moved();
        scene
    }

    /// Watches each leader the contents publish, and reads where they stand.
    fn watching(contents: Vec<Vec<Branch>>) -> Self {
        let mut scene = Self::scene(contents);
        for branch in scene.contents.values().flatten() {
            if let End::Leader(link) = branch.end {
                scene.leaders.watch(link);
            }
        }
        scene.moved();
        scene
    }

    /// Gives `node` other branches in the next patch.
    fn paint(&mut self, node: usize, branches: Vec<Branch>) {
        self.contents.insert(node, branches);
        self.changes.push(Change::Publish(node));
    }

    fn place(&mut self, node: usize, x: f64, y: f64) {
        self.changes.push(Change::Place(node, x, y));
    }

    /// Applies the patch and answers the leaders it names, sorted.
    fn moved(&mut self) -> Vec<u64> {
        let mut writer = self.owner.writer();
        let ids: Vec<SceneNodeId> = (self.ids.iter_mut())
            .map(|id| *id.get_or_insert_with(|| writer.mint_node()))
            .collect();
        for change in self.changes.drain(..) {
            let op = match change {
                Change::Publish(node) => SceneOp::Publish {
                    node: ids[node],
                    content: content(&self.contents[&node], &ids),
                },
                Change::Effects(node) => {
                    let fresh = content(&self.contents[&node], &ids);
                    let held = (self
                        .read
                        .node(ids[node])
                        .map(|node| Arc::clone(node.content())))
                    .filter(|held| same_stream(held, &fresh));
                    let layers = self.contents[&node].iter().flat_map(Branch::effects);
                    let content = held.map_or(fresh, |held| {
                        let entries = held.effect_layers().map(|(entry, _)| entry);
                        (writer.with_effects(&held, entries.zip(layers)))
                            .expect("each is an effect")
                    });
                    SceneOp::Publish {
                        node: ids[node],
                        content,
                    }
                }
                Change::Repeat(node) => SceneOp::Publish {
                    node: ids[node],
                    content: {
                        let node = self.read.node(ids[node]).expect("it is in the scene");
                        Arc::clone(node.content())
                    },
                },
                Change::Place(node, x, y) => SceneOp::Place {
                    node: ids[node],
                    placement: Placement::try_new(Offset::new(x, y)).expect("a finite placement"),
                },
                Change::Retire(node) => SceneOp::Retire { node: ids[node] },
            };
            writer.push(op);
        }
        self.owner.apply(SURFACE).expect("the patch applies");
        let after = self.owner.current().clone();
        let moved = self.leaders.moved(Some(&self.read), &after);
        let mut moved: Vec<u64> = moved.map(|link| link.id()).collect();
        self.read = after;
        moved.sort_unstable();
        moved
    }
}

fn content(branches: &[Branch], ids: &[SceneNodeId]) -> Arc<BoundaryContent> {
    let mut content = BoundaryContent::builder();
    for (at, branch) in (1..).zip(branches) {
        for effect in &branch.over {
            content.push_effect(effect.clone(), RenderId::new(at), 0);
        }
        match branch.end {
            End::Slot(child) => {
                content.slot(ids[child]);
            }
            End::Leader(link) => {
                content.push_effect(LeaderLayer::new(link, LEADER), RenderId::new(at), 1);
                content.pop_effect();
            }
        }
        for _ in &branch.over {
            content.pop_effect();
        }
    }
    Arc::new(content.finish())
}

/// Whether `a` and `b` have the same entries, their layers aside.
fn same_stream(a: &BoundaryContent, b: &BoundaryContent) -> bool {
    let shape = |entry: &Entry| {
        let slot = match entry {
            Entry::Slot { node, .. } => Some(*node),
            _ => None,
        };
        (entry.parent(), slot)
    };
    a.entries()
        .iter()
        .map(shape)
        .eq(b.entries().iter().map(shape))
}

type Reading = (
    Option<Size<f64>>,
    Option<Point<f64>>,
    Option<LeaderPlacement>,
);

fn reading(version: &SceneVersion, link: LayerLink) -> Reading {
    (
        version.leader(link).map(flui_layer::LeaderLayer::size),
        version.leader_origin(link),
        version.leader_placement(link),
    )
}

/// Two hundred rows of a list, each a boundary with a leader, beside a spinner: a patch names
/// the leaders under what it changed.
#[test]
fn a_patch_names_the_leaders_under_what_it_changed() {
    const ROWS: usize = 200;
    let links: Vec<LayerLink> = (0..ROWS).map(|_| LayerLink::new()).collect();
    let (list, spinner, first) = (1, 2, 3);
    let slots = |rows: std::ops::Range<usize>| rows.map(|row| slot(first + row)).collect();
    let mut contents = vec![vec![slot(list), slot(spinner)], slots(0..ROWS), Vec::new()];
    contents.extend(links.iter().map(|&link| vec![leader(link)]));
    let mut scene = Watched::watching(contents);
    let all: Vec<u64> = links.iter().map(LayerLink::id).collect();

    for turn in 1..4 {
        let turned = Branch {
            over: vec![shift(f64::from(turn), 0.0)],
            end: End::Leader(LayerLink::new()),
        };
        scene.paint(spinner, vec![turned]);
        assert_eq!(scene.moved(), [0_u64; 0], "the spinner turned");
    }
    scene.place(first + 7, 0.0, 5.0);
    assert_eq!(scene.moved(), [all[7]], "one row moved");
    scene.changes.push(Change::Publish(first + 9));
    assert_eq!(scene.moved(), [0_u64; 0], "one row was painted again");
    scene.place(list, 0.0, -20.0);
    assert_eq!(scene.moved(), all, "the list scrolled");
    scene.changes.push(Change::Repeat(list));
    assert_eq!(scene.moved(), [0_u64; 0], "the list is what it was");

    // The last ten rows leave the list for the spinner's boundary, the first leaves the scene.
    scene.paint(list, slots(1..ROWS - 10));
    scene.paint(spinner, slots(ROWS - 10..ROWS));
    scene.changes.push(Change::Retire(first));
    let mut left = vec![all[0]];
    left.extend(&all[ROWS - 10..]);
    assert_eq!(
        scene.moved(),
        left,
        "the others stand in the list as before"
    );
    scene.place(spinner, 3.0, 0.0);
    assert_eq!(scene.moved(), all[ROWS - 10..], "their new parent moved");
    scene.place(list, 0.0, -40.0);
    assert_eq!(scene.moved(), all[1..ROWS - 10], "their old one moved");
}

/// Rows and a spinner in one boundary: a patch names the leaders under the effects it changed,
/// whether it updates those effects or paints the boundary again.
#[test]
fn a_patch_names_the_leaders_under_the_effects_it_changed() {
    let links: Vec<LayerLink> = (0..20).map(|_| LayerLink::new()).collect();
    let all: Vec<u64> = links.iter().map(LayerLink::id).collect();
    let row = |at: usize, y: f64| Branch {
        over: vec![shift(0.0, y)],
        ..leader(links[at])
    };
    let spinner = LayerLink::new();
    let turned = |x: f64| Branch {
        over: vec![shift(x, 0.0)],
        ..leader(spinner)
    };
    let mut branches = vec![turned(0.0)];
    branches.extend((0..18).map(|at| row(at, 0.0)));
    // The last two rows stand in a boundary of their own.
    branches.push(Branch {
        over: vec![shift(0.0, 0.0)],
        ..slot(1)
    });
    let own = vec![leader(links[18]), leader(links[19])];
    let mut scene = Watched::watching(vec![branches.clone(), own]);
    scene.leaders.unwatch(spinner);

    for patch in [Change::Effects as fn(usize) -> Change, Change::Publish] {
        let mut change = |scene: &mut Watched, changed: Vec<(usize, Branch)>| {
            for (at, branch) in changed {
                branches[at] = branch;
            }
            scene.contents.insert(0, branches.clone());
            scene.changes.push(patch(0));
            scene.moved()
        };
        let y = scene.read.leader_origin(links[7]).expect("it is shown").y + 5.0;
        assert_eq!(
            change(&mut scene, vec![(0, turned(y))]),
            [0_u64; 0],
            "the spinner"
        );
        assert_eq!(
            change(&mut scene, vec![(8, row(7, y))]),
            [all[7]],
            "one row"
        );
        // Far enough apart to stand in two blocks of layers.
        let two = vec![(1, row(0, y)), (17, row(16, y))];
        assert_eq!(change(&mut scene, two), [all[0], all[16]], "two rows");
        let moved = Branch {
            over: vec![shift(0.0, y)],
            ..slot(1)
        };
        assert_eq!(
            change(&mut scene, vec![(19, moved)]),
            all[18..],
            "a boundary of two"
        );
    }

    // The spinner goes, and each row is one entry or two before where it was.
    branches.remove(0);
    scene.paint(0, branches.clone());
    assert_eq!(scene.moved(), [0_u64; 0], "each stands where it did");
    branches[9] = row(9, 40.0);
    scene.contents.insert(0, branches.clone());
    scene.changes.push(Change::Effects(0));
    assert_eq!(scene.moved(), [all[9]], "found by its new entry");
    scene.leaders.unwatch(links[9]);
    let last = branches.len() - 1;
    branches[last].over = vec![shift(0.0, 50.0)];
    scene.contents.insert(0, branches);
    scene.changes.push(Change::Effects(0));
    assert_eq!(
        scene.moved(),
        all[18..],
        "the slot is found by its new entry"
    );
}

/// The last watched leader under a node takes out what was kept of the nodes over it, wherever
/// their parents' contents have come to hold them since: all the heap a scene that did not
/// change gives back.
#[test]
fn a_leader_let_go_leaves_nothing_of_the_nodes_over_it() {
    assert!(CountingAllocator::is_installed());
    let link = LayerLink::new();
    let kept = |shifted: bool| {
        let under = |over: Vec<Branch>, child| over.into_iter().chain([slot(child)]).collect();
        let beside = || vec![leader(LayerLink::new())];
        let mut scene = Watched::scene(vec![
            under(beside(), 1),
            under(beside(), 2),
            vec![leader(link)],
        ]);
        scene.leaders.watch(link);
        assert_eq!(scene.moved(), [link.id()]);
        if shifted {
            scene.paint(0, vec![slot(1)]);
            scene.paint(1, vec![slot(2)]);
            assert_eq!(scene.moved(), [0_u64; 0], "it stands where it did");
        }
        scene.leaders.unwatch(link);
        let leaders = std::mem::take(&mut scene.leaders);
        let (heap, ()) = HeapCounts::during(|| drop(leaders));
        heap.live_bytes.wrapping_neg()
    };
    assert_eq!(kept(true), kept(false));
}

/// A leader is named when it enters the scene, when it leaves, and never once nobody watches it.
#[test]
fn a_leader_is_named_as_it_comes_and_goes() {
    let [shown, late, idle, brief] = std::array::from_fn(|_| LayerLink::new());
    let mut scene = Watched::watching(vec![
        vec![slot(1), slot(2)],
        vec![leader(shown)],
        vec![leader(idle)],
    ]);
    scene.leaders.watch(late);
    scene.leaders.watch(late);
    scene.place(2, 1.0, 0.0);
    assert_eq!(scene.moved(), [late.id(), idle.id()], "watched just now");
    scene.place(2, 2.0, 0.0);
    assert_eq!(scene.moved(), [idle.id()], "still nowhere");

    scene.paint(2, vec![leader(idle), leader(late)]);
    assert_eq!(scene.moved(), [late.id()], "published");
    scene.paint(2, vec![leader(late)]);
    assert_eq!(scene.moved(), [idle.id()], "published no more");
    scene.place(2, 3.0, 0.0);
    assert_eq!(scene.moved(), [late.id()], "gone before");

    scene.leaders.unwatch(late);
    scene.place(2, 4.0, 0.0);
    scene.place(1, 4.0, 0.0);
    assert_eq!(scene.moved(), [shown.id()], "watched no more");
    scene.leaders.watch(late);
    scene.leaders.unwatch(late);
    scene.leaders.watch(late);
    assert_eq!(scene.moved(), [late.id()], "watched again");
    scene.leaders.watch(brief);
    scene.leaders.unwatch(brief);
    assert_eq!(scene.moved(), [0_u64; 0], "let go before it was read");
}

/// A leader drawn inside a follower stands where that one's leader does, so a patch that moves
/// the other names it, as does one that lets another boundary publish its link.
#[test]
fn a_leader_another_chain_places_is_named_each_time() {
    let [anchor, inside, shared] = std::array::from_fn(|_| LayerLink::new());
    let follower = EffectLayer::from(FollowerLayer::new(anchor).with_size(Size::new(10.0, 10.0)));
    let followed = Branch {
        over: vec![follower],
        end: End::Slot(2),
    };
    let mut scene = Watched::scene(vec![
        vec![slot(1), followed, slot(3)],
        vec![leader(anchor)],
        vec![leader(inside)],
        vec![leader(shared)],
    ]);
    scene.leaders.watch(inside);
    scene.leaders.watch(shared);
    scene.moved();
    let before = reading(&scene.read, inside);
    scene.place(1, 30.0, 0.0);
    assert_eq!(scene.moved(), [inside.id()]);
    assert_ne!(reading(&scene.read, inside), before, "premise: it moved");

    // Its new boundary publishes a link while no slot names the one that had it.
    scene.paint(1, vec![leader(anchor), leader(shared)]);
    let follower_of = scene.contents[&0][1].clone();
    scene.paint(0, vec![slot(1), follower_of]);
    assert_eq!(scene.moved(), [inside.id(), shared.id()]);
    scene.place(2, 1.0, 0.0);
    assert_eq!(scene.moved(), [inside.id(), shared.id()], "two publish it");
    scene.paint(1, vec![leader(anchor)]);
    scene.paint(0, vec![slot(1), slot(2), slot(3)]);
    assert_eq!(
        scene.moved(),
        [inside.id(), shared.id()],
        "one does, and no follower is over the other"
    );
    scene.place(1, 60.0, 0.0);
    assert_eq!(
        scene.moved(),
        [0_u64; 0],
        "each is told by its own chain now"
    );
}

/// A version read after others nobody named here, or from another scene, names every leader.
#[test]
fn a_version_out_of_turn_names_every_leader() {
    let links = [LayerLink::new(), LayerLink::new()];
    let mut scene = Watched::watching(vec![
        vec![slot(1), slot(2)],
        vec![leader(links[0])],
        vec![leader(links[1])],
    ]);
    let all = links.map(|link| link.id());
    let first = scene.read.clone();
    scene.place(1, 5.0, 0.0);
    assert_eq!(scene.moved(), [all[0]]);
    let names = |leaders: &mut WatchedLeaders, before, after: &SceneVersion| {
        let mut named: Vec<u64> = leaders.moved(before, after).map(|link| link.id()).collect();
        named.sort_unstable();
        named
    };
    let last = scene.read.clone();
    assert_eq!(names(&mut scene.leaders, Some(&first), &last), all, "a gap");
    assert_eq!(
        names(&mut scene.leaders, None, &last),
        all,
        "nothing before"
    );
    assert_eq!(names(&mut scene.leaders, Some(&last), &last), [0_u64; 0]);
    let other = Watched::scene(vec![vec![leader(links[0])]]);
    assert_eq!(
        names(&mut scene.leaders, Some(&last), other.owner.current()),
        all
    );
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).expect("below a usize")
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn whole(&mut self) -> f64 {
        f64::from(u32::try_from(self.next() % 40).expect("below 40"))
    }
}

/// Over random patches (boundaries painted again, placed, made, moved to another parent and
/// retired; leaders published in several, one or none, under followers or not) and random
/// watches, each watched leader whose reading changed is named, each once, and no other link.
#[test]
fn no_patch_moves_a_leader_it_does_not_name() {
    let links: Vec<LayerLink> = (0..6).map(|_| LayerLink::new()).collect();
    let goals = Goals::new();
    let changed = goals.must_times(1_000, "a patch moved a watched leader");
    let spared = goals.must_times(1_000, "a patch left a shown leader where it was");
    for case in 0..120_u64 {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9));
        let mut scene = Watched::scene(vec![Vec::new()]);
        let mut watched: BTreeMap<u64, LayerLink> = BTreeMap::new();
        for step in 0..60 {
            for _ in 0..=rng.below(2) {
                random_op(&mut scene, &mut rng, &links);
            }
            let link = links[rng.below(links.len())];
            if rng.chance(20) {
                scene.leaders.watch(link);
                watched.insert(link.id(), link);
            } else if rng.chance(10) {
                scene.leaders.unwatch(link);
                watched.remove(&link.id());
            }
            let before = scene.read.clone();
            let named = scene.moved();
            assert!(named.is_sorted_by(|a, b| a < b), "each once: {named:?}");
            assert!(named.iter().all(|link| watched.contains_key(link)));
            for (id, &link) in &watched {
                if named.contains(id) {
                    continue;
                }
                assert_eq!(
                    reading(&before, link),
                    reading(&scene.read, link),
                    "case {case} step {step}: link {id} is not among {named:?}"
                );
                spared.reach_if(reading(&scene.read, link).2.is_some());
            }
            changed.reach_if(!named.is_empty());
        }
    }
}

/// One change of the scene, each boundary but the root slotted by one other.
fn random_op(scene: &mut Watched, rng: &mut Rng, links: &[LayerLink]) {
    let nodes: Vec<usize> = scene.contents.keys().copied().collect();
    let node = nodes[rng.below(nodes.len())];
    let mut branches = scene.contents[&node].clone();
    let link = links[rng.below(links.len())];
    match rng.below(7) {
        0 | 1 if !branches.is_empty() => {
            let at = rng.below(branches.len());
            let kept = rng.chance(50).then_some(branches[at].over.len());
            branches[at].over = (0..kept.unwrap_or_else(|| rng.below(3)))
                .map(|_| random_effect(rng, links))
                .collect();
            scene.contents.insert(node, branches);
            let updated = rng.chance(50);
            scene.changes.push(if updated {
                Change::Effects(node)
            } else {
                Change::Publish(node)
            });
        }
        2 => {
            let (x, y) = (rng.whole(), rng.whole());
            scene.place(node, x, y);
        }
        3 | 4 => {
            let child = scene.ids.len();
            scene.ids.push(None);
            publish_nowhere(scene, link);
            branches.retain(|branch| branch.end != End::Leader(link));
            scene.paint(child, vec![leader(link)]);
            branches.push(slot(child));
            scene.paint(node, branches);
        }
        5 | 6 => {
            let slots = |at: &usize| {
                let mut branches = scene.contents[at].iter();
                branches.any(|branch| branch.end == End::Slot(node))
            };
            if node == 0 {
                return;
            }
            if let Some(parent) = nodes.iter().copied().find(slots) {
                let mut left = scene.contents[&parent].clone();
                left.retain(|branch| branch.end != End::Slot(node));
                scene.paint(parent, left);
            }
            let under = subtree(scene, node);
            let to = nodes[rng.below(nodes.len())];
            if !under.contains(&to) {
                let mut joined = scene.contents[&to].clone();
                joined.insert(0, slot(node));
                scene.paint(to, joined);
            } else if rng.chance(50) {
                // Out of the scene, with everything under it; else no slot names it for now.
                for node in under {
                    scene.contents.remove(&node);
                    scene.changes.retain(|change| match *change {
                        Change::Publish(at)
                        | Change::Effects(at)
                        | Change::Repeat(at)
                        | Change::Place(at, ..) => at != node,
                        Change::Retire(_) => true,
                    });
                    if scene.ids[node].is_some() {
                        scene.changes.push(Change::Retire(node));
                    }
                }
            }
        }
        _ => {
            let had = branches.len();
            publish_nowhere(scene, link);
            branches.retain(|branch| branch.end != End::Leader(link));
            if branches.len() == had {
                branches.insert(rng.below(had + 1), leader(link));
            }
            scene.paint(node, branches);
        }
    }
}

/// Takes the leader of `link` out of the boundary that publishes it: a scene has one of a link.
fn publish_nowhere(scene: &mut Watched, link: LayerLink) {
    let is = |branch: &Branch| branch.end == End::Leader(link);
    let mut contents = scene.contents.iter();
    let publisher = contents.find_map(|(&node, branches)| branches.iter().any(is).then_some(node));
    if let Some(node) = publisher {
        let mut left = scene.contents[&node].clone();
        left.retain(|branch| !is(branch));
        scene.paint(node, left);
    }
}

/// `node` and every node under it, each before those under it.
fn subtree(scene: &Watched, node: usize) -> Vec<usize> {
    let mut under = vec![node];
    let mut at = 0;
    while let Some(node) = under.get(at) {
        let slots = scene.contents[node]
            .iter()
            .filter_map(|branch| match branch.end {
                End::Slot(child) => Some(child),
                End::Leader(_) => None,
            });
        let slots: Vec<usize> = slots.collect();
        under.extend(slots);
        at += 1;
    }
    under
}

fn random_effect(rng: &mut Rng, links: &[LayerLink]) -> EffectLayer {
    match rng.below(4) {
        0 | 1 => shift(rng.whole(), rng.whole()),
        2 => {
            let (x, y) = (rng.whole(), rng.whole());
            EffectLayer::from(ClipRectLayer::new(
                Rect::from_xywh(x, y, 10.0 + rng.whole(), 10.0 + rng.whole()),
                Clip::HardEdge,
            ))
        }
        _ => EffectLayer::from(
            FollowerLayer::new(links[rng.below(links.len())])
                .with_show_when_unlinked(rng.chance(50))
                .with_size(Size::new(10.0, 10.0)),
        ),
    }
}

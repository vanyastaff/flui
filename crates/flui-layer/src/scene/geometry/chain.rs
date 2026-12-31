//! Chains folded to the surface: the map into a space and the steps outside it that cut,
//! spread or grow what it draws.

use flui_foundation::geometry::Matrix4;
use smallvec::SmallVec;

use super::Geometry;
use super::camera::Camera;
use super::links::{Link, Links, Map};
use super::reach::{Reach, clipped, filtered, mapped, meet, pixels_of};
use super::scope::Scope;
use super::to_surface::ToSurface;
use crate::damage::sweep::Sweep;
use crate::layer::Layer;
use crate::scene::content::{Entry, EntryIndex};
use crate::scene::id::NodeKey;
use crate::scene::owner::Placement;
use crate::scene::version::Address;

/// Where the pixels that show `scope` land under `ctm`, the map of a chain to the
/// surface whose moving translations carry `carried` device pixels: its box, mapped
/// and covered by a rect, grown by the scope's kernel, by how far a pixel turned under
/// the chain stands beside what a clip left ([`ToSurface::turned`]) and by those pixels.
pub(super) fn landed(ctm: &Matrix4, scope: Scope, carried: f64) -> Reach {
    match scope.local {
        Reach::Rect(rect) => mapped(ctm, rect)
            .spread(scope.kernel + ToSurface::of(ctm).turned(scope.turned) + carried),
        other => other,
    }
}

/// `scope`, in the innermost space of `links` (listed outermost first), mapped
/// out through each of them to the surface, grown by its kernel once mapped and before the links'
/// clips and filters: the device pixels of the filters inside it, which bounds
/// in a local space cannot hold. Each moving translation of the chain grows what
/// it holds by one device pixel more, the clips, filters and extents inside it
/// with the reach (ADR-0425 §3).
pub(crate) fn map_out_spread(links: &Links<'_>, scope: Scope) -> Reach {
    // The map from the space of each step that reads it (a clip, a filter,
    // an extent) into the outermost, in chain order, with the pixels the
    // moving translations outside it carry.
    let mut ctms: SmallVec<[(Matrix4, f64); 4]> = SmallVec::new();
    // The camera of each step that has one, by where the step stands.
    let mut cameras: SmallVec<[(usize, Camera); 1]> = SmallVec::new();
    let mut ctm = Matrix4::IDENTITY;
    let mut carried = 0.0;
    let mut spans = 0.0;
    for (index, link) in links.steps().iter().enumerate() {
        match link {
            Link::Clip(..) => ctms.push((ctm, carried + spans)),
            Link::Swept(sweep) => {
                ctms.push((ctm, carried));
                spans = spans_in(sweep.under(&ctm), spans);
            }
            Link::Filter(..) | Link::Extent(_) => ctms.push((ctm, carried)),
            Link::Popup(_) | Link::Hidden | Link::Everywhere => {}
            Link::Translate(_)
            | Link::Matrix(..)
            | Link::Resolved(_)
            | Link::Carried(_)
            | Link::Swung(_) => {
                if let Some(camera) = links.enter(link, &mut ctm, &mut carried) {
                    cameras.push((index, camera));
                    spans = 0.0;
                }
            }
        }
    }
    let mut out = landed(&ctm, scope, carried);
    for (index, link) in links.steps().iter().enumerate().rev() {
        out = match *link {
            Link::Translate(_)
            | Link::Matrix(..)
            | Link::Resolved(_)
            | Link::Carried(_)
            | Link::Swung(_) => {
                if cameras.last().is_some_and(|(at, _)| *at == index)
                    && let Some((_, camera)) = cameras.pop()
                {
                    camera.shows(out)
                } else {
                    out
                }
            }
            Link::Popup(_) | Link::Hidden => Reach::Nothing,
            Link::Everywhere => Reach::Unbounded,
            Link::Clip(..) | Link::Swept(_) | Link::Filter(..) | Link::Extent(_) => {
                let (ctm, carried) = ctms
                    .pop()
                    .expect("BUG: every step of the chain that reads its space has its map");
                match *link {
                    Link::Clip(clip, _) => {
                        clipped(out, pixels_of(mapped(&ctm, clip)).spread(carried))
                    }
                    Link::Swept(sweep) => swept(out, sweep.under(&ctm)),
                    Link::Filter(filter, _) => filtered(filter, out, &ctm),
                    Link::Extent(rect) => out.union(mapped(&ctm, rect).spread(carried)),
                    _ => out,
                }
            }
        };
    }
    out
}

/// How many device pixels apart two points of one pixel can lie inside `sweep`, where the motions of the
/// chain are told from, `around` of them outside it ([`Sweep::spans`]). A pixel that shows ink through a
/// clip touches the two that far apart there, so the clip is taken as that much larger.
fn spans_in(sweep: Option<Sweep>, around: f64) -> f64 {
    let spans = sweep.map_or(f64::INFINITY, Sweep::spans);
    if spans == 0.0 {
        around
    } else {
        spans * around.max(1.0)
    }
}

/// Everywhere `out` lands during the motion `sweep`, both on the surface; `None` is a motion
/// with no bound.
pub(super) fn swept(out: Reach, sweep: Option<Sweep>) -> Reach {
    match (out, sweep) {
        (out, Some(sweep)) => out.swept(sweep).spread(sweep.loose()),
        (Reach::Rect(_), None) => Reach::Unbounded,
        (out, None) => out,
    }
}

/// A step of a chain that reads a space other than the innermost, already
/// mapped to the surface: what [`map_out_spread`] applies on its way out.
#[derive(Debug, Clone, Copy)]
enum Outer {
    /// Cut by this rect; consecutive clips are held as their intersection,
    /// which cuts as they do one after another.
    Clip(Reach),
    /// Swept by this motion; `None` where it is past the range of an `f64`.
    Swept(Option<Sweep>),
    /// Spread or moved by the image filter at this entry, under the map of its
    /// space. Naming the entry rather than borrowing the filter lets
    /// [`Steps`] outlive a single version borrow in a reusable scratch buffer.
    Filter(Address, Matrix4),
    /// Drawn flat, and shown through this camera.
    Camera(Camera),
    /// Joined with this rect.
    Extent(Reach),
    /// Grown to every pixel the clips outside allow.
    Everywhere,
    /// Nothing inside is drawn.
    Hidden,
}

/// The steps of the chains into one space and the spaces it lies in: each
/// with the next one out, so a chain holds the steps it shares with the
/// chains around it once, and entering a space writes its own steps alone.
#[derive(Debug, Clone, Default)]
pub(crate) struct Steps(SmallVec<[(Outer, Option<u32>); 4]>);

impl Steps {
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Forgets every step after the first `len`: those of the spaces left.
    pub(crate) fn truncate(&mut self, len: usize) {
        self.0.truncate(len);
    }

    /// Appends `step` inside the step at `outward`; answers where it stands.
    fn push(&mut self, step: Outer, outward: Option<u32>) -> u32 {
        let at = u32::try_from(self.0.len())
            .expect("BUG: a chain has fewer steps than its version has entries");
        self.0.push((step, outward));
        at
    }

    fn get(&self, at: u32) -> &(Outer, Option<u32>) {
        // u32 to usize widens on every target FLUI builds for.
        &self.0[at as usize]
    }
}

/// The chain from the surface into a space, folded: the map into it and the
/// innermost of the [`Steps`] outside it that cut, spread or grow what it
/// draws.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chain {
    ctm: Matrix4,
    /// The device pixels the moving translations of the chain carry, one
    /// each (ADR-0425 §3), and the grid of a picture seen through a camera: what the space holds lands up to this far from its
    /// true place.
    carried: f64,
    /// How many device pixels apart two points of one pixel can lie in the space ([`spans_in`]).
    spans: f64,
    innermost: Option<u32>,
}

impl Chain {
    /// The surface's own: nothing maps, cuts or grows.
    pub(crate) const SURFACE: Self = Self {
        ctm: Matrix4::IDENTITY,
        carried: 0.0,
        spans: 0.0,
        innermost: None,
    };

    /// The chain into the space `links`, outermost first, lead to from this
    /// one, its steps appended to `steps`, in the order and arithmetic
    /// [`map_out_spread`] uses.
    pub(crate) fn extend(mut self, links: &Links<'_>, steps: &mut Steps) -> Self {
        for link in links.steps() {
            let step = match *link {
                Link::Translate(_)
                | Link::Matrix(..)
                | Link::Resolved(_)
                | Link::Carried(_)
                | Link::Swung(_) => match links.enter(link, &mut self.ctm, &mut self.carried) {
                    Some(camera) => {
                        self.spans = 0.0;
                        Outer::Camera(camera)
                    }
                    None => continue,
                },
                Link::Clip(clip, _) => {
                    let past = self.carried + self.spans;
                    let clip = pixels_of(mapped(&self.ctm, clip)).spread(past);
                    if let Some(&(Outer::Clip(outer), outward)) =
                        self.innermost.map(|at| steps.get(at))
                    {
                        self.innermost = Some(steps.push(Outer::Clip(meet(outer, clip)), outward));
                        continue;
                    }
                    Outer::Clip(clip)
                }
                Link::Swept(sweep) => {
                    let sweep = sweep.under(&self.ctm);
                    self.spans = spans_in(sweep, self.spans);
                    Outer::Swept(sweep)
                }
                Link::Filter(_, at) => Outer::Filter(
                    at.expect("BUG: the links of a version name each filter's entry"),
                    self.ctm,
                ),
                Link::Extent(rect) => Outer::Extent(mapped(&self.ctm, rect).spread(self.carried)),
                Link::Everywhere => Outer::Everywhere,
                Link::Popup(_) | Link::Hidden => Outer::Hidden,
            };
            self.innermost = Some(steps.push(step, self.innermost));
        }
        self
    }

    /// The chain into the own space of a boundary placed at `placement` in
    /// this one's.
    pub(crate) fn placed(mut self, placement: Placement) -> Self {
        Map::Translate(placement.offset()).after(&mut self.ctm);
        self
    }

    /// The same map, with none of the steps outside it.
    pub(super) fn without_steps(self) -> Self {
        Self {
            innermost: None,
            ..self
        }
    }

    /// Where `scope`, in the chain's space, lands before any step outside takes it: mapped,
    /// grown by its kernel and the pixels the chain's moving translations carry.
    pub(super) fn draws(&self, scope: Scope) -> Reach {
        landed(&self.ctm, scope, self.carried)
    }

    /// Where `scope`, in the chain's space, lands on the surface: what it draws there
    /// ([`Self::draws`]), through the steps outside it.
    pub(crate) fn lands(&self, geometry: Geometry<'_>, steps: &Steps, scope: Scope) -> Reach {
        let landed = self.draws(scope);
        self.outward(geometry, steps, landed)
    }

    /// `out`, cut, spread or grown by the steps outside this chain,
    /// innermost first.
    pub(super) fn outward(&self, geometry: Geometry<'_>, steps: &Steps, mut out: Reach) -> Reach {
        let mut next = self.innermost;
        while let Some(at) = next {
            let (step, outward) = steps.get(at);
            out = match *step {
                Outer::Clip(clip) => clipped(out, clip),
                Outer::Swept(sweep) => swept(out, sweep),
                Outer::Filter(at, ctm) => {
                    match geometry.record(at.node).content().effect_layer(at.entry) {
                        Some(Layer::ImageFilter(layer)) => filtered(layer.filter(), out, &ctm),
                        _ => unreachable!("BUG: a folded filter step names its image filter entry"),
                    }
                }
                Outer::Camera(camera) => camera.shows(out),
                Outer::Extent(extent) => out.union(extent),
                Outer::Everywhere => Reach::Unbounded,
                Outer::Hidden => Reach::Nothing,
            };
            next = *outward;
        }
        out
    }
}

/// Lands the entries of one node's content under one version, for a pass
/// that lands many of them. A chunk lands through the node's chain, folded
/// the first time one asks, and the effects above it, folded inside that
/// chain once for each run of chunks under one effect, so `k` chunks of one
/// content walk up to the root once, not `k` times. Any other entry, and
/// every entry of a landing made with `fold` off, lands through its own
/// chain ([`Geometry::entry_reach`]), which the folded one must equal.
pub(crate) struct ContentLanding<'v> {
    geometry: Geometry<'v>,
    key: NodeKey,
    fold: bool,
    /// The node's chain, read the first time a chunk asks.
    chain: NodeChain,
    /// The effect the last chunk sat under and the chain into its inside. The effects above a
    /// chunk are its parent's, whatever the chunk.
    under: Option<(EntryIndex, Chain)>,
    /// The steps outside the node's chain, `own` of them, then those of the chain under that effect.
    steps: Steps,
    own: usize,
    /// Chains to the surface read so far: the node's, and that of each child
    /// read through its own.
    chains: u64,
}

impl<'v> Geometry<'v> {
    /// A landing of `key`'s entries under this version; `fold` lands its
    /// chunks through the node's chain folded once.
    pub(crate) fn landing(self, key: NodeKey, fold: bool) -> ContentLanding<'v> {
        ContentLanding {
            geometry: self,
            key,
            fold,
            chain: NodeChain::Unread,
            under: None,
            steps: Steps::default(),
            own: 0,
            chains: 0,
        }
    }
}

impl<'v> ContentLanding<'v> {
    /// The node whose entries it lands.
    pub(crate) fn node(&self) -> NodeKey {
        self.key
    }

    /// How many chains to the surface it read so far.
    pub(crate) fn chains(&self) -> u64 {
        self.chains
    }

    /// Where `entry` of the node's content and its scope land on the
    /// surface: what [`Geometry::entry_reach`] answers for it.
    pub(crate) fn entry_reach(&mut self, entry: EntryIndex) -> Reach {
        let geometry = self.geometry;
        let key = self.key;
        let (chunk, parent) = match geometry.record(key).content().entries().get(entry.get()) {
            Some(Entry::Chunk { chunk, parent }) if self.fold => (chunk, *parent),
            _ => return geometry.entry_reach(key, entry),
        };
        self.space(entry, parent)
            .map_or(Reach::Nothing, |(chain, steps)| {
                chain.lands(geometry, steps, chunk.scope())
            })
    }

    /// Where the subtree of `child`, a boundary a slot of the node's content
    /// names, lands on the surface as each of `versions` places it, from its stored bounds: what
    /// [`Geometry::subtree_reach`] answers for it, without building the child's own chain. All of
    /// them have the node's content and the chain into it as this landing's version does.
    pub(crate) fn child_reaches<const N: usize>(
        &mut self,
        versions: [Geometry<'_>; N],
        child: NodeKey,
    ) -> [Reach; N] {
        let content = self.geometry.record(self.key).content();
        let Some(slot) = content.slot_entry(child).filter(|_| self.fold) else {
            return versions.map(|version| {
                self.chains += 1;
                version.subtree_reach(child)
            });
        };
        let mut by_part = 0;
        let space = self.space(slot, content.entries()[slot.get()].parent());
        let reaches = versions.map(|version| {
            space.map_or(Reach::Nothing, |(chain, steps)| {
                let record = version.record(child);
                let scope = record.scope();
                by_part += u64::from(scope.local == Reach::Unbounded);
                let chain = chain.placed(record.placement());
                version.closer(chain.lands(version, steps, scope), scope, child, None)
            })
        });
        self.chains += by_part;
        reaches
    }

    /// Lands the node's entries under `geometry`, another version, from here on. Its chain is read
    /// again there unless `chain_kept` says both versions have one.
    pub(crate) fn turn_to(&mut self, geometry: Geometry<'v>, chain_kept: bool) {
        self.geometry = geometry;
        self.under = None;
        if !chain_kept {
            self.chain = NodeChain::Unread;
        }
    }

    /// The chain into the space that holds `entry`, which sits under
    /// `parent`, and the steps outside it; `None` when the node is not attached.
    fn space(&mut self, entry: EntryIndex, parent: Option<EntryIndex>) -> Option<(&Chain, &Steps)> {
        let geometry = self.geometry;
        if matches!(self.chain, NodeChain::Unread) {
            self.chains += 1;
            self.steps.truncate(0);
            let mut links = Links::new();
            self.chain = match geometry.node_links(self.key, &mut links, 0) {
                Ok(()) => NodeChain::Read(Chain::SURFACE.extend(&links, &mut self.steps)),
                Err(_) => NodeChain::Unattached,
            };
            self.own = self.steps.len();
        }
        let NodeChain::Read(chain) = &self.chain else {
            return None;
        };
        let Some(parent) = parent else {
            return Some((chain, &self.steps));
        };
        if self
            .under
            .as_ref()
            .is_none_or(|(under, _)| *under != parent)
        {
            let mut links = Links::new();
            geometry.content_links(self.key, entry, &mut links, 0);
            self.steps.truncate(self.own);
            self.under = Some((parent, chain.extend(&links, &mut self.steps)));
        }
        let (_, inner) = self.under.as_ref()?;
        Some((inner, &self.steps))
    }
}

/// A landing's chain into its node.
enum NodeChain {
    /// No chunk asked yet.
    Unread,
    /// The node is not attached: nothing it holds is drawn.
    Unattached,
    Read(Chain),
}

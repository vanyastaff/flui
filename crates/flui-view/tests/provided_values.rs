//! A value an element publishes to its subtree behaves as an inherited view
//! does (ADR-0322 §5): each case runs over an `InheritedView`, a stateless
//! view that publishes and a state that publishes.

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::rc::Rc;

use flui_foundation::ElementId;
use flui_objects::RenderSizedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook};
use flui_view::{
    BoxedView, BuildContext, BuildContextExt, FieldMask, FieldOf, Fields, GlobalKey, InheritedView,
    IntoView, LifecycleContext, Observable, ProvidedSlot, ProvidedValue, RebuildReason, RenderView,
    Signal, SignalWriteExt, StatefulView, StatelessView, View, ViewExt, ViewState,
};

use crate::first_build::Trees;

// ============================================================================
// Values
// ============================================================================

/// What a reader takes from the provider it resolved.
trait Tone: 'static {
    fn tone(&self) -> u32;
}

#[derive(Clone, Debug, PartialEq)]
struct Palette(u32);

impl ProvidedValue for Palette {
    fn update_should_notify(&self, old: &Self) -> bool {
        self != old
    }
}

impl Tone for Palette {
    fn tone(&self) -> u32 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Density(u32);

impl ProvidedValue for Density {
    fn update_should_notify(&self, old: &Self) -> bool {
        self != old
    }
}

impl Tone for Density {
    fn tone(&self) -> u32 {
        self.0
    }
}

/// A value published only so that its element is one more provider layer.
#[derive(Clone, Debug, PartialEq)]
struct Filler(u32);

impl ProvidedValue for Filler {
    fn update_should_notify(&self, old: &Self) -> bool {
        self != old
    }
}

/// A published value whose `Drop` is authored to fail once.
struct Fragile(u32, Rc<Cell<bool>>);

impl ProvidedValue for Fragile {
    fn update_should_notify(&self, old: &Self) -> bool {
        self.0 != old.0
    }
}

impl Tone for Fragile {
    fn tone(&self) -> u32 {
        self.0
    }
}

impl Drop for Fragile {
    fn drop(&mut self) {
        assert!(!self.1.replace(false), "authored drop failure");
    }
}

// ============================================================================
// Providers
// ============================================================================

/// What a publishing view publishes this build.
#[derive(Clone, Default)]
struct Published {
    palette: Option<u32>,
    density: Option<u32>,
    /// Panic in `provide` while set.
    fail: Option<Rc<Cell<bool>>>,
    /// A value whose `Drop` panics once while the flag is set.
    fragile: Option<(u32, Rc<Cell<bool>>)>,
    /// A palette whose tone is read from a signal inside `provide`.
    signal: Option<Signal<u32>>,
    /// A [`Filler`], which nobody reads.
    filler: Option<u32>,
}

impl Published {
    fn palette(tone: u32) -> Self {
        Self {
            palette: Some(tone),
            ..Self::default()
        }
    }

    fn write(&self, ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        if let Some(fail) = &self.fail {
            assert!(!fail.get(), "authored provide failure");
        }
        if let Some(tone) = self.palette {
            values.value(Palette(tone));
        }
        if let Some((tone, armed)) = &self.fragile {
            values.value(Fragile(*tone, Rc::clone(armed)));
        }
        if let Some(signal) = self.signal {
            values.value(Palette(signal.get(ctx)));
        }
        if let Some(density) = self.density {
            values.value(Density(density));
        }
        if let Some(filler) = self.filler {
            values.value(Filler(filler));
        }
    }
}

#[derive(Clone)]
struct Inherit {
    tone: u32,
    child: BoxedView,
}

impl InheritedView for Inherit {
    type Data = u32;

    fn data(&self) -> &u32 {
        &self.tone
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.tone != old.tone
    }
}

impl View for Inherit {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::inherited(self)
    }
}

impl Tone for Inherit {
    fn tone(&self) -> u32 {
        self.tone
    }
}

#[derive(Clone)]
struct Plain {
    published: Published,
    child: BoxedView,
}

impl StatelessView for Plain {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }

    fn provide(&self, ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        self.published.write(ctx, values);
    }
}

impl View for Plain {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

#[derive(Clone)]
struct StableProvider {
    published: Published,
    child: BoxedView,
}

struct StableProviderState;

impl StatefulView for StableProvider {
    type State = StableProviderState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> StableProviderState {
        StableProviderState
    }
}

impl ViewState<StableProvider> for StableProviderState {
    fn build(&self, view: &StableProvider, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }

    fn provide(
        &self,
        view: &StableProvider,
        ctx: &dyn BuildContext,
        values: &mut ProvidedSlot<'_>,
    ) {
        view.published.write(ctx, values);
    }
}

impl View for StableProvider {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

// ============================================================================
// Readers and scaffolding
// ============================================================================

/// What one reader observed.
#[derive(Clone, Default)]
struct ReaderLog {
    /// The tone the reader read in its last build, if it found a provider.
    tone: Rc<Cell<Option<u32>>>,
    changes: Rc<Cell<usize>>,
    /// Where `did_change_dependencies` writes `name`, in the order the readers run it.
    woke: Rc<RefCell<Vec<&'static str>>>,
    name: &'static str,
}

impl ReaderLog {
    /// A probe named `name` that writes its wakes to `woke`, beside other readers.
    fn logged(name: &'static str, woke: &Rc<RefCell<Vec<&'static str>>>) -> Self {
        Self {
            woke: Rc::clone(woke),
            name,
            ..Self::default()
        }
    }
}

/// Reads the nearest `K` in every build and counts its dependency changes.
struct Reader<K> {
    probe: ReaderLog,
    key: PhantomData<fn() -> K>,
}

impl<K> Clone for Reader<K> {
    fn clone(&self) -> Self {
        Self {
            probe: self.probe.clone(),
            key: PhantomData,
        }
    }
}

struct ReaderState(ReaderLog);

impl<K: Tone> StatefulView for Reader<K> {
    type State = ReaderState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> ReaderState {
        ReaderState(self.probe.clone())
    }
}

impl<K: Tone> ViewState<Reader<K>> for ReaderState {
    fn did_change_dependencies(&mut self, _ctx: &dyn LifecycleContext) {
        self.0.changes.set(self.0.changes.get() + 1);
        self.0.woke.borrow_mut().push(self.0.name);
    }

    fn build(&self, _view: &Reader<K>, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.tone.set(ctx.depend_on::<K, _>(Tone::tone));
        Leaf
    }
}

impl<K: Tone> View for Reader<K> {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

fn reader<K: Tone>(probe: &ReaderLog) -> BoxedView {
    Reader::<K> {
        probe: probe.clone(),
        key: PhantomData,
    }
    .boxed()
}

#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// Several children under one element.
#[derive(Clone)]
struct Group(Vec<BoxedView>);

impl RenderView for Group {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for child in &self.0 {
            visitor(child);
        }
    }
}

impl View for Group {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// Carries its child to wherever its key is built next.
#[derive(Clone, StatefulView)]
struct Keyed {
    #[view(key)]
    key: GlobalKey<KeyedState>,
    child: BoxedView,
}

struct KeyedState;

impl StatefulView for Keyed {
    type State = KeyedState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> KeyedState {
        KeyedState
    }
}

impl ViewState<Keyed> for KeyedState {
    fn build(&self, view: &Keyed, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}

/// One way to publish a tone, and the reader that finds it.
struct Kind {
    name: &'static str,
    provider: fn(u32, BoxedView) -> BoxedView,
    reader: fn(&ReaderLog) -> BoxedView,
}

const KINDS: [Kind; 3] = [
    Kind {
        name: "inherited view",
        provider: |tone, child| Inherit { tone, child }.boxed(),
        reader: reader::<Inherit>,
    },
    Kind {
        name: "stateless view",
        provider: |tone, child| {
            Plain {
                published: Published::palette(tone),
                child,
            }
            .boxed()
        },
        reader: reader::<Palette>,
    },
    Kind {
        name: "state",
        provider: |tone, child| {
            StableProvider {
                published: Published::palette(tone),
                child,
            }
            .boxed()
        },
        reader: reader::<Palette>,
    },
];

/// A tree and its owner, driven one frame at a time.
struct Frames {
    tree: Rc<RefCell<ElementTree>>,
    owner: Rc<RefCell<BuildOwner>>,
    root: ElementId,
    _registry: flui_view::testing::GlobalKeyRegistryActivation,
}

struct Unmounted {
    tree: Rc<RefCell<ElementTree>>,
    owner: Rc<RefCell<BuildOwner>>,
    registry: flui_view::testing::GlobalKeyRegistryActivation,
}

impl Unmounted {
    fn mounted(self, view: &BoxedView) -> Frames {
        let Self {
            tree,
            owner,
            registry,
        } = self;
        let root = tree
            .borrow_mut()
            .mount_root(view, &mut owner.borrow_mut().element_owner_mut());
        let frames = Frames {
            tree,
            owner,
            root,
            _registry: registry,
        };
        frames.build(RebuildReason::InitialMount);
        frames
    }
}

impl Frames {
    fn mount(view: &BoxedView) -> Self {
        Self::empty().mounted(view)
    }

    /// A tree and its owner before the root mounts, for a case that needs
    /// the owner's signal graph to build its view.
    fn empty() -> Unmounted {
        let tree = Rc::new(RefCell::new(ElementTree::new()));
        let owner = Rc::new(RefCell::new(BuildOwner::new()));
        let registry = flui_view::testing::activate_global_key_registry(&tree, &owner);
        Unmounted {
            tree,
            owner,
            registry,
        }
    }

    /// Build what is scheduled, without scheduling the root.
    fn drain(&self) {
        self.owner
            .borrow_mut()
            .build_scope(&mut self.tree.borrow_mut());
    }

    fn update(&self, view: &dyn View) {
        self.tree.borrow_mut().update(
            self.root,
            view,
            &mut self.owner.borrow_mut().element_owner_mut(),
        );
        self.build(RebuildReason::ParentUpdate);
    }

    fn build(&self, reason: RebuildReason) {
        self.owner
            .borrow_mut()
            .schedule_build_for(self.root, 0, reason);
        self.owner
            .borrow_mut()
            .build_scope(&mut self.tree.borrow_mut());
    }

    /// How many elements the provider at `id` counts as its dependents.
    fn dependents_of(&self, id: ElementId) -> Option<usize> {
        self.tree.borrow().get(id)?.element().as_inherited()?;
        Some(self.owner.borrow().inherited_dependents(id).len())
    }
}

// ============================================================================
// Cases
// ============================================================================

#[test]
fn provided_value_change_notifies_like_inherited_element() {
    for kind in &KINDS {
        let probe = ReaderLog::default();
        let view = |tone| (kind.provider)(tone, (kind.reader)(&probe));
        let frames = Frames::mount(&view(1));
        assert_eq!(probe.tone.get(), Some(1), "{}: first read", kind.name);
        assert_eq!(probe.changes.get(), 0, "{}: nothing changed yet", kind.name);

        frames.update(&view(1));
        assert_eq!(
            probe.changes.get(),
            0,
            "{}: an equal value notifies nobody",
            kind.name
        );

        frames.update(&view(2));
        assert_eq!(probe.tone.get(), Some(2), "{}: the new value", kind.name);
        assert_eq!(
            probe.changes.get(),
            1,
            "{}: one change, one did_change_dependencies",
            kind.name
        );
    }
}

#[test]
fn provided_value_follows_a_moved_subtree() {
    for kind in &KINDS {
        let probe = ReaderLog::default();
        let key = GlobalKey::<KeyedState>::new();
        let carried = || {
            Keyed {
                key: key.clone(),
                child: (kind.reader)(&probe),
            }
            .boxed()
        };
        let view = |under_first: bool| {
            let (first, second) = if under_first {
                (carried(), Leaf.boxed())
            } else {
                (Leaf.boxed(), carried())
            };
            Group(vec![(kind.provider)(1, first), (kind.provider)(2, second)])
        };
        let frames = Frames::mount(&view(true).boxed());
        assert_eq!(probe.tone.get(), Some(1), "{}: under the first", kind.name);

        frames.update(&view(false));
        assert_eq!(
            probe.tone.get(),
            Some(2),
            "{}: the moved reader resolves its new provider",
            kind.name
        );
        assert_eq!(
            probe.changes.get(),
            1,
            "{}: the move is one dependency change",
            kind.name
        );
    }
}

#[test]
fn provided_value_unmount_releases_dependents() {
    for kind in &KINDS {
        let probe = ReaderLog::default();
        let frames = Frames::mount(&(kind.provider)(1, (kind.reader)(&probe)));
        assert_eq!(
            frames.dependents_of(frames.root),
            Some(1),
            "{}: the reader is a dependent",
            kind.name
        );

        // The reader leaves; the provider stays.
        frames.update(&(kind.provider)(1, Leaf.boxed()));
        assert_eq!(
            frames.dependents_of(frames.root),
            Some(0),
            "{}: an unmounted reader is released at once",
            kind.name
        );
        frames.update(&(kind.provider)(2, Leaf.boxed()));
        assert_eq!(
            probe.changes.get(),
            0,
            "{}: a released reader is never notified",
            kind.name
        );

        // The provider leaves with a reader under it, and another mounts.
        let probe = ReaderLog::default();
        let frames = Frames::mount(&Group(vec![(kind.provider)(1, (kind.reader)(&probe))]).boxed());
        frames.update(&Group(vec![Leaf.boxed()]));
        let late = ReaderLog::default();
        frames.update(&Group(vec![(kind.provider)(3, (kind.reader)(&late))]));
        assert_eq!(late.tone.get(), Some(3), "{}: a fresh provider", kind.name);
        assert_eq!(
            probe.changes.get(),
            0,
            "{}: the reader that left with its provider is not notified",
            kind.name
        );
        assert!(
            frames.owner.borrow_mut().take_recovered_panics().is_empty(),
            "{}: teardown is clean",
            kind.name
        );
    }
}

/// The two publishing kinds, taking what to publish.
type Publisher = fn(Published, BoxedView) -> BoxedView;

const PUBLISHERS: [(&str, Publisher); 2] = [
    ("stateless view", |published, child| {
        Plain { published, child }.boxed()
    }),
    ("state", |published, child| {
        StableProvider { published, child }.boxed()
    }),
];

#[test]
fn provided_set_change_rescopes_the_subtree() {
    for (name, publisher) in PUBLISHERS {
        let palette = ReaderLog::default();
        let density = ReaderLog::default();
        let view = |inner: Published| {
            let readers = Group(vec![
                reader::<Palette>(&palette),
                reader::<Density>(&density),
            ]);
            publisher(
                Published {
                    palette: Some(1),
                    density: Some(7),
                    ..Published::default()
                },
                publisher(inner, readers.boxed()),
            )
        };

        let frames = Frames::mount(&view(Published::palette(5)));
        assert_eq!(palette.tone.get(), Some(5), "{name}: the inner palette");
        assert_eq!(density.tone.get(), Some(7), "{name}: the outer density");

        // The inner provider drops one type and adds the other while both
        // readers are mounted.
        frames.update(&view(Published {
            palette: None,
            density: Some(9),
            ..Published::default()
        }));
        assert_eq!(palette.tone.get(), Some(1), "{name}: falls to the outer");
        assert_eq!(density.tone.get(), Some(9), "{name}: finds the inner");
        assert_eq!(palette.changes.get(), 1, "{name}: the palette reader woke");
        assert_eq!(density.changes.get(), 1, "{name}: the density reader woke");

        // A change of one published type wakes the readers of that type only.
        frames.update(&view(Published {
            density: Some(10),
            ..Published::default()
        }));
        assert_eq!(density.tone.get(), Some(10), "{name}: the new density");
        assert_eq!(density.changes.get(), 2, "{name}: its reader woke");
        assert_eq!(
            palette.changes.get(),
            1,
            "{name}: the palette reader did not"
        );
    }
}

#[test]
fn readers_of_a_gone_type_wake_in_child_order() {
    for (name, publisher) in PUBLISHERS {
        let woke = Rc::new(RefCell::new(Vec::new()));
        let first = ReaderLog::logged("first", &woke);
        let second = ReaderLog::logged("second", &woke);
        let view = |inner: Published| {
            let readers = Group(vec![reader::<Palette>(&first), reader::<Palette>(&second)]);
            publisher(Published::palette(1), publisher(inner, readers.boxed()))
        };

        let frames = Frames::mount(&view(Published::palette(5)));
        woke.borrow_mut().clear();

        // The inner provider stops publishing the palette, so the type leaves
        // its set and both readers fall to the outer one.
        frames.update(&view(Published::default()));
        assert_eq!(first.tone.get(), Some(1), "{name}: the first falls through");
        assert_eq!(
            second.tone.get(),
            Some(1),
            "{name}: the second falls through"
        );
        assert_eq!(
            *woke.borrow(),
            ["first", "second"],
            "{name}: the readers wake in child order"
        );
    }
}

/// What one element of a [`provider_chain`] publishes beside its `Filler`,
/// or that it publishes nothing and is no provider at all.
#[derive(Clone, Copy, Default)]
struct Step {
    palette: Option<u32>,
    density: Option<u32>,
    silent: bool,
}

impl Step {
    const FILLER: Self = Self {
        palette: None,
        density: None,
        silent: false,
    };
    const SILENT: Self = Self {
        palette: None,
        density: None,
        silent: true,
    };

    const fn palette(tone: u32) -> Self {
        Self {
            palette: Some(tone),
            ..Self::FILLER
        }
    }

    const fn density(tone: u32) -> Self {
        Self {
            density: Some(tone),
            ..Self::FILLER
        }
    }
}

/// `steps.len()` elements nested in each other, the outermost first, each
/// over a reader of each type (`probes` by position) beside the next
/// element; the innermost holds `tail` there instead.
fn provider_chain(
    publisher: Publisher,
    steps: &[Step],
    probes: &[(ReaderLog, ReaderLog)],
    tail: BoxedView,
) -> BoxedView {
    let Some((step, below)) = steps.split_first() else {
        return tail;
    };
    let (palette, density) = &probes[0];
    let children = vec![
        reader::<Palette>(palette),
        reader::<Density>(density),
        provider_chain(publisher, below, &probes[1..], tail),
    ];
    let published = if step.silent {
        Published::default()
    } else {
        Published {
            palette: step.palette,
            density: step.density,
            filler: Some(0),
            ..Published::default()
        }
    };
    publisher(published, Group(children).boxed())
}

/// Holds each reader of `probes` to the nearest value its chain publishes:
/// `above` (the ancestors outside the chain) and then `steps`, the
/// outermost first.
fn expect_chain(above: &[Step], steps: &[Step], probes: &[(ReaderLog, ReaderLog)], phase: &str) {
    let mut palette_wanted = None;
    let mut density_wanted = None;
    for step in above.iter().filter(|step| !step.silent) {
        palette_wanted = step.palette.or(palette_wanted);
        density_wanted = step.density.or(density_wanted);
    }
    for (position, (step, (palette, density))) in steps.iter().zip(probes).enumerate() {
        if !step.silent {
            palette_wanted = step.palette.or(palette_wanted);
            density_wanted = step.density.or(density_wanted);
        }
        let depth = position + 1;
        assert_eq!(
            palette.tone.get(),
            palette_wanted,
            "{phase}: the palette at chain position {depth}"
        );
        assert_eq!(
            density.tone.get(),
            density_wanted,
            "{phase}: the density at chain position {depth}"
        );
    }
}

/// How many elements a chain of these cases nests: enough that a lookup at
/// the bottom resolves through several tables folded above it.
const CHAIN_DEPTH: usize = 40;

fn probes(count: usize) -> Vec<(ReaderLog, ReaderLog)> {
    (0..count)
        .map(|_| (ReaderLog::default(), ReaderLog::default()))
        .collect()
}

/// A chain of [`CHAIN_DEPTH`] providers: `Palette(1)` and `Density(7)` at the
/// top, nearer values at `nearer` (position, step), a `Filler` elsewhere.
fn chain_steps(nearer: &[(usize, Step)]) -> Vec<Step> {
    let mut steps = vec![Step::FILLER; CHAIN_DEPTH];
    steps[0] = Step {
        palette: Some(1),
        density: Some(7),
        silent: false,
    };
    for (position, step) in nearer {
        steps[*position] = *step;
    }
    steps
}

/// A scope folds its own table once a crowd of elements holds it (`CROWD`): the readers
/// after that resolve as the ones before, through nearer, farther and silenced providers.
///
/// Red-check: fold the nearer layer before the farther, and a farther provider shadows it.
/// ```diff
/// src/tree/element_tree/inherited_scope.rs
/// -for scanned in chain.iter().rev() {
/// +for scanned in chain.iter() {
/// ```
#[test]
pub(crate) fn a_scope_that_many_readers_ask_answers_the_last_as_the_first() {
    const CROWD: usize = 100;
    let steps = [
        Step::palette(1),
        Step::density(7),
        Step::palette(2),
        Step::FILLER,
        Step::SILENT,
        Step::density(8),
        Step::FILLER,
        Step::palette(3),
        Step::FILLER,
        Step::palette(4),
    ];
    for (name, publisher) in PUBLISHERS {
        let probes = probes(steps.len());
        let crowd = ReaderLog::default();
        let mut view = Leaf.boxed();
        for (step, (palette, density)) in steps.iter().zip(&probes).rev() {
            let mut children: Vec<_> = (0..CROWD).map(|_| reader::<Density>(&crowd)).collect();
            children.extend([reader::<Palette>(palette), reader::<Density>(density), view]);
            let published = if step.silent {
                Published::default()
            } else {
                Published {
                    palette: step.palette,
                    density: step.density,
                    filler: Some(0),
                    ..Published::default()
                }
            };
            view = publisher(published, Group(children).boxed());
        }
        let _frames = Frames::mount(&view);
        expect_chain(&[], &steps, &probes, name);
    }
}

#[test]
fn a_provider_any_number_of_providers_up_is_found_and_the_nearest_shadows_it() {
    // Each case mounts its first chain, then updates to each next one in
    // place, element for element, and checks every reader after each.
    let holders = [
        (3, Step::density(8)),
        (4, Step::palette(2)),
        (7, Step::density(9)),
        (8, Step::palette(3)),
        (12, Step::density(10)),
    ];
    let without = |position: usize| {
        let mut steps = chain_steps(&holders);
        steps.remove(position);
        steps
    };
    let silenced = |position: usize| {
        let mut steps = chain_steps(&holders);
        steps[position] = Step::SILENT;
        steps
    };
    let cases: [(&str, Vec<Vec<Step>>); 4] = [
        (
            "a nearer palette two below the first comes and goes",
            vec![
                chain_steps(&[(2, Step::palette(2)), (12, Step::density(8))]),
                chain_steps(&[(12, Step::density(8))]),
                chain_steps(&[(2, Step::palette(5)), (12, Step::density(8))]),
            ],
        ),
        (
            // The providers at depths 4 and 8 move to 3 and 7, and every
            // one below them one level up.
            "a provider above the tables leaves",
            vec![chain_steps(&holders), without(1), chain_steps(&holders)],
        ),
        (
            "the provider at depth 4 stops publishing",
            vec![chain_steps(&holders), silenced(3), chain_steps(&holders)],
        ),
        (
            "the provider at depth 8 stops publishing",
            vec![chain_steps(&holders), silenced(7), chain_steps(&holders)],
        ),
    ];
    for (name, publisher) in PUBLISHERS {
        for (case, phases) in &cases {
            let probes = probes(CHAIN_DEPTH);
            let view = |steps: &[Step]| provider_chain(publisher, steps, &probes, Leaf.boxed());
            let frames = Frames::mount(&view(&phases[0]));
            for (phase, steps) in phases.iter().enumerate() {
                if phase > 0 {
                    frames.update(&view(steps));
                }
                expect_chain(
                    &[],
                    steps,
                    &probes,
                    &format!("{name}, {case}, phase {phase}"),
                );
            }
        }
    }
}

#[test]
fn a_subtree_moved_to_another_depth_reads_its_new_ancestry() {
    // Two branches of different depths under one root; a keyed chain of its
    // own providers moves from the end of the shallow one to the end of the
    // deep one and back.
    let shallow = [
        Step {
            palette: Some(1),
            density: Some(7),
            silent: false,
        },
        Step::FILLER,
    ];
    let deep = {
        let mut steps = vec![Step::FILLER; 11];
        steps[0] = Step {
            palette: Some(2),
            density: Some(8),
            silent: false,
        };
        steps[6] = Step::density(9);
        steps
    };
    let carried = {
        let mut steps = vec![Step::FILLER; 14];
        steps[5] = Step::palette(3);
        steps
    };
    for (name, publisher) in PUBLISHERS {
        let key = GlobalKey::<KeyedState>::new();
        let carried_probes = probes(carried.len());
        let shallow_probes = probes(shallow.len());
        let deep_probes = probes(deep.len());
        let keyed = || {
            Keyed {
                key: key.clone(),
                child: provider_chain(publisher, &carried, &carried_probes, Leaf.boxed()),
            }
            .boxed()
        };
        let view = |under_deep: bool| {
            let (shallow_tail, deep_tail) = if under_deep {
                (Leaf.boxed(), keyed())
            } else {
                (keyed(), Leaf.boxed())
            };
            Group(vec![
                provider_chain(publisher, &shallow, &shallow_probes, shallow_tail),
                provider_chain(publisher, &deep, &deep_probes, deep_tail),
            ])
        };

        let frames = Frames::mount(&view(false).boxed());
        expect_chain(
            &shallow,
            &carried,
            &carried_probes,
            &format!("{name}: mounted"),
        );

        frames.update(&view(true));
        expect_chain(
            &deep,
            &carried,
            &carried_probes,
            &format!("{name}: moved deeper"),
        );

        frames.update(&view(false));
        expect_chain(
            &shallow,
            &carried,
            &carried_probes,
            &format!("{name}: moved back"),
        );
        expect_chain(
            &[],
            &deep,
            &deep_probes,
            &format!("{name}: the deep branch"),
        );
    }
}

#[test]
fn a_provide_panic_is_recorded_and_keeps_the_frame() {
    for (name, publisher) in PUBLISHERS {
        let probe = ReaderLog::default();
        let fail = Rc::new(Cell::new(false));
        let view = |tone| {
            Group(vec![publisher(
                Published {
                    palette: Some(tone),
                    density: None,
                    fail: Some(Rc::clone(&fail)),
                    ..Published::default()
                },
                reader::<Palette>(&probe),
            )])
        };
        let frames = Frames::mount(&view(1).boxed());
        assert_eq!(probe.tone.get(), Some(1), "{name}: published");

        fail.set(true);
        frames.update(&view(2));
        let panics = frames.owner.borrow_mut().take_recovered_panics();
        assert_eq!(panics.len(), 1, "{name}: one recorded failure");
        assert_eq!(panics[0].hook, LifecycleHook::Provide, "{name}: its hook");

        // The next frame builds: the failure replaced one element, not the tree.
        fail.set(false);
        let late = ReaderLog::default();
        frames.update(&Group(vec![publisher(
            Published::palette(4),
            reader::<Palette>(&late),
        )]));
        assert_eq!(late.tone.get(), Some(4), "{name}: the frame after");
    }
}

/// A replaced value's `Drop` runs after the change is on record: the retry
/// publishes equal values and still reaches the reader.
#[test]
fn a_replaced_value_that_panics_in_drop_keeps_its_notification() {
    for (name, publisher) in PUBLISHERS {
        let probe = ReaderLog::default();
        let armed = Rc::new(Cell::new(false));
        let view = |tone| {
            publisher(
                Published {
                    fragile: Some((tone, Rc::clone(&armed))),
                    ..Published::default()
                },
                reader::<Fragile>(&probe),
            )
        };
        let frames = Frames::mount(&view(1));
        assert_eq!(probe.tone.get(), Some(1), "{name}: published");

        armed.set(true);
        let unwound = flui_foundation::panic::catch(|| {
            frames.update(&view(2));
        });
        assert!(unwound.is_err(), "{name}: the root's failure unwinds");
        let _ = frames.owner.borrow_mut().take_recovered_panics();
        frames.update(&view(2));
        assert_eq!(probe.tone.get(), Some(2), "{name}: the replacement is read");
        assert_eq!(probe.changes.get(), 1, "{name}: its reader was notified");
    }
}

/// `provide` is part of the element's build: a signal it reads rebuilds the
/// element, and the value derived from it reaches the readers.
#[test]
fn a_signal_read_in_provide_republishes_on_write() {
    for (name, publisher) in PUBLISHERS {
        let probe = ReaderLog::default();
        let frames = Frames::empty();
        let tone = frames.owner.borrow().signal_graph().signal(1u32);
        let writer = frames.owner.borrow().writer_source();
        let frames = frames.mounted(&publisher(
            Published {
                signal: Some(tone),
                ..Published::default()
            },
            reader::<Palette>(&probe),
        ));
        assert_eq!(probe.tone.get(), Some(1), "{name}: published");

        for next in [2, 3] {
            writer.write(|ctx| tone.set(ctx, next)).expect("live");
            frames.drain();
            assert_eq!(probe.tone.get(), Some(next), "{name}: after the write");
        }
    }
}

/// A hook that publishes one type twice publishes the last value, on the
/// first run and on each later one.
#[test]
fn a_type_published_twice_keeps_the_last() {
    for (name, publisher) in PUBLISHERS {
        let probe = ReaderLog::default();
        let frames = Frames::empty();
        let tone = frames.owner.borrow().signal_graph().signal(1u32);
        let writer = frames.owner.borrow().writer_source();
        // `write` publishes the fixed palette first and the signal's after it.
        let frames = frames.mounted(&publisher(
            Published {
                palette: Some(7),
                signal: Some(tone),
                ..Published::default()
            },
            reader::<Palette>(&probe),
        ));
        assert_eq!(probe.tone.get(), Some(1), "{name}: the later value");

        writer.write(|ctx| tone.set(ctx, 2)).expect("live");
        frames.drain();
        assert_eq!(probe.tone.get(), Some(2), "{name}: the later value again");
    }
}

/// A view whose `build` panics once after its `provide` ran.
#[derive(Clone)]
struct Brittle {
    armed: Rc<Cell<bool>>,
}

impl StatelessView for Brittle {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        assert!(!self.armed.replace(false), "authored build failure");
        Leaf
    }

    fn provide(&self, _ctx: &dyn BuildContext, _values: &mut ProvidedSlot<'_>) {
        self.armed.set(true);
    }
}

impl View for Brittle {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// Whatever of the author's fails between `provide` and the end of `build`,
/// the build phase ends with the build: a signal is writable afterwards.
#[test]
fn a_failure_after_provide_ends_the_build_phase() {
    let frames = Frames::empty();
    let signal = frames.owner.borrow().signal_graph().signal(0u32);
    let writer = frames.owner.borrow().writer_source();
    let armed = Rc::new(Cell::new(false));
    let mounted = flui_foundation::panic::catch(|| {
        frames.mounted(
            &Group(vec![
                Brittle {
                    armed: Rc::clone(&armed),
                }
                .boxed(),
            ])
            .boxed(),
        )
    });
    assert!(!armed.get(), "the authored failure fired");
    drop(mounted);
    writer
        .write(|ctx| signal.set(ctx, 1))
        .expect("no build is in progress");
}

// ============================================================================
// A type published both ways
// ============================================================================

#[derive(Clone, Debug, PartialEq, Observable)]
struct Pair {
    first: u32,
    second: u32,
}

/// An inherited view that a view may also publish as a value.
#[derive(Clone)]
struct Paired {
    pair: Pair,
    child: BoxedView,
}

impl InheritedView for Paired {
    type Data = Pair;

    fn data(&self) -> &Pair {
        &self.pair
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.pair != old.pair
    }

    fn changed_fields(&self, old: &Self) -> FieldMask<Pair> {
        self.pair.changed_fields(&old.pair)
    }
}

impl View for Paired {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::inherited(self)
    }
}

impl ProvidedValue for Paired {
    fn update_should_notify(&self, old: &Self) -> bool {
        self.pair != old.pair
    }
}

/// Publishes a [`Paired`] as a value instead of mounting it.
#[derive(Clone)]
struct PublishesPaired(Paired);

impl StatelessView for PublishesPaired {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.0.child.clone()
    }

    fn provide(&self, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        values.value(self.0.clone());
    }
}

impl View for PublishesPaired {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// A render view that reads one field of the [`Paired`] above it: what it saw and how often it read.
#[derive(Clone)]
struct ReadsField {
    field: &'static FieldOf<Pair, u32>,
    seen: Rc<Cell<Option<u32>>>,
    reads: Rc<Cell<u32>>,
}

impl ReadsField {
    fn read(&self, ctx: &flui_view::RenderObjectContext<'_>) {
        self.reads.set(self.reads.get() + 1);
        self.seen
            .set(ctx.depend_on_field::<Paired, _, _>(self.field, |value| *value));
    }
}

impl RenderView for ReadsField {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Self::RenderObject {
        self.read(ctx);
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        self.read(ctx);
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for ReadsField {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A render view that names a field of what it reads is updated when that field changes, whether
/// the type stands above it as an inherited view or as a published value.
#[test]
fn a_render_view_that_reads_one_field_follows_a_published_value() {
    let kinds: [fn(Paired) -> BoxedView; 2] =
        [ViewExt::boxed, |paired| PublishesPaired(paired).boxed()];
    for provider in kinds {
        let seen = Rc::new(Cell::new(None));
        let child = ReadsField {
            field: Pair::FIELD_SECOND,
            seen: Rc::clone(&seen),
            reads: Rc::default(),
        }
        .boxed();
        let paired = |second| {
            provider(Paired {
                pair: Pair { first: 0, second },
                child: child.clone(),
            })
        };
        let mut trees = Trees::new();
        trees.declare(vec![paired(1)]);
        trees.build();
        assert_eq!(seen.get(), Some(1));

        trees.declare(vec![paired(2)]);
        trees.build();

        assert_eq!(seen.get(), Some(2));
    }
}

/// A change of one field reaches each element that reads it, past the ones that read another field
/// of the same value.
#[test]
fn a_reader_of_another_field_is_passed_over() {
    let reader = |field| {
        let reads = Rc::new(Cell::new(0));
        let seen = Rc::new(Cell::new(None));
        let view = ReadsField {
            field,
            seen: Rc::clone(&seen),
            reads: Rc::clone(&reads),
        };
        (view.boxed(), seen, reads)
    };
    let (of_first, first_saw, first_reads) = reader(Pair::FIELD_FIRST);
    let (of_second, second_saw, second_reads) = reader(Pair::FIELD_SECOND);
    let child = crate::first_build::Row {
        children: vec![of_first, of_second],
    }
    .boxed();
    let mut trees = Trees::new();
    for second in [1, 2] {
        trees.declare(vec![
            Paired {
                pair: Pair { first: 0, second },
                child: child.clone(),
            }
            .boxed(),
        ]);
        trees.build();
        assert_eq!((first_saw.get(), second_saw.get()), (Some(0), Some(second)));
    }
    assert_eq!((first_reads.get(), second_reads.get()), (1, 2));
}

// ============================================================================
// What a build read
// ============================================================================

/// The `N`th number, published by a view of its own.
struct Number<const N: usize>(u32);

impl<const N: usize> ProvidedValue for Number<N> {
    fn update_should_notify(&self, old: &Self) -> bool {
        self.0 != old.0
    }
}

#[derive(Clone)]
struct PublishesNumber<const N: usize> {
    number: u32,
    child: BoxedView,
}

impl<const N: usize> StatelessView for PublishesNumber<N> {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }

    fn provide(&self, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        values.value(Number::<N>(self.number));
    }
}

impl<const N: usize> View for PublishesNumber<N> {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// Reads the numbers that `reads` names, in that order, and counts its builds.
#[derive(Clone)]
struct ReadsNumbers {
    reads: Vec<usize>,
    builds: Rc<Cell<usize>>,
}

impl StatelessView for ReadsNumbers {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        for number in &self.reads {
            let read = match number {
                0 => ctx.depend_on::<Number<0>, _>(|_| ()),
                1 => ctx.depend_on::<Number<1>, _>(|_| ()),
                _ => ctx.depend_on::<Number<2>, _>(|_| ()),
            };
            assert!(read.is_some());
        }
        crate::first_build::Row::default()
    }
}

impl View for ReadsNumbers {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// An element is woken by what its last build read and by nothing an earlier one did, whichever of
/// its reads came, went or changed places (ADR-0074 §5.5).
///
/// Red-check: keep the reads of an element's earlier build when it builds again (the second row
/// is woken by the number it no longer reads).
/// ```diff
/// src/reactive/ledger.rs
/// -                edge.build = FieldSet::NONE;
/// -                edge.looked.set(Lookups::BUILD, false);
/// -                !edge.lifecycle.is_empty() || !edge.looked.is_empty()
/// +                true
/// ```
#[test]
fn an_element_is_woken_by_what_its_last_build_read() {
    let builds = Rc::new(Cell::new(0));
    let mut numbers = [0; 3];
    let mut trees = Trees::new();
    for reads in [
        vec![0, 1, 2],
        vec![0, 2],
        vec![1],
        vec![2, 1, 0],
        vec![],
        vec![1, 0],
    ] {
        let reader = ReadsNumbers {
            reads: reads.clone(),
            builds: Rc::clone(&builds),
        }
        .boxed();
        let mut show = |numbers: [u32; 3]| {
            let page = PublishesNumber::<0> {
                number: numbers[0],
                child: PublishesNumber::<1> {
                    number: numbers[1],
                    child: PublishesNumber::<2> {
                        number: numbers[2],
                        child: reader.clone(),
                    }
                    .boxed(),
                }
                .boxed(),
            };
            builds.set(0);
            trees.declare(vec![page.boxed()]);
            trees.build();
            builds.get()
        };
        assert_eq!(
            show(numbers),
            1,
            "the reader of {reads:?} replaces the last one"
        );
        for number in 0..3 {
            numbers[number] += 1;
            assert_eq!(
                show(numbers),
                usize::from(reads.contains(&number)),
                "number {number} changed and the element reads {reads:?}"
            );
        }
    }
}

/// Reads a number when its state is created, and in no build.
#[derive(Clone)]
struct ReadsWhenMounted {
    builds: Rc<Cell<usize>>,
}

impl StatefulView for ReadsWhenMounted {
    type State = Self;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let read = ctx.depend_on::<Number<0>, _>(|_| ());
        assert!(read.is_some());
        self.clone()
    }
}

impl ViewState<ReadsWhenMounted> for ReadsWhenMounted {
    fn build(&self, _view: &ReadsWhenMounted, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        crate::first_build::Row::default()
    }
}

impl View for ReadsWhenMounted {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// What an element read when its state was created wakes it however many builds went by without
/// that read (ADR-0074 §5.5).
///
/// Red-check: forget the reads of a lifecycle hook with those of a build.
/// ```diff
/// src/reactive/ledger.rs
///  edge.build = FieldSet::NONE;
/// +            edge.lifecycle = FieldSet::NONE;
/// ```
#[test]
fn what_a_state_read_when_created_wakes_its_element_after_later_builds() {
    let builds = Rc::new(Cell::new(0));
    let reader = || {
        ReadsWhenMounted {
            builds: Rc::clone(&builds),
        }
        .boxed()
    };
    let mut trees = Trees::new();
    let mut show = |number: u32, child: &BoxedView| {
        let child = child.clone();
        builds.set(0);
        trees.declare(vec![PublishesNumber::<0> { number, child }.boxed()]);
        trees.build();
        builds.get()
    };

    let mounted = reader();
    assert_eq!(show(0, &mounted), 1, "it mounts");
    let updated = reader();
    assert_eq!(show(0, &updated), 1, "it builds again and reads nothing");
    assert_eq!(show(1, &updated), 1, "the number its state read changed");
}

/// A view that reads a number or fails, as `does` says, and shows a new copy of `child`.
#[derive(Clone)]
struct ReadsLater {
    does: Rc<Cell<Does>>,
    child: ReadsNumbers,
    builds: Rc<Cell<usize>>,
}

/// What a build of [`ReadsLater`] does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Does {
    Nothing,
    Reads,
    /// Reads, then fails.
    Fails,
}

impl StatelessView for ReadsLater {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        if self.does.get() != Does::Nothing {
            assert!(ctx.depend_on::<Number<0>, _>(|_| ()).is_some());
        }
        assert!(self.does.get() != Does::Fails, "the view cannot build");
        self.child.clone().boxed()
    }
}

impl View for ReadsLater {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// Shows a [`ReadsLater`] over `child` under a published number.
struct ReadsLaterPage {
    trees: Trees,
    does: Rc<Cell<Does>>,
    builds: Rc<Cell<usize>>,
    child: ReadsNumbers,
    view: BoxedView,
}

impl ReadsLaterPage {
    fn new(child: ReadsNumbers) -> Self {
        let (does, builds) = (Rc::new(Cell::new(Does::Nothing)), Rc::new(Cell::new(0)));
        let view = ReadsLater {
            does: Rc::clone(&does),
            child: child.clone(),
            builds: Rc::clone(&builds),
        };
        Self {
            trees: Trees::new(),
            does,
            builds,
            child,
            view: view.boxed(),
        }
    }

    /// Has the next frame offer another copy of the view, whose build `does` that.
    fn offer(&mut self, does: Does) {
        self.does.set(does);
        self.view = ReadsLater {
            does: Rc::clone(&self.does),
            child: self.child.clone(),
            builds: Rc::clone(&self.builds),
        }
        .boxed();
    }

    /// Builds the page with `number`, and answers how often the view was built.
    fn show(&mut self, number: u32) -> usize {
        self.builds.set(0);
        let child = self.view.clone();
        self.trees
            .declare(vec![PublishesNumber::<0> { number, child }.boxed()]);
        self.trees.build();
        self.builds.get()
    }
}

/// A build that failed after its element's first read of a value is tried again when that value
/// changes: the read counts though the build did not finish.
#[test]
fn what_a_failed_build_read_wakes_its_element() {
    let mut page = ReadsLaterPage::new(ReadsNumbers {
        reads: vec![],
        builds: Rc::default(),
    });
    assert_eq!(page.show(0), 1);
    page.offer(Does::Fails);
    assert_eq!(page.show(0), 1, "it fails, and the error view stands");
    assert_eq!(page.trees.owner.take_recovered_panics().len(), 1);

    page.does.set(Does::Reads);

    assert_eq!(page.show(1), 1, "what it read changed");
}

/// The readers of a value are built from the top down when it changes, whichever read it first, so
/// a child that its parent offers another view is not built twice.
#[test]
fn a_reader_above_an_earlier_one_builds_before_it() {
    let child_builds = Rc::new(Cell::new(0));
    let child = ReadsNumbers {
        reads: vec![0],
        builds: Rc::clone(&child_builds),
    };
    let mut page = ReadsLaterPage::new(child);
    page.show(0);
    page.offer(Does::Reads);
    assert_eq!(page.show(0), 1, "the parent reads after its child did");
    child_builds.set(0);

    assert_eq!(page.show(1), 1);

    assert_eq!(child_builds.get(), 1);
}

// ============================================================================
// Lookups are edges of the reactive graph's ledger (ADR-0549 §1, §3)
// ============================================================================

/// Reads `signal` in each build and counts its builds.
#[derive(Clone)]
struct SignalProbe {
    signal: Signal<u32>,
    builds: Rc<Cell<usize>>,
}

impl StatelessView for SignalProbe {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        let _ = self.signal.get(ctx);
        Leaf
    }
}

impl View for SignalProbe {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    /// The same signal and counter is the same view: a parent's rebuild does not build it.
    fn should_skip_rebuild(&self, prev: &Self) -> bool {
        self.signal.slot() == prev.signal.slot() && Rc::ptr_eq(&self.builds, &prev.builds)
    }
}

impl Frames {
    /// The child of `parent` at `slot`.
    fn child(&self, parent: ElementId, slot: usize) -> ElementId {
        self.tree
            .borrow()
            .get(parent)
            .expect("the parent is live")
            .child_ids()[slot]
    }

    fn deactivate(&self, id: ElementId) {
        self.tree
            .borrow_mut()
            .deactivate(id, &mut self.owner.borrow_mut().element_owner_mut());
    }

    fn activate(&self, id: ElementId) {
        self.tree
            .borrow_mut()
            .activate(id, &mut self.owner.borrow_mut().element_owner_mut());
    }
}

/// A reader whose deactivation ended its lookup runs `did_change_dependencies` before the build
/// that follows its activation, and no provider wakes it while it is inactive.
#[test]
fn a_reader_activated_again_runs_did_change_dependencies() {
    for kind in &KINDS {
        let probe = ReaderLog::default();
        let view = |tone| (kind.provider)(tone, Group(vec![(kind.reader)(&probe)]).boxed());
        let frames = Frames::mount(&view(1));
        let group = frames.child(frames.root, 0);
        let reader = frames.child(group, 0);
        assert_eq!(probe.changes.get(), 0, "{}", kind.name);

        frames.deactivate(reader);
        assert_eq!(
            frames.dependents_of(frames.root),
            Some(0),
            "{}: the deactivation ended the lookup",
            kind.name
        );
        frames.activate(reader);
        frames.drain();

        assert_eq!(probe.changes.get(), 1, "{}: the hook ran once", kind.name);
        assert_eq!(
            probe.tone.get(),
            Some(1),
            "{}: the build read again",
            kind.name
        );
        assert_eq!(
            frames.dependents_of(frames.root),
            Some(1),
            "{}: the build looked it up again",
            kind.name
        );
    }
}

/// A signal edge stands through a deactivation: a write wakes the inactive reader, which cannot
/// build, and its activation builds it.
#[test]
fn a_reader_woken_while_inactive_builds_when_it_is_activated() {
    let unmounted = Frames::empty();
    let graph = unmounted.owner.borrow().signal_graph().clone();
    let writer = unmounted.owner.borrow().writer_source();
    let signal = graph.signal(0u32);
    let builds = Rc::new(Cell::new(0));
    let probe = SignalProbe {
        signal,
        builds: Rc::clone(&builds),
    };
    let frames = unmounted.mounted(&Group(vec![probe.boxed()]).boxed());
    let reader = frames.child(frames.root, 0);
    assert_eq!(builds.get(), 1);

    frames.deactivate(reader);
    assert_eq!(graph.readers_of(signal.slot()), [reader], "the edge stands");
    writer.write(|ctx| signal.set(ctx, 1)).expect("live");
    frames.drain();
    assert_eq!(builds.get(), 1, "an inactive reader does not build");

    frames.activate(reader);
    frames.drain();
    assert_eq!(builds.get(), 2, "its activation builds it");
}

/// A change of the types an element publishes wakes the readers below it that looked a provider
/// up, and not a reader of signals alone beside them.
#[test]
fn a_scope_refresh_wakes_the_readers_that_looked_a_provider_up() {
    for (name, publisher) in PUBLISHERS {
        let unmounted = Frames::empty();
        let graph = unmounted.owner.borrow().signal_graph().clone();
        let probe = ReaderLog::default();
        let builds = Rc::new(Cell::new(0));
        let signal_reader = SignalProbe {
            signal: graph.signal(0u32),
            builds: Rc::clone(&builds),
        };
        let view = |published: Published| {
            publisher(
                published,
                Group(vec![
                    reader::<Palette>(&probe),
                    signal_reader.clone().boxed(),
                ])
                .boxed(),
            )
        };
        let frames = unmounted.mounted(&view(Published::palette(1)));
        assert_eq!((probe.changes.get(), builds.get()), (0, 1), "{name}");

        // The palette stays as it was; a density joins the published set.
        frames.update(&view(Published {
            palette: Some(1),
            density: Some(2),
            ..Published::default()
        }));

        assert_eq!(probe.changes.get(), 1, "{name}: the lookup's reader woke");
        assert_eq!(
            builds.get(),
            1,
            "{name}: the reader of a signal alone did not"
        );
    }
}

/// Publishes `tone` from its state to its several children.
#[derive(Clone)]
struct Board {
    tone: u32,
    children: Vec<BoxedView>,
}

struct BoardState;

impl flui_view::StatefulRenderView for Board {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    type State = BoardState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> BoardState {
        BoardState
    }

    fn create_render_object(
        &self,
        _state: &BoardState,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> RenderSizedBox {
        RenderSizedBox::shrink()
    }
}

impl flui_view::RenderViewState<Board> for BoardState {
    fn update_render_object(
        &self,
        _view: &Board,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }

    fn provide(&self, view: &Board, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        values.value(Palette(view.tone));
    }

    fn children(&self, view: &Board, _ctx: &dyn BuildContext) -> flui_view::ChildViews {
        view.children.clone().into()
    }
}

flui_view::impl_stateful_render_view!(Board);

/// Logs its label when it builds; `round` makes each view a new one, which its parent's
/// reconcile queues.
#[derive(Clone)]
struct Sibling {
    label: &'static str,
    round: u32,
    order: Rc<RefCell<Vec<&'static str>>>,
}

impl PartialEq for Sibling {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label && self.round == other.round
    }
}

impl StatelessView for Sibling {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.order.borrow_mut().push(self.label);
        Leaf
    }
}

impl View for Sibling {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn should_skip_rebuild(&self, prev: &Self) -> bool {
        self == prev
    }
}

/// Looks the nearest `K` up in each build and logs its label.
struct OrderedReader<K> {
    round: u32,
    order: Rc<RefCell<Vec<&'static str>>>,
    key: PhantomData<fn() -> K>,
}

impl<K> Clone for OrderedReader<K> {
    fn clone(&self) -> Self {
        Self {
            round: self.round,
            order: Rc::clone(&self.order),
            key: PhantomData,
        }
    }
}

impl<K> PartialEq for OrderedReader<K> {
    fn eq(&self, other: &Self) -> bool {
        self.round == other.round
    }
}

impl<K: Tone> StatelessView for OrderedReader<K> {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.order.borrow_mut().push("reader");
        let _ = ctx.depend_on::<K, _>(Tone::tone);
        Leaf
    }
}

impl<K: Tone> View for OrderedReader<K> {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn should_skip_rebuild(&self, prev: &Self) -> bool {
        self == prev
    }
}

/// A dependent of an element that publishes through `provide` is woken by the fan-out after its
/// provider's reconcile queued its siblings: at its place in child order when the reconcile
/// queued it too, after them when it did not. Over an `InheritedView`, which marks in its
/// parent's reconcile, the dependent builds first, as before (ADR-0549 §1).
#[test]
fn a_provide_change_builds_its_dependents_after_the_siblings_its_reconcile_queued() {
    let order = Rc::new(RefCell::new(Vec::new()));
    let children =
        |round: u32,
         reader_round: u32,
         reader: fn(u32, &Rc<RefCell<Vec<&'static str>>>) -> BoxedView| {
            let sibling = |label| {
                Sibling {
                    label,
                    round,
                    order: Rc::clone(&order),
                }
                .boxed()
            };
            vec![
                sibling("first"),
                reader(reader_round, &order),
                sibling("last"),
            ]
        };
    fn palette_reader(round: u32, order: &Rc<RefCell<Vec<&'static str>>>) -> BoxedView {
        OrderedReader::<Palette> {
            round,
            order: Rc::clone(order),
            key: PhantomData,
        }
        .boxed()
    }
    fn inherit_reader(round: u32, order: &Rc<RefCell<Vec<&'static str>>>) -> BoxedView {
        OrderedReader::<Inherit> {
            round,
            order: Rc::clone(order),
            key: PhantomData,
        }
        .boxed()
    }

    // The reconcile queues the reader with its siblings: child order.
    let board = |tone, round, reader_round| {
        Board {
            tone,
            children: children(round, reader_round, palette_reader),
        }
        .boxed()
    };
    let frames = Frames::mount(&board(1, 0, 0));
    order.borrow_mut().clear();
    frames.update(&board(2, 1, 1));
    assert_eq!(*order.borrow(), ["first", "reader", "last"]);

    // The reconcile leaves the reader: the fan-out queues it after its siblings.
    order.borrow_mut().clear();
    frames.update(&board(3, 2, 1));
    assert_eq!(*order.borrow(), ["first", "last", "reader"]);

    // An `InheritedView` over the same children marks before its own pop.
    let inherited = |tone, round, reader_round| {
        Inherit {
            tone,
            child: Group(children(round, reader_round, inherit_reader)).boxed(),
        }
        .boxed()
    };
    let frames = Frames::mount(&inherited(1, 0, 0));
    order.borrow_mut().clear();
    frames.update(&inherited(2, 1, 1));
    assert_eq!(*order.borrow(), ["reader", "first", "last"]);
}

/// Mints a signal in `provide`, which user code may not do in a build, and publishes a palette,
/// whose source the framework mints there.
#[derive(Clone)]
struct MintsInProvide {
    graph: flui_view::Reactive,
    refused: Rc<Cell<Option<bool>>>,
    child: BoxedView,
}

impl StatelessView for MintsInProvide {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }

    fn provide(&self, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        let refused = matches!(
            self.graph.try_signal(0u32),
            Err(flui_view::SignalError::CreatedDuringBuild { .. })
        );
        self.refused.set(Some(refused));
        values.value(Palette(4));
    }
}

impl View for MintsInProvide {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// The first `provide` that stages a value mints its element's source with the build armed, where
/// a slot user code asks for is refused.
#[test]
fn the_first_provide_of_an_element_mints_its_source_in_the_armed_build() {
    let unmounted = Frames::empty();
    let graph = unmounted.owner.borrow().signal_graph().clone();
    let refused = Rc::new(Cell::new(None));
    let probe = ReaderLog::default();
    let frames = unmounted.mounted(
        &MintsInProvide {
            graph,
            refused: Rc::clone(&refused),
            child: reader::<Palette>(&probe),
        }
        .boxed(),
    );
    assert_eq!(refused.get(), Some(true), "the build was armed");
    assert_eq!(probe.tone.get(), Some(4));
    assert_eq!(
        frames.dependents_of(frames.root),
        Some(1),
        "the reader looked the element's source up"
    );
}

/// Looks the nearest `Inherit` up in `apply_view` alone, and keeps a rebuild handle.
#[derive(Clone)]
struct AppliesView {
    applied: Rc<RefCell<Vec<Option<u32>>>>,
    handle: Rc<RefCell<Option<flui_view::RebuildHandle>>>,
    id: Rc<Cell<Option<ElementId>>>,
}

struct AppliesViewState(AppliesView);

impl StatefulView for AppliesView {
    type State = AppliesViewState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> AppliesViewState {
        *self.handle.borrow_mut() = Some(ctx.rebuild_handle());
        AppliesViewState(self.clone())
    }
}

impl ViewState<AppliesView> for AppliesViewState {
    fn apply_view(&mut self, _view: &AppliesView, ctx: &dyn BuildContext) {
        self.0.id.set(Some(ctx.element_id()));
        let tone = ctx.depend_on::<Inherit, _>(Tone::tone);
        self.0.applied.borrow_mut().push(tone);
    }

    fn build(&self, _view: &AppliesView, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

impl View for AppliesView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }

    fn should_skip_rebuild(&self, prev: &Self) -> bool {
        Rc::ptr_eq(&self.applied, &prev.applied)
    }
}

/// `apply_view` receives the build's own context and runs inside a hook window: what it looks
/// up stands through a build that does not run it, wakes the state when it changes, and ends
/// when its element is deactivated (ADR-0549 §1).
#[test]
fn a_lookup_in_apply_view_stands_until_its_reader_is_deactivated() {
    let applies = AppliesView {
        applied: Rc::default(),
        handle: Rc::default(),
        id: Rc::default(),
    };
    let view = |tone| {
        Inherit {
            tone,
            child: Group(vec![applies.clone().boxed()]).boxed(),
        }
        .boxed()
    };
    let frames = Frames::mount(&view(1));
    let element = applies.id.get().expect("mounted");
    assert_eq!(*applies.applied.borrow(), [Some(1)]);

    // A rebuild through the state's handle runs no `apply_view`, and keeps its lookup.
    applies
        .handle
        .borrow()
        .as_ref()
        .expect("the state took its handle")
        .schedule(RebuildReason::StateChange);
    frames.drain();
    assert_eq!(*applies.applied.borrow(), [Some(1)]);
    assert_eq!(
        frames.owner.borrow().inherited_dependents(frames.root),
        [element]
    );

    // A change of the provider runs `did_change_dependencies` and `apply_view` again.
    frames.update(&view(2));
    assert_eq!(*applies.applied.borrow(), [Some(1), Some(2)]);

    frames.deactivate(element);
    assert_eq!(
        frames.owner.borrow().inherited_dependents(frames.root),
        [] as [ElementId; 0],
        "the deactivation ended the hook's lookup"
    );
}

/// What an [`Asker`] saw: whether its lookup found a provider, its builds and its wakes.
#[derive(Clone, Default)]
struct LookupLog {
    found: Rc<Cell<Option<bool>>>,
    builds: Rc<Cell<usize>>,
    changes: Rc<Cell<usize>>,
}

/// Looks the nearest [`Paired`] up and reads none of its fields: through a closure that asks for
/// none, or through the `Option` alone.
#[derive(Clone)]
struct Asker {
    lookup_log: LookupLog,
    option_alone: bool,
}

struct AskerState(LookupLog);

impl StatefulView for Asker {
    type State = AskerState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> AskerState {
        AskerState(self.lookup_log.clone())
    }
}

impl ViewState<Asker> for AskerState {
    fn did_change_dependencies(&mut self, _ctx: &dyn LifecycleContext) {
        self.0.changes.set(self.0.changes.get() + 1);
    }

    fn build(&self, view: &Asker, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.builds.set(self.0.builds.get() + 1);
        let found = if view.option_alone {
            ctx.depend_on_fields::<Paired, _>(|_| ()).is_some()
        } else {
            ctx.depend_on_fields::<Paired, _>(|fields| {
                let _: &Fields<'_, Pair> = fields;
            })
            .is_some()
        };
        self.0.found.set(Some(found));
        Leaf
    }
}

impl View for Asker {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }

    /// The same probe is the same view: a parent's rebuild does not build it.
    fn should_skip_rebuild(&self, prev: &Self) -> bool {
        Rc::ptr_eq(&self.lookup_log.builds, &prev.lookup_log.builds)
    }
}

/// Publishes a [`Paired`] value while it holds one, and is no provider of it otherwise.
#[derive(Clone)]
struct MaybePaired {
    pair: Option<Pair>,
    child: BoxedView,
}

impl StatelessView for MaybePaired {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }

    fn provide(&self, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        if let Some(pair) = &self.pair {
            values.value(Paired {
                pair: pair.clone(),
                child: self.child.clone(),
            });
        }
    }
}

impl View for MaybePaired {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// A lookup that reads no field of an inherited view's data is an edge with no field: a change
/// of a field wakes it not, and what moves the lookup does: an element between it and its
/// provider that starts publishing the type, and its own deactivation where no provider stands.
#[test]
fn a_lookup_that_reads_no_field_is_woken_when_what_it_finds_moves() {
    let closure = LookupLog::default();
    let option = LookupLog::default();
    let readers = Group(vec![
        Asker {
            lookup_log: closure.clone(),
            option_alone: false,
        }
        .boxed(),
        Asker {
            lookup_log: option.clone(),
            option_alone: true,
        }
        .boxed(),
    ])
    .boxed();
    let view = |first, between: Option<Pair>| {
        Paired {
            pair: Pair { first, second: 0 },
            child: MaybePaired {
                pair: between,
                child: readers.clone(),
            }
            .boxed(),
        }
        .boxed()
    };
    let seen = |lookup_log: &LookupLog| {
        (
            lookup_log.found.get(),
            lookup_log.builds.get(),
            lookup_log.changes.get(),
        )
    };
    let frames = Frames::mount(&view(0, None));
    for lookup_log in [&closure, &option] {
        assert_eq!(
            seen(lookup_log),
            (Some(true), 1, 0),
            "both found the provider"
        );
    }

    frames.update(&view(1, None));
    for lookup_log in [&closure, &option] {
        assert_eq!(
            seen(lookup_log),
            (Some(true), 1, 0),
            "a field change wakes neither"
        );
    }

    let between = Pair {
        first: 2,
        second: 2,
    };
    frames.update(&view(1, Some(between)));
    for lookup_log in [&closure, &option] {
        assert_eq!(
            seen(lookup_log),
            (Some(true), 2, 1),
            "an element between them that starts publishing the type wakes both"
        );
    }

    // Where no provider stands, the lookups found none; deactivation ends them.
    let unprovided = Frames::mount(&readers);
    for (slot, asked) in [&closure, &option].into_iter().enumerate() {
        assert_eq!(seen(asked), (Some(false), 3, 1), "found no provider");
        let reader = unprovided.child(unprovided.root, slot);
        unprovided.deactivate(reader);
        unprovided.activate(reader);
        unprovided.drain();
        assert_eq!(
            seen(asked),
            (Some(false), 4, 2),
            "its activation runs `did_change_dependencies` and builds it"
        );
    }
}

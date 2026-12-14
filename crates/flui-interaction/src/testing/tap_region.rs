//! [`ScriptedTapRegion`], a [`TapRegionCell`] whose answers a test sets and which records
//! what the binding tells it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use crate::pointer::{
    HitMetadata, HitTestEntry, RenderId, TapPhase, TapRegionCell, TapRegionEvent, TapRegionGroup,
    TapRegionId, TapRegionMember, TapRegionRegistration, TapRegionRegistry, TapSide,
};

/// What a [`ScriptedTapRegion`] runs when it is told an event.
type DeliverHook = Rc<dyn Fn(&TapRegionEvent, TapSide)>;

/// A tap region with no render tree: a test sets its group, its consume flag and whether it
/// is live, puts its [`mark`](Self::mark) on a hit path by hand, and reads what it heard.
pub struct ScriptedTapRegion {
    registration: RefCell<Option<TapRegionRegistration>>,
    id: TapRegionId,
    group: Cell<TapRegionGroup>,
    consumes: Cell<bool>,
    live: Cell<bool>,
    render_id: Cell<Option<RenderId>>,
    hidden_by: RefCell<Vec<RenderId>>,
    heard: RefCell<Vec<(TapRegionEvent, TapSide)>>,
    on_deliver: RefCell<Option<DeliverHook>>,
}

impl std::fmt::Debug for ScriptedTapRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedTapRegion")
            .field("id", &self.id)
            .field("heard", &self.heard.borrow().len())
            .finish_non_exhaustive()
    }
}

impl ScriptedTapRegion {
    /// A live region in a group of its own, registered in `registry`.
    ///
    /// # Panics
    ///
    /// When `registry` has issued every region or group identity.
    #[must_use]
    pub fn register(registry: &Rc<TapRegionRegistry>) -> Rc<Self> {
        let group = registry
            .mint_group()
            .expect("a test registry has group identities left");
        Self::register_in(registry, group)
    }

    /// A live region in `group`, registered in `registry`.
    ///
    /// # Panics
    ///
    /// When `registry` has issued every region identity.
    #[must_use]
    pub fn register_in(registry: &Rc<TapRegionRegistry>, group: TapRegionGroup) -> Rc<Self> {
        Rc::new_cyclic(|this| {
            let cell: std::rc::Weak<dyn TapRegionCell> = this.clone();
            let registration = registry
                .register(cell)
                .expect("a test registry has region identities left");
            Self {
                id: registration.id(),
                registration: RefCell::new(Some(registration)),
                group: Cell::new(group),
                consumes: Cell::new(false),
                live: Cell::new(true),
                render_id: Cell::new(None),
                hidden_by: RefCell::new(Vec::new()),
                heard: RefCell::new(Vec::new()),
                on_deliver: RefCell::new(None),
            }
        })
    }

    /// The region's identity.
    #[must_use]
    pub fn id(&self) -> TapRegionId {
        self.id
    }

    /// The metadata its render object would put on a hit entry.
    #[must_use]
    pub fn mark(&self) -> HitMetadata {
        HitMetadata::new(TapRegionMember::new(self.id))
    }

    /// A hit entry for `target` that carries the region's mark.
    #[must_use]
    pub fn entry(&self, target: RenderId) -> HitTestEntry {
        HitTestEntry::new(target).metadata(self.mark())
    }

    /// Moves the region to `group`.
    pub fn set_group(&self, group: TapRegionGroup) {
        self.group.set(group);
    }

    /// Whether a contact whose down is outside the region is held.
    pub fn set_consumes_outside(&self, consumes: bool) {
        self.consumes.set(consumes);
    }

    /// Whether the window shows the region.
    pub fn set_live(&self, live: bool) {
        self.live.set(live);
    }

    /// The region's render object.
    pub fn set_render_id(&self, id: Option<RenderId>) {
        self.render_id.set(id);
    }

    /// The region is drawn under `scope`: a down whose path passes it does not reach the
    /// region.
    pub fn hide_under(&self, scope: RenderId) {
        self.hidden_by.borrow_mut().push(scope);
    }

    /// Runs `hook` after recording each event it is told.
    pub fn on_deliver(&self, hook: impl Fn(&TapRegionEvent, TapSide) + 'static) {
        *self.on_deliver.borrow_mut() = Some(Rc::new(hook));
    }

    /// Removes the region from its registry.
    pub fn unregister(&self) {
        let registration = self.registration.borrow_mut().take();
        drop(registration);
    }

    /// Everything it heard, in order.
    #[must_use]
    pub fn heard(&self) -> Vec<(TapRegionEvent, TapSide)> {
        self.heard.borrow().clone()
    }

    /// The phases it heard, each with its side, in order.
    #[must_use]
    pub fn phases(&self) -> Vec<(TapPhase, TapSide)> {
        self.heard
            .borrow()
            .iter()
            .map(|(event, side)| (event.phase, *side))
            .collect()
    }

    /// Forgets what it heard.
    pub fn clear(&self) {
        self.heard.borrow_mut().clear();
    }
}

impl TapRegionCell for ScriptedTapRegion {
    fn group(&self) -> TapRegionGroup {
        self.group.get()
    }

    fn consumes_outside(&self) -> bool {
        self.consumes.get()
    }

    fn render_id(&self) -> Option<RenderId> {
        self.render_id.get()
    }

    fn is_live(&self, scopes: &[RenderId]) -> bool {
        self.live.get()
            && !scopes
                .iter()
                .any(|scope| self.hidden_by.borrow().contains(scope))
    }

    fn deliver(&self, event: &TapRegionEvent, side: TapSide) {
        self.heard.borrow_mut().push((*event, side));
        let hook = self.on_deliver.borrow().clone();
        if let Some(hook) = hook {
            hook(event, side);
        }
    }
}

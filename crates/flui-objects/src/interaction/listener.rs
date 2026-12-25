//! `RenderListener`: an area whose hit entry carries the handlers of its owner.

use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::HitTestBehavior;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Targets, Through};

/// Puts [`Targets`] on its entry of a hit path, so the events over it reach the handlers its
/// owner registered in the interaction lane. The layout and the paint are the child's; without a
/// child it takes all the room it is given.
///
/// ```
/// use flui_interaction::pointer::HitTestBehavior;
/// use flui_objects::RenderListener;
///
/// let listener = RenderListener::new(HitTestBehavior::Opaque).with_claims_presses(true);
/// assert!(listener.targets().pointer.is_none());
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderListener {
    #[affects(by = asked_at_each_hit)]
    targets: Targets,
    #[affects(none)]
    behavior: HitTestBehavior,
    /// The paint collects the input regions of the window again.
    #[affects(paint)]
    claims_presses: bool,
}

fn asked_at_each_hit(_: &Targets, _: &Targets) -> RenderUpdateImpact {
    RenderUpdateImpact::NONE
}

impl RenderListener {
    /// An area that is hit as `behavior` says and carries nothing yet.
    #[must_use]
    pub const fn new(behavior: HitTestBehavior) -> Self {
        Self {
            targets: Targets::NONE,
            behavior,
            claims_presses: false,
        }
    }

    /// The same, carrying `targets`.
    #[must_use]
    pub fn with_targets(mut self, targets: Targets) -> Self {
        self.targets = targets;
        self
    }

    /// The same; `claims` says whether a press on it is the application's inside an area that
    /// moves the window (ADR-0286).
    #[must_use]
    pub const fn with_claims_presses(mut self, claims: bool) -> Self {
        self.claims_presses = claims;
        self
    }

    /// What its hit entry carries.
    #[must_use]
    pub const fn targets(&self) -> &Targets {
        &self.targets
    }

    /// How it is hit where its child is not.
    #[must_use]
    pub const fn behavior(&self) -> HitTestBehavior {
        self.behavior
    }

    /// Whether a press on it is the application's inside an area that moves the window.
    #[must_use]
    pub const fn claims_presses(&self) -> bool {
        self.claims_presses
    }
}

impl Render for RenderListener {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .fills_without_child()
        .hit(|listener| Hit::behind_child(listener.behavior))
        .targets(|listener| listener.targets.clone())
        .claims_presses(|listener| listener.claims_presses);
}

impl Inspect for RenderListener {
    fn kind(&self) -> &'static str {
        "RenderListener"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("has_target", &self.targets.pointer.is_some())
            .default(&false);
        out.field("has_scroll_target", &self.targets.scroll.is_some())
            .default(&false);
        out.field("has_pan_zoom_target", &self.targets.pan_zoom.is_some())
            .default(&false);
        out.field("has_smart_zoom_target", &self.targets.smart_zoom.is_some())
            .default(&false);
        out.field("behavior", &self.behavior);
        out.field("claims_presses", &self.claims_presses)
            .default(&false);
    }
}

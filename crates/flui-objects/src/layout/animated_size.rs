//! `RenderAnimatedSize`: a box that moves to the size of its child whenever that changes, and cuts
//! the child meanwhile.
//!
//! The box shows a size of its own, which a [`SizeMotion`] runs and the view that made the box owns.
//! The layout only reads it: it answers the size to show, and proposes the run a change of the child
//! needs ([`LayoutContext::propose`](flui_rendering::layout::LayoutContext::propose)). The motion
//! starts it once the layout of the frame has ended, however often the body ran, and each tick then
//! lays the box out again (ADR-0013). The size itself is what moves, not a progress between two: a
//! resize in flight that is given another target keeps its velocity, and a spring may overshoot.
//!
//! One change of the child is moved to. A child that changes again in the very next layout is
//! animated by somebody else, so the box follows it without a motion of its own until it rests
//! ([`Phase`]).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_animation::{
    AnimatedValue, AnimatedValueView, AnimationError, AnimationRegistrationError,
    AnimationRegistry, AnimationRunFuture, MotionSpec,
};
use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Decides, Hooks, Kept, KidsOf, LayoutContext, One, Render, RenderConfig, Room,
    Tracked, Verdict,
};
use flui_rendering::protocol::BoxProtocol;

use super::shifted_box::aligned_offset;
use crate::proxy::clip::behavior_change;
use crate::shown::clip_to_box;

/// The size an animated box shows, owned by the view that made the box.
///
/// The owner binds it to a frame registry and disposes it; the box asks it to move through a
/// [`SizeMotionHandle`]. Dropping the owner ends the run and releases its registration.
pub struct SizeMotion {
    shared: Rc<SharedSize>,
    handle: SizeMotionHandle,
}

/// What a [`RenderAnimatedSize`] reads its size from and asks for a resize.
///
/// It does not keep the motion alive. A box whose motion is gone keeps the last size it showed.
#[derive(Clone)]
pub struct SizeMotionHandle(Rc<Mover>);

/// Two handles are equal when they are of one motion.
impl PartialEq for SizeMotionHandle {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

struct Mover {
    shared: Weak<SharedSize>,
    view: Rc<AnimatedValueView<Size>>,
}

/// What a layout asks of the motion.
enum Resize {
    /// To run by `motion` to the size `to`: from where a run in flight is, with its velocity, or
    /// else from the size `from`.
    Move {
        from: Size,
        to: Size,
        motion: MotionSpec,
    },
    /// To stop at a size.
    Stop(Size),
}

/// How a resize asked for now would go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// By its motion, frame by frame.
    Runs,
    /// To its end at once: nothing ticks the motion.
    Lands,
    /// Not at all: the motion is gone.
    Gone,
}

/// A registry move asked for while the value was out: to `animation_registry`, or to no registry at
/// all.
struct DeferredRebind {
    animation_registry: Option<AnimationRegistry>,
}

/// The value is taken out of its slot for each call into it, so no `RefCell` borrow is held while it
/// notifies listeners. A call that arrives while the slot is empty (from one of those listeners) is
/// refused; a disposal arriving then is applied when the value returns.
struct SharedSize {
    value: RefCell<Option<AnimatedValue<Size>>>,
    disposed: Cell<bool>,
    is_registered: Cell<bool>,
    on_complete: RefCell<Option<Rc<dyn Fn()>>>,
    /// A registry move asked for while the value was out, applied when it returns.
    rebind_to: RefCell<Option<DeferredRebind>>,
}

/// Returns a taken-out value to its slot when the call ends, also when an application's curve
/// unwinds out of it.
struct ValueOut<'a> {
    shared: &'a SharedSize,
    value: Option<AnimatedValue<Size>>,
}

impl Drop for ValueOut<'_> {
    fn drop(&mut self) {
        let Some(mut value) = self.value.take() else {
            return;
        };
        // A rebind can reenter through the waker with a disposal or a newer
        // move, so both are rechecked until nothing new arrives.
        let mut refused = Vec::new();
        loop {
            if self.shared.disposed.get() {
                value.dispose();
                break;
            }
            if std::thread::panicking() {
                break;
            }
            let moved = self.shared.rebind_to.borrow_mut().take();
            let Some(moved) = moved else { break };
            if let Err(error) = self
                .shared
                .bind(&mut value, moved.animation_registry.as_ref())
            {
                refused.push(error);
            }
        }
        let displaced = self.shared.value.borrow_mut().replace(value);
        debug_assert!(
            displaced.is_none(),
            "BUG: the slot of the size was refilled"
        );
        drop(displaced);
        // Diagnostics run once the value is back: a subscriber that panics
        // must not unwind past its restoration.
        for error in refused {
            tracing::error!(%error, "AnimatedSize lost its frame registry");
        }
    }
}

impl SharedSize {
    fn with_value<R>(&self, call: impl FnOnce(&mut AnimatedValue<Size>) -> R) -> Option<R> {
        if self.disposed.get() {
            return None;
        }
        let value = self.value.borrow_mut().take()?;
        let mut out = ValueOut {
            shared: self,
            value: Some(value),
        };
        Some(call(
            out.value
                .as_mut()
                .expect("BUG: the value is out for this call"),
        ))
    }

    fn bind(
        &self,
        value: &mut AnimatedValue<Size>,
        animation_registry: Option<&AnimationRegistry>,
    ) -> Result<(), AnimationRegistrationError> {
        let bound = value.rebind(animation_registry);
        self.is_registered
            .set(bound.is_ok() && animation_registry.is_some());
        bound
    }

    /// Does what a layout asked for.
    fn resize(self: &Rc<Self>, asked: Resize) -> Verdict {
        let is_stop = matches!(asked, Resize::Stop(_));
        let run = self.with_value(|value| match asked {
            Resize::Stop(at) => {
                if value.is_settled() && value.value() == at {
                    return Ok(None);
                }
                value.snap_to(at).map(|()| None)
            }
            Resize::Move { from, to, motion } => start(value, from, to, motion),
        });
        match run {
            Some(Ok(run)) => {
                if let Some(run) = run {
                    self.track(&run);
                }
                Verdict::Taken
            }
            Some(Err(error)) => {
                tracing::warn!(%error, "AnimatedSize refused a resize");
                Verdict::Again
            }
            // A motion that is gone runs no more.
            None if is_stop && self.disposed.get() => Verdict::Taken,
            None => Verdict::Again,
        }
    }

    /// Reports a completed run to the owner's completion hook. A run
    /// replaced by another resolves canceled and reports nothing.
    fn track(self: &Rc<Self>, run: &AnimationRunFuture) {
        let shared = Rc::downgrade(self);
        run.when_complete_or_cancel(move |outcome| {
            if outcome.is_err() {
                return;
            }
            let hook = shared
                .upgrade()
                .and_then(|shared| shared.on_complete.borrow().clone());
            if let Some(hook) = hook {
                hook();
            }
        });
    }
}

/// Runs `value` to `to` by `motion`, and answers the run, if that takes one.
fn start(
    value: &mut AnimatedValue<Size>,
    from: Size,
    to: Size,
    motion: MotionSpec,
) -> Result<Option<AnimationRunFuture>, AnimationError> {
    let is_moving = !value.is_settled();
    if *value.target() == to && (is_moving || from == to) {
        // The same size by another motion.
        let run = value.set_motion(motion)?;
        return Ok(is_moving.then_some(run));
    }
    // The box shows sizes the value never ran to, such as its first.
    if !is_moving && value.value() != from {
        value.snap_to(from)?;
    }
    value.retarget(to, motion).map(Some)
}

impl SizeMotion {
    /// A motion at rest, registered with `animation_registry` where one is given. Without a
    /// registry a resize lands at once.
    #[must_use]
    pub fn new(animation_registry: Option<&AnimationRegistry>) -> Self {
        // Each resize brings its own motion.
        let value = AnimatedValue::builder(Size::ZERO, MotionSpec::default())
            .debug_label("AnimatedSize")
            .build_on(animation_registry)
            .expect("BUG: a zero size is finite");
        let view = Rc::new(value.animation());
        let shared = Rc::new(SharedSize {
            value: RefCell::new(Some(value)),
            disposed: Cell::new(false),
            is_registered: Cell::new(animation_registry.is_some()),
            on_complete: RefCell::new(None),
            rebind_to: RefCell::new(None),
        });
        let handle = SizeMotionHandle(Rc::new(Mover {
            shared: Rc::downgrade(&shared),
            view,
        }));
        Self { shared, handle }
    }

    /// The handle the box is given.
    #[must_use]
    pub fn handle(&self) -> SizeMotionHandle {
        self.handle.clone()
    }

    /// Calls `hook` each time a resize run completes; a run replaced by another does not complete.
    pub fn set_on_complete(&mut self, hook: Option<Rc<dyn Fn()>>) {
        let previous = self.shared.on_complete.replace(hook);
        drop(previous);
    }

    /// Moves the registration to `animation_registry`, keeping the run in flight. The next resize
    /// goes by it.
    ///
    /// # Errors
    /// Returns registration exhaustion after releasing the old seat. Returns
    /// [`AnimationRegistrationError::Closed`] when `animation_registry`'s presentation has closed.
    pub fn rebind(
        &mut self,
        animation_registry: Option<&AnimationRegistry>,
    ) -> Result<(), AnimationRegistrationError> {
        let shared = &self.shared;
        if let Some(result) = shared.with_value(|value| shared.bind(value, animation_registry)) {
            return result;
        }
        // The value is out for a call that is notifying: the move happens
        // when it returns, not never.
        if !self.shared.disposed.get() {
            *self.shared.rebind_to.borrow_mut() = Some(DeferredRebind {
                animation_registry: animation_registry.cloned(),
            });
        }
        Ok(())
    }

    /// Ends the run and releases the registration. Idempotent; the last shown size stays readable
    /// through every handle.
    pub fn dispose(&mut self) {
        // While the slot is empty, the call that took the value disposes it on return.
        let _ = self.shared.with_value(AnimatedValue::dispose);
        self.shared.disposed.set(true);
    }
}

impl std::fmt::Debug for SizeMotion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SizeMotion")
            .field("disposed", &self.shared.disposed.get())
            .finish_non_exhaustive()
    }
}

impl SizeMotionHandle {
    fn reach(&self) -> Reach {
        match self.0.shared.upgrade() {
            Some(shared) if shared.disposed.get() => Reach::Gone,
            Some(shared) if shared.is_registered.get() => Reach::Runs,
            Some(_) => Reach::Lands,
            None => Reach::Gone,
        }
    }
}

impl std::fmt::Debug for SizeMotionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SizeMotionHandle")
            .field("view", &self.0.view)
            .field("reach", &self.reach())
            .finish_non_exhaustive()
    }
}

impl Decides<Resize> for Mover {
    fn decide(&self, asked: Resize) -> Verdict {
        match self.shared.upgrade() {
            Some(shared) => shared.resize(asked),
            None if matches!(asked, Resize::Stop(_)) => Verdict::Taken,
            None => Verdict::Again,
        }
    }
}

/// How the box took the last sizes of its child.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Inspect)]
pub enum Phase {
    /// It follows no child yet, and takes the size of the first without a motion.
    #[default]
    Start,
    /// The child rests: the box has its size, or is on its way there.
    Stable,
    /// The child changed in the last layout, and the box began to move.
    Changed,
    /// The child changed in the last two layouts at least, and the box has its size at once.
    Unstable,
}

/// What the box remembers from frame to frame. Named by no public path.
#[derive(Debug, Default, PartialEq)]
pub struct Following {
    state: Phase,
    /// The size of the child the box last followed.
    target: Size,
    /// The motion by which the box was last sent to `target`. While there is one the box shows the
    /// size of its [`SizeMotion`], which stays at `target` once it is there.
    run: Option<MotionSpec>,
}

impl Inspect for Following {
    fn kind(&self) -> &'static str {
        "Following"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("state", &self.state);
    }
}

/// A box that moves to the size of its child whenever that changes, by a [`MotionSpec`].
///
/// The first child is shown at its size at once. While the box is on its way the child, laid out in
/// the room of the box, is aligned in it and cut by a [`Clip`] where it leaves it. In a room of one
/// size there is nothing to move to, and the box forgets what it followed; so it does without a
/// child. A question about the size of its content is answered with the child's own.
#[derive(Debug, RenderConfig)]
#[remembers(Following)]
pub struct RenderAnimatedSize {
    #[affects(layout)]
    size: Tracked<Size>,
    #[affects(none)]
    handle: SizeMotionHandle,
    /// As it was when the box was made, so that an update to another lays it out. A layout asks the
    /// handle.
    #[affects(layout)]
    reach: Reach,
    #[affects(layout)]
    motion: MotionSpec,
    #[affects(layout)]
    alignment: Alignment,
    #[affects(by = behavior_change)]
    clip_behavior: Clip,
}

impl RenderAnimatedSize {
    /// A box that shows the size of `size` and moves it by `motion`, with the child at the centre and
    /// cut where it leaves the box ([`Clip::HardEdge`]).
    #[must_use]
    pub fn new(size: SizeMotionHandle, motion: MotionSpec) -> Self {
        Self {
            size: Tracked::new(Rc::clone(&size.0.view) as Rc<_>),
            reach: size.reach(),
            handle: size,
            motion,
            alignment: Alignment::CENTER,
            clip_behavior: Clip::HardEdge,
        }
    }

    /// Where the child lies in a box of another size.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// How a child that leaves the box is cut.
    #[must_use]
    pub const fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Where the child lies in a box of another size.
    #[must_use]
    pub const fn alignment(&self) -> Alignment {
        self.alignment
    }

    /// How a child that leaves the box is cut.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// The size the box shows now.
    fn shown(&self, following: &Following) -> Size {
        if following.run.is_some() {
            *self.size.value()
        } else {
            following.target
        }
    }

    /// Follows a child that takes the size `child`, and answers the size to show.
    fn follow(&self, child: Size, cx: &mut LayoutContext<'_, Self>) -> RenderResult<Size> {
        let before = cx.memory();
        let shown = self.shown(before);
        // Asked of the motion itself: its owner may let it go without a word to the box.
        if self.handle.reach() == Reach::Gone {
            return Ok(shown);
        }
        let has_changed = before.target != child;
        match before.state {
            Phase::Start => {
                self.rest(Phase::Stable, child, cx)?;
                Ok(child)
            }
            Phase::Changed | Phase::Unstable if has_changed => {
                if before.run.is_some() {
                    cx.propose(&self.handle.0, Resize::Stop(child))?;
                }
                cx.remember(Following {
                    state: Phase::Unstable,
                    target: child,
                    run: None,
                });
                Ok(child)
            }
            Phase::Stable if has_changed => self.go(shown, child, cx),
            // On its way by another motion than it is given now.
            _ if before.run.as_ref().is_some_and(|run| *run != self.motion) => {
                self.go(shown, child, cx)
            }
            _ => {
                cx.remember_settled(Following {
                    state: Phase::Stable,
                    target: child,
                    run: before.run.clone(),
                });
                Ok(shown)
            }
        }
    }

    /// Sends the box, which is `shown` large, to the size `to`, and answers the size to show.
    fn go(&self, shown: Size, to: Size, cx: &mut LayoutContext<'_, Self>) -> RenderResult<Size> {
        let resize = Resize::Move {
            from: shown,
            to,
            motion: self.motion.clone(),
        };
        cx.propose(&self.handle.0, resize)?;
        if self.handle.reach() == Reach::Lands || self.motion.is_immediate() {
            cx.remember_settled(Following {
                state: Phase::Stable,
                target: to,
                run: None,
            });
            return Ok(to);
        }
        let state = if cx.memory().target == to {
            Phase::Stable
        } else {
            Phase::Changed
        };
        cx.remember(Following {
            state,
            target: to,
            run: Some(self.motion.clone()),
        });
        Ok(shown)
    }

    /// Ends whatever run there is, with the box at `size`.
    fn rest(&self, state: Phase, size: Size, cx: &mut LayoutContext<'_, Self>) -> RenderResult<()> {
        if cx.memory().run.is_some() {
            cx.propose(&self.handle.0, Resize::Stop(size))?;
        }
        cx.remember_settled(Following {
            state,
            target: size,
            run: None,
        });
        Ok(())
    }
}

impl Inspect for RenderAnimatedSize {
    fn kind(&self) -> &'static str {
        "RenderAnimatedSize"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("alignment", &self.alignment).unit(Unit::Fraction);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl Render for RenderAnimatedSize {
    type Children = One<BoxProtocol, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| clip_to_box(shown.size, shown.node.clip_behavior, shown.overflows()));
}

impl BoxLayout for RenderAnimatedSize {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let least = room.clamp(Size::ZERO);
        let Some(child) = child else {
            self.rest(Phase::Start, least, cx)?;
            return Ok(least);
        };
        let child = child.layout(room)?;
        let content = child.size();
        let shown = if room.is_content() {
            content
        } else if room.is_tight() {
            self.rest(Phase::Start, least, cx)?;
            least
        } else if child.is_sound() {
            self.follow(content, cx)?
        } else {
            self.shown(cx.memory())
        };
        let size = room.clamp(shown);
        child.place(aligned_offset(self.alignment, size, content));
        Ok(size)
    }
}

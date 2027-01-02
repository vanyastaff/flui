//! [`Tip`]: when the tooltip of one view shows, and the overlay entry it shows in.
//!
//! Everything that happens to the view changes one of the [`Reasons`] and calls
//! [`Tip::reconsider`], which alone opens, waits and closes. So no order of events leaves a tip
//! that nothing holds open, or a wait that nothing asked for.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::panic::FirstPanic;
use flui_interaction::focus::{FocusManager, FocusNode, GlobalKeyRegistration, KeyEventResult};
use flui_layer::LayerLink;
use flui_objects::SubtreeAnchor;
use flui_platform::input::keyboard::{ImeComposition, Key, KeyState, NamedKey};
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::{AsyncDriver, Instant, TaskToken, TimerHandle};
use flui_view::BoxedView;
use flui_view::prelude::*;

use super::{TooltipLook, layer};
use crate::overlay::{InsertPosition, OverlayEntry, OverlayHandle};
use crate::popup_menu::{rect_in_overlay, rect_in_root};

/// How long a tip stays once the pointer left, so that it can go over to the tip itself (WCAG
/// 1.4.13, "hoverable"). Flutter's `RawTooltip.dismissDelay`.
const WAY_TO_THE_TIP: Duration = Duration::from_millis(100);
/// How long after one tip closed the next shows without a wait: the user reads along a toolbar.
const STILL_READING: Duration = Duration::from_millis(300);

/// Why the tip is to show. It does while one of them holds, unless the user sent it away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Reasons {
    /// The pointer is over the view.
    pub(super) hovered: bool,
    /// The pointer is over the tip.
    pub(super) reading: bool,
    /// The keyboard or assistive technology brought the focus into the view.
    pub(super) focused: bool,
    /// A finger rests on the view, or assistive technology asked for the tip.
    pub(super) held: bool,
}

impl Reasons {
    /// Those that are not in `others`.
    const fn without(self, others: Self) -> Self {
        Self {
            hovered: self.hovered && !others.hovered,
            reading: self.reading && !others.reading,
            focused: self.focused && !others.focused,
            held: self.held && !others.held,
        }
    }

    /// Those that wait for nothing: the user has already gone to the view.
    const fn at_once(self) -> bool {
        self.focused || self.held
    }
}

/// What a tip needs of the presentation its view is mounted in.
pub(super) struct Site {
    pub(super) overlay: Option<OverlayHandle>,
    pub(super) pipeline: Option<PipelineCell>,
    pub(super) focus: Rc<FocusManager>,
    /// `None` in a tree no runtime drives: nothing is waited for there.
    pub(super) clock: Option<(AsyncDriver, TimerHandle)>,
}

/// What the tip says and how, as of the last build of its view.
#[derive(Clone)]
pub(super) struct TipText {
    pub(super) message: Rc<str>,
    pub(super) look: TooltipLook,
    pub(super) direction: TextDirection,
    /// How long the pointer rests on the view before the tip shows.
    pub(super) hover_delay: Duration,
    /// How long the tip stays once the finger that held the view lifted.
    pub(super) reading_time: Duration,
}

struct ShownTip {
    /// Where it stands, whatever the view sees above it now.
    overlay: OverlayHandle,
    entry: OverlayEntry,
    /// Hears Escape before the focused view does.
    _escape: Option<GlobalKeyRegistration>,
}

/// What a wait ends in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Then {
    Show,
    Hide,
}

/// The tooltip of one mounted view.
pub(super) struct Tip {
    this: Weak<Tip>,
    /// The leader around the view, which the tip follows.
    pub(super) link: LayerLink,
    pub(super) target: SubtreeAnchor,
    pub(super) site: RefCell<Option<Site>>,
    pub(super) tip_text: RefCell<TipText>,
    reasons: Cell<Reasons>,
    /// The reasons that held when the user sent the tip away or pressed the view. Each counts again
    /// once it has ended.
    dismissed: Cell<Reasons>,
    /// The tip of a view around this one, which keeps back while this one has the pointer or the
    /// focus.
    around: RefCell<Weak<Tip>>,
    /// Tips of views inside this one that have the pointer, and that have the focus.
    covered: [Cell<usize>; 2],
    /// Whether this one has the pointer, and the focus, of the tip around it.
    taken: Cell<[bool; 2]>,
    wait: RefCell<Option<(Then, TaskToken)>>,
    shown_tip: RefCell<Option<ShownTip>>,
}

impl Tip {
    pub(super) fn new(tip_text: TipText) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            this: Weak::clone(this),
            link: LayerLink::new(),
            target: SubtreeAnchor::new(),
            site: RefCell::new(None),
            tip_text: RefCell::new(tip_text),
            reasons: Cell::default(),
            dismissed: Cell::default(),
            around: RefCell::new(Weak::new()),
            covered: Default::default(),
            taken: Cell::default(),
            wait: RefCell::new(None),
            shown_tip: RefCell::new(None),
        })
    }

    /// The tip of the nearest view around this one that has a tooltip too.
    pub(super) fn inside(&self, around: Option<Weak<Tip>>) {
        let around = around.unwrap_or_default();
        let before = self.around.replace(Weak::clone(&around));
        if Weak::ptr_eq(&before, &around) {
            return;
        }
        for (axis, has) in self.taken.get().into_iter().enumerate() {
            if has {
                before.upgrade().inspect(|tip| tip.let_go(axis));
                around.upgrade().inspect(|tip| tip.cover(axis, true));
            }
        }
    }

    /// Changes why the tip is to show.
    pub(super) fn because(&self, change: impl FnOnce(&mut Reasons)) {
        let before = self.reasons.get();
        let mut now = before;
        change(&mut now);
        if now == before {
            return;
        }
        self.reasons.set(now);
        self.forget_ended();
        // The view around keeps back first, so only one of the two begins to wait.
        self.take_over(Self::cover);
        self.reconsider(before);
    }

    /// Takes the pointer and the focus over from the view around, or gives them back: a tip that
    /// says nothing leaves them to it. `change` tells the view around of each that changed hands.
    fn take_over(&self, change: impl Fn(&Self, usize, bool)) {
        let (reasons, speaks) = (
            self.reasons.get(),
            !self.tip_text.borrow().message.is_empty(),
        );
        let now = [reasons.hovered && speaks, reasons.focused && speaks];
        let before = self.taken.replace(now);
        let Some(around) = self.around() else {
            return;
        };
        for (axis, (now, before)) in now.into_iter().zip(before).enumerate() {
            if now != before {
                change(&around, axis, now);
            }
        }
    }

    /// A reason that ended is dismissed no more.
    fn forget_ended(&self) {
        let dismissed = self.dismissed.get();
        let ended = dismissed.without(self.reasons.get());
        self.dismissed.set(dismissed.without(ended));
    }

    /// The node that has the focus in the presentation of the view.
    pub(super) fn primary_focus(&self) -> Option<Rc<FocusNode>> {
        self.site.borrow().as_ref()?.focus.primary_focus()
    }

    /// Whether there is anywhere to show the tip.
    pub(super) fn has_overlay(&self) -> bool {
        (self.site.borrow().as_ref()).is_some_and(|site| site.overlay.is_some())
    }

    fn around(&self) -> Option<Rc<Tip>> {
        self.around.borrow().upgrade()
    }

    /// A view inside this one took the pointer (`0`) or the focus (`1`), or let it go.
    fn cover(&self, axis: usize, covers: bool) {
        let count = &self.covered[axis];
        count.set(if covers {
            count.get().saturating_add(1)
        } else {
            count.get().saturating_sub(1)
        });
        self.reconsider(self.reasons.get());
    }

    /// [`Self::cover`] ends as the view inside goes away, which is in the middle of a build: the tip
    /// waits, also where the user reads along.
    fn let_go(&self, axis: usize) {
        let count = &self.covered[axis];
        count.set(count.get().saturating_sub(1));
        self.wait_to_show();
    }

    /// Shows the tip after a wait if it is wanted and does not show: never in the build that runs.
    fn wait_to_show(&self) {
        if self.is_wanted() && !self.is_shown() {
            let delay = self.tip_text.borrow().hover_delay.max(WAY_TO_THE_TIP);
            self.after(delay, Then::Show);
        }
    }

    fn is_wanted(&self) -> bool {
        self.own_reasons() != Reasons::default() && !self.tip_text.borrow().message.is_empty()
    }

    /// The reasons that count: not dismissed, nor taken over by a view inside this one.
    fn own_reasons(&self) -> Reasons {
        let mut reasons = self.reasons.get().without(self.dismissed.get());
        reasons.hovered &= self.covered[0].get() == 0;
        reasons.focused &= self.covered[1].get() == 0;
        reasons
    }

    /// Shows, hides or waits, as the reasons are now. `before` are those that held until then.
    fn reconsider(&self, before: Reasons) {
        let reasons = self.own_reasons();
        let is_wanted = self.is_wanted();
        match (is_wanted, self.is_shown()) {
            (true, true) | (false, false) => drop(self.wait.take()),
            (true, false) => {
                if !reasons.at_once() && !self.reads_along() {
                    let delay = self.tip_text.borrow().hover_delay;
                    self.after(delay, Then::Show);
                } else if !self.show() {
                    // The focus may come before the first layout.
                    self.after(WAY_TO_THE_TIP, Then::Show);
                }
            }
            (false, true) => {
                let ended = before.without(self.reasons.get());
                if ended.focused {
                    self.hide();
                } else if ended.held {
                    let time = self.tip_text.borrow().reading_time;
                    self.after(time, Then::Hide);
                } else {
                    self.after(WAY_TO_THE_TIP, Then::Hide);
                }
            }
        }
    }

    pub(super) fn is_shown(&self) -> bool {
        self.shown_tip.borrow().is_some()
    }

    /// Whether another tip is open or has just closed.
    fn reads_along(&self) -> bool {
        let site = self.site.borrow();
        let Some(site) = site.as_ref() else {
            return false;
        };
        let now = site.clock.as_ref().map(|(_, timer)| timer.now());
        site.overlay
            .as_ref()
            .zip(now)
            .is_some_and(|(overlay, now)| overlay.tips().is_read(now))
    }

    fn after(&self, time: Duration, then: Then) {
        if matches!(&*self.wait.borrow(), Some((waited, _)) if *waited == then) {
            return;
        }
        let clock = self
            .site
            .borrow()
            .as_ref()
            .and_then(|site| site.clock.clone());
        let clock = clock.filter(|_| !time.is_zero());
        let Some((driver, timer)) = clock else {
            self.end_wait(then);
            return;
        };
        let (tip, sleep) = (Weak::clone(&self.this), timer.sleep(time));
        let task = driver.spawn_local(Box::pin(async move {
            sleep.await;
            if let Some(tip) = tip.upgrade() {
                tip.end_wait(then);
            }
        }));
        drop(self.wait.replace(Some((then, task))));
    }

    fn end_wait(&self, then: Then) {
        match then {
            Then::Show => {
                self.show();
            }
            Then::Hide => self.hide(),
        }
    }

    /// Shows the tip. `false` where the view has no place yet.
    fn show(&self) -> bool {
        drop(self.wait.take());
        if self.is_shown() {
            return true;
        }
        let Some((overlay, focus)) = self.site.borrow().as_ref().and_then(|site| {
            let overlay = site.overlay.clone()?;
            Some((overlay, Rc::clone(&site.focus)))
        }) else {
            return true;
        };
        let Some(placement) = self.place() else {
            return false;
        };
        let mut failure = FirstPanic::new();
        if let Some(open) = overlay.tips().open(&self.this) {
            failure.contain(|| open.give_way());
        }
        let tip = Weak::clone(&self.this);
        let entry = OverlayEntry::new(move |ctx| layer::shown(&tip, placement, ctx));
        let tip = Weak::clone(&self.this);
        let escape = focus.register_global_key_handler(Rc::new(move |event| {
            let is_escape = matches!(event.state, KeyState::Down(_))
                && event.key == Key::Named(NamedKey::Escape)
                && event.composition == ImeComposition::Inactive;
            match tip.upgrade() {
                Some(tip) if is_escape => {
                    tip.dismiss();
                    KeyEventResult::Handled
                }
                _ => KeyEventResult::Ignored,
            }
        }));
        drop(self.shown_tip.replace(Some(ShownTip {
            overlay: overlay.clone(),
            entry: entry.clone(),
            _escape: escape.ok(),
        })));
        failure.contain(|| overlay.insert(&entry, &InsertPosition::Top));
        failure.resume();
        true
    }

    /// Where the view is in the overlay. `None` before both are laid out.
    fn place(&self) -> Option<layer::TipPlacement> {
        let site = self.site.borrow();
        let site = site.as_ref()?;
        let (overlay, owner) = (site.overlay.as_ref()?.render_id()?, site.pipeline.as_ref()?);
        let view = rect_in_overlay(owner, overlay, rect_in_root(owner, &self.target)?)?;
        let room = owner
            .try_with_layout(|owner| owner.box_size(overlay))
            .flatten()?;
        Some(layer::TipPlacement { view, room })
    }

    /// The user is done with the tip: it goes at once and stays away until the pointer or the
    /// focus comes anew.
    pub(super) fn dismiss(&self) {
        self.dismissed.set(self.reasons.get());
        self.hide();
    }

    /// Another tip opens. This one does not come back for a reason it has had all along, or the two
    /// would take turns.
    fn give_way(&self) {
        let dismissed = self.dismissed.get();
        let own = self.own_reasons();
        self.dismissed.set(Reasons {
            hovered: dismissed.hovered || own.hovered,
            reading: dismissed.reading || own.reading,
            focused: dismissed.focused || own.focused,
            held: dismissed.held || own.held,
        });
        self.hide();
    }

    fn hide(&self) {
        drop(self.wait.take());
        let Some(shown_tip) = self.shown_tip.take() else {
            return;
        };
        // Its layer goes without an exit event.
        let mut reasons = self.reasons.get();
        reasons.reading = false;
        self.reasons.set(reasons);
        self.forget_ended();
        let now = (self.site.borrow().as_ref())
            .and_then(|site| site.clock.as_ref().map(|(_, timer)| timer.now()));
        shown_tip.overlay.tips().closed(&self.this, now);
        shown_tip.entry.remove();
    }

    /// The view was built anew: what shows says what it says now.
    pub(super) fn say(&self, tip_text: TipText) {
        let is_silent = tip_text.message.is_empty();
        drop(self.tip_text.replace(tip_text));
        // The view around is in the middle of a build too.
        self.take_over(|around, axis, takes| {
            if takes {
                around.cover(axis, true);
            } else {
                around.let_go(axis);
            }
        });
        if is_silent {
            self.hide();
        } else if let Some(shown_tip) = &*self.shown_tip.borrow() {
            shown_tip.entry.mark_needs_build();
        } else {
            self.wait_to_show();
        }
    }

    /// The view is going away.
    pub(super) fn retire(&self) {
        self.hide();
        self.reasons.set(Reasons::default());
        if let Some(around) = self.around() {
            for (axis, has) in self.taken.take().into_iter().enumerate() {
                if has {
                    around.let_go(axis);
                }
            }
        }
        drop(self.site.take());
    }

    /// What the tip shows.
    pub(super) fn content(&self, ctx: &dyn BuildContext) -> BoxedView {
        let tip_text = self.tip_text.borrow().clone();
        (tip_text.look)(&tip_text.message, ctx)
    }
}

/// The tips of the views under one overlay: one shows at a time.
#[derive(Default)]
pub(crate) struct Tips {
    open: RefCell<Weak<Tip>>,
    closed: Cell<Option<Instant>>,
}

impl Tips {
    /// `tip` opens: the one that was open before.
    fn open(&self, tip: &Weak<Tip>) -> Option<Rc<Tip>> {
        self.open.replace(Weak::clone(tip)).upgrade()
    }

    fn closed(&self, tip: &Weak<Tip>, at: Option<Instant>) {
        if Weak::ptr_eq(&self.open.borrow(), tip) {
            drop(self.open.take());
        }
        self.closed.set(at);
    }

    fn is_read(&self, now: Instant) -> bool {
        self.open.borrow().upgrade().is_some()
            || (self.closed.get())
                .is_some_and(|closed| now.saturating_duration_since(closed) < STILL_READING)
    }
}

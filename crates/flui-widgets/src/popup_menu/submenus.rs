//! The submenus of an open menu (ADR-0557 §14): which are open, one inside the
//! other, and when the pointer opens and closes them.
//!
//! They are pages of the menu's route, each on a popup of the page it hangs
//! from. A route of its own would put its barrier over the menu it belongs to.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::ValueKey;
use flui_foundation::geometry::{Offset, Rect};
use flui_interaction::focus::{FocusNode, KeyEventResult};
use flui_objects::{StackFit, SubtreeAnchor};
use flui_platform::popup::PopupPlacement;
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::{AsyncDriver, PostFrameHandle, TaskToken, TimerHandle};
use flui_view::prelude::*;
use flui_view::{BoxedView, RebuildHandle, RebuildReason};

use super::{MenuPanel, PanelLook, ShownItem, rect_in_overlay, rect_in_root};
use crate::interaction::MenuLine;
use crate::interaction::focus_reveal::SharedRevealTarget;
use crate::navigator::NavigatorHandle;
use crate::navigator::anchored_page::{
    AnchorRect, AnchoredPage, PageAnchor, PagePopup, ParentPage,
};
use crate::surface_point::surface_point_in_root;
use crate::{NoFit, PlacementAlignment, PlacementSide, ScrollChange, Stack};

/// How long the pointer rests on a line before its submenu opens, so that a
/// pointer on its way down a menu opens none.
const OPENS_AFTER: Duration = Duration::from_millis(200);
/// How long a submenu stays while the pointer, on its way there, crosses other
/// lines and gets no nearer.
const LEAVES_AFTER: Duration = Duration::from_millis(300);
/// How far beside the way to a submenu the pointer may be, in logical pixels.
const WAY_SLACK: f64 = 4.0;

/// The line a submenu opens from.
pub(super) struct Opener {
    pub(super) label: Rc<str>,
    lines: Rc<[MenuLine]>,
    items: Rc<[Rc<ShownItem>]>,
    /// The place of the line's menu among the open ones, the root's 0. The
    /// submenu is the one after it.
    depth: usize,
    pub(super) node: Rc<FocusNode>,
    pub(super) place: SubtreeAnchor,
    /// The panel the line is on.
    panel: SubtreeAnchor,
    /// The row that shows the line, once it is built.
    pub(super) row: RefCell<Option<RebuildHandle>>,
    /// What brings the line into view in the menu that scrolls.
    pub(super) scrolls: RefCell<Option<SharedRevealTarget>>,
    look: PanelLook,
    submenus: Rc<Submenus>,
}

impl Opener {
    pub(super) fn new(
        label: Rc<str>,
        lines: Rc<[MenuLine]>,
        items: Rc<[Rc<ShownItem>]>,
        depth: usize,
        look: PanelLook,
        panel: SubtreeAnchor,
        submenus: Rc<Submenus>,
    ) -> Self {
        Self {
            label,
            lines,
            items,
            depth,
            node: FocusNode::with_debug_label("submenu"),
            place: SubtreeAnchor::new(),
            panel,
            row: RefCell::new(None),
            scrolls: RefCell::new(None),
            look,
            submenus,
        }
    }

    /// Open the submenu. `enters` puts the focus on its first line, and
    /// otherwise the focus comes to this one.
    pub(super) fn open(self: &Rc<Self>, enters: bool) {
        self.submenus.open(self, enters);
    }

    pub(super) fn close(&self) {
        if self.is_open() {
            self.submenus.close_from(self.depth);
        }
    }

    pub(super) fn toggle(self: &Rc<Self>) {
        if self.is_open() {
            self.close();
        } else {
            self.open(false);
        }
    }

    pub(super) fn is_open(&self) -> bool {
        let open = self.submenus.open.borrow();
        open.get(self.depth)
            .is_some_and(|level| std::ptr::eq(&raw const *level.opener, self))
    }

    fn schedule(&self) {
        if let Some(row) = &*self.row.borrow() {
            row.schedule(RebuildReason::StateChange);
        }
    }
}

/// One open submenu.
struct Level {
    key: usize,
    opener: Rc<Opener>,
    anchor: AnchorRect,
    /// The anchor from the corner of the menu's page.
    on_page: Rect,
    popup: PagePopup,
    panel: MenuPanel,
}

/// What the pointer is waited for to do.
struct Wait {
    depth: usize,
    opener: Option<Rc<Opener>>,
    /// Whether it is on its way to the open submenu, across other lines.
    on_its_way: bool,
    /// Cancels the task as it drops.
    _task: TaskToken,
}

#[derive(Clone)]
struct Clock {
    driver: AsyncDriver,
    timer: TimerHandle,
}

struct Layer {
    rebuild: RebuildHandle,
    /// `None` in a tree no runtime drives: nothing is waited for there.
    clock: Option<Clock>,
    after_frame: Option<PostFrameHandle>,
}

/// The open submenus of one menu, from the outermost in.
pub(crate) struct Submenus {
    navigator: NavigatorHandle,
    owner: Option<PipelineCell>,
    open: RefCell<Vec<Rc<Level>>>,
    layer: RefCell<Option<Layer>>,
    wait: RefCell<Option<Wait>>,
    /// The line the pointer came onto and has not moved on yet, and the depth
    /// of its menu.
    came_onto: RefCell<Option<(usize, Option<Rc<Opener>>)>>,
    /// The last places of the pointer, the oldest first, in the root's
    /// coordinates.
    trail: Cell<[Option<Offset<f64>>; 3]>,
    next_key: Cell<usize>,
    /// Whether an arrow that neither opens nor closes a submenu is for whoever
    /// is around the menu: a menu bar goes to the next title by it.
    leaves_arrows: Cell<bool>,
}

impl Submenus {
    pub(super) fn new(navigator: NavigatorHandle, owner: Option<PipelineCell>) -> Rc<Self> {
        Rc::new(Self {
            navigator,
            owner,
            open: RefCell::default(),
            layer: RefCell::new(None),
            wait: RefCell::new(None),
            came_onto: RefCell::new(None),
            trail: Cell::default(),
            next_key: Cell::new(0),
            leaves_arrows: Cell::new(false),
        })
    }

    /// Leave the arrows that open and close nothing here to a menu bar.
    pub(crate) fn leave_arrows(&self) {
        self.leaves_arrows.set(true);
    }

    /// What a menu makes of an arrow that opens and closes nothing in it.
    pub(super) fn spare_arrow(&self) -> KeyEventResult {
        if self.leaves_arrows.get() {
            KeyEventResult::Ignored
        } else {
            KeyEventResult::Handled
        }
    }

    /// Whether a submenu hangs from a line of the menu at `depth`.
    pub(super) fn has_open(&self, depth: usize) -> bool {
        self.open.borrow().len() > depth
    }

    fn open(self: &Rc<Self>, opener: &Rc<Opener>, enters: bool) {
        self.stop_waiting();
        if opener.is_open() {
            let level = self.open.borrow().get(opener.depth).map(Rc::clone);
            if let Some(level) = level.filter(|_| enters) {
                level.panel.enter();
            }
            return;
        }
        self.close_from(opener.depth);
        // The keyboard opens the line that has the focus wherever the menu was scrolled since.
        if enters && self.brings_into_view(opener) {
            let opener = Rc::clone(opener);
            self.after_frame(move |submenus| submenus.hang(&opener, enters));
            return;
        }
        // Before the submenu opens: a line half in view may scroll into it as it takes the
        // focus, and a scroll of the menu closes the submenu.
        if !enters {
            let _ = opener.node.request_focus();
        }
        self.hang(opener, enters);
    }

    /// Scroll the line of `opener` into view in its menu. Whether it was out of it, in part or
    /// whole: its place is known once the next frame is laid out.
    fn brings_into_view(&self, opener: &Opener) -> bool {
        let scrolls = opener.scrolls.borrow().clone();
        let (Some(owner), Some(scrolls)) = (self.owner.as_ref(), scrolls) else {
            return false;
        };
        let line = rect_in_root(owner, &opener.place);
        let Some((line, menu)) = line.zip(rect_in_root(owner, &opener.panel)) else {
            return false;
        };
        let is_shown = line.top() >= menu.top() && line.bottom() <= menu.bottom();
        if !is_shown {
            scrolls.reveal(line, opener.place.get());
            self.schedule();
        }
        !is_shown
    }

    /// Open the submenu of `opener` beside its line.
    fn hang(self: &Rc<Self>, opener: &Rc<Opener>, enters: bool) {
        // While the line scrolled into view the menu may have closed, or shown another submenu.
        if self.layer.borrow().is_none() || self.open.borrow().len() != opener.depth {
            return;
        }
        let Some((anchor, on_page)) = self.anchor_of(opener) else {
            return;
        };
        let key = self.next_key.get();
        self.next_key.set(key + 1);
        let panel = MenuPanel::of_lines(
            &opener.lines,
            &opener.items,
            opener.look.clone(),
            opener.depth + 1,
            self,
        );
        let level = Level {
            key,
            opener: Rc::clone(opener),
            anchor: AnchorRect::new(anchor),
            on_page,
            popup: PagePopup::default(),
            panel,
        };
        self.follow(&level.popup, opener.depth + 1);
        let entered = enters.then(|| level.panel.clone());
        self.open.borrow_mut().push(Rc::new(level));
        self.schedule();
        opener.schedule();
        // Its lines take the focus once they are built.
        if let Some(panel) = entered {
            self.after_frame(move |submenus: &Rc<Self>| {
                let stands = (submenus.open.borrow().iter()).any(|level| level.key == key);
                if stands {
                    panel.enter();
                }
            });
        }
    }

    /// Do `act` once the next frame is built and laid out. A window that is
    /// closing has no such frame.
    fn after_frame(self: &Rc<Self>, act: impl FnOnce(&Rc<Self>) + 'static) {
        let after = {
            let layer = self.layer.borrow();
            layer.as_ref().and_then(|layer| layer.after_frame.clone())
        };
        let submenus = Rc::downgrade(self);
        let act = move |_: &_| {
            if let Some(submenus) = submenus.upgrade() {
                act(&submenus);
            }
        };
        if let Some(Err(_)) = after.map(|after| after.schedule(act)) {
            tracing::debug!("a submenu of a window that is closing stays as it is");
        }
    }

    /// Close the submenu that hangs from the menu at `depth`, and those inside
    /// it. The focus, where it is in one of them, goes to the line the
    /// outermost hung from.
    pub(crate) fn close_from(&self, depth: usize) {
        self.stop_waiting();
        let closed = {
            let mut open = self.open.borrow_mut();
            let kept = open.len().min(depth);
            open.split_off(kept)
        };
        let Some(outermost) = closed.first() else {
            return;
        };
        self.schedule();
        for level in &closed {
            level.opener.schedule();
        }
        if closed.iter().any(|level| level.panel.has_focus()) {
            let _ = outermost.opener.node.request_focus();
        }
    }

    /// The lines of the menu at `depth` scrolled. A scroll that starts closes the submenu, whose
    /// line goes away from it.
    pub(super) fn scrolled(&self, depth: usize, change: ScrollChange) {
        if change == ScrollChange::Started {
            self.close_from(depth);
        }
    }

    /// The pointer is on a line of the menu at `depth`: it came there, or the
    /// line came under it as a menu opened. Only a move of the pointer opens
    /// and closes submenus, so that a mouse left lying does not take the menu
    /// from the keyboard.
    pub(super) fn pointed(&self, depth: usize, opener: Option<&Rc<Opener>>) {
        let onto = (depth, opener.map(Rc::clone));
        drop(self.came_onto.replace(Some(onto)));
    }

    /// The pointer moved to `at` of its surface, over the menu at `depth`,
    /// whose panel is `panel`.
    pub(super) fn moved(self: &Rc<Self>, panel: &SubtreeAnchor, depth: usize, at: Offset<f64>) {
        self.note(panel, at);
        let onto = self.came_onto.take();
        if let Some((_, opener)) = onto.filter(|(of, _)| *of == depth) {
            self.stop_waiting();
            if opener.as_ref().is_some_and(|opener| opener.is_open()) {
                return;
            }
            if self.is_on_its_way(depth) {
                self.wait(LEAVES_AFTER, depth, opener, true);
            } else {
                self.point_at(depth, opener);
            }
            return;
        }
        let waited = {
            let wait = self.wait.borrow();
            let wait = wait.as_ref().filter(|wait| wait.on_its_way);
            wait.map(|wait| (wait.depth, wait.opener.clone()))
        };
        let Some((of, opener)) = waited else {
            return;
        };
        if of != depth {
            self.stop_waiting();
        } else if self.is_on_its_way(depth) {
            self.wait(LEAVES_AFTER, depth, opener, true);
        } else {
            self.point_at(depth, opener);
        }
    }

    /// The pointer left a line: for another, which says so next, for a
    /// submenu, or for no menu, where the open ones stay.
    pub(super) fn left(&self) {
        drop(self.came_onto.take());
        self.stop_waiting();
    }

    /// The pointer is on the line of `opener`, or on one without a submenu.
    fn point_at(self: &Rc<Self>, depth: usize, opener: Option<Rc<Opener>>) {
        self.close_from(depth);
        if opener.is_some() {
            self.wait(OPENS_AFTER, depth, opener, false);
        }
    }

    fn wait(
        self: &Rc<Self>,
        time: Duration,
        depth: usize,
        opener: Option<Rc<Opener>>,
        on_its_way: bool,
    ) {
        let clock = self
            .layer
            .borrow()
            .as_ref()
            .and_then(|layer| layer.clock.clone());
        let Some(clock) = clock else {
            self.rested(depth, opener.as_ref());
            return;
        };
        let (menus, rests_on) = (Rc::downgrade(self), opener.clone());
        let sleep = clock.timer.sleep(time);
        let task = clock.driver.spawn_local(Box::pin(async move {
            sleep.await;
            if let Some(menus) = menus.upgrade() {
                menus.rested(depth, rests_on.as_ref());
            }
        }));
        let wait = Wait {
            depth,
            opener,
            on_its_way,
            _task: task,
        };
        drop(self.wait.replace(Some(wait)));
    }

    /// The pointer rested on a line of the menu at `depth`.
    fn rested(self: &Rc<Self>, depth: usize, opener: Option<&Rc<Opener>>) {
        self.close_from(depth);
        if let Some(opener) = opener {
            self.open(opener, false);
        }
    }

    fn stop_waiting(&self) {
        drop(self.wait.take());
    }

    fn schedule(&self) {
        if let Some(layer) = &*self.layer.borrow() {
            layer.rebuild.schedule(RebuildReason::StateChange);
        }
    }

    fn note(&self, panel: &SubtreeAnchor, at: Offset<f64>) {
        let owner = self.owner.as_ref();
        let at = owner.and_then(|owner| surface_point_in_root(owner, panel, at));
        let [_, older, last] = self.trail.get();
        if at.is_some() && at != last {
            self.trail.set([older, last, at]);
        }
    }

    /// Whether the pointer goes to the submenu open beside the menu at `depth`.
    fn is_on_its_way(&self, depth: usize) -> bool {
        let level = self.open.borrow().get(depth).map(Rc::clone);
        let submenu = level.zip(self.owner.as_ref());
        let submenu = submenu.and_then(|(level, owner)| rect_in_root(owner, &level.panel.place));
        let trail = self.trail.get();
        let from = trail.iter().flatten().next();
        let (Some(submenu), Some(from), Some(to)) = (submenu, from, trail[2]) else {
            return false;
        };
        goes_to(*from, to, submenu)
    }

    /// What the submenu of `opener` hangs from, in the overlay's coordinates
    /// and from the corner of the menu's page: its line, as wide as the panel,
    /// and higher by the room above the first line, so that this one stands
    /// beside it.
    fn anchor_of(&self, opener: &Opener) -> Option<(Rect, Rect)> {
        let owner = self.owner.as_ref()?;
        let line = self.in_overlay(rect_in_root(owner, &opener.place)?)?;
        let page = self.in_overlay(rect_in_root(owner, &opener.panel)?)?;
        let room = opener.look.style.padding;
        let anchor = Rect::from_ltrb(
            line.left() - room.left,
            line.top() - room.top,
            line.right() + room.right,
            line.bottom(),
        );
        let corner = Offset::new(-page.left(), -page.top());
        Some((anchor, anchor.translate_offset(corner)))
    }

    /// Keep the submenu of the menu at `depth`, which is on `popup`, beside its
    /// line as the window system moves that popup: both take their new places
    /// in the same frame, as the submenu is asked for from the menu's corner.
    fn follow(self: &Rc<Self>, popup: &PagePopup, depth: usize) {
        let submenus = Rc::downgrade(self);
        popup.on_placed(move |page| {
            let Some(submenus) = submenus.upgrade() else {
                return;
            };
            let level = submenus.open.borrow().get(depth).map(Rc::clone);
            let page = submenus.in_overlay(page);
            if let (Some(level), Some(page)) = (level, page) {
                let corner = Offset::new(page.left(), page.top());
                level.anchor.move_to(level.on_page.translate_offset(corner));
            }
        });
    }

    fn in_overlay(&self, in_root: Rect) -> Option<Rect> {
        let overlay = self.navigator.overlay().render_id()?;
        rect_in_overlay(self.owner.as_ref()?, overlay, in_root)
    }

    /// The popup of `level` was taken away.
    fn dismissed(&self, level: &Weak<Level>) {
        let place = {
            let open = self.open.borrow();
            open.iter()
                .position(|open| std::ptr::eq(Rc::as_ptr(open), level.as_ptr()))
        };
        if let Some(place) = place {
            self.close_from(place);
        }
    }
}

/// Whether a pointer that went from `from` to `to` heads for `target`: it came
/// nearer to the edge that faces it, between the straight ways to the ends of
/// that edge.
fn goes_to(from: Offset<f64>, to: Offset<f64>, target: Rect) -> bool {
    let edge = if from.dx < target.left() {
        target.left()
    } else if from.dx > target.right() {
        target.right()
    } else {
        // It comes from there.
        return false;
    };
    let (whole, gone) = (edge - from.dx, to.dx - from.dx);
    let share = gone / whole;
    let at = |end: f64| (end - from.dy).mul_add(share, from.dy);
    share > 0.0 && to.dy >= at(target.top()) - WAY_SLACK && to.dy <= at(target.bottom()) + WAY_SLACK
}

/// Shows the open submenus over the overlay, above their menu's own page.
#[derive(Clone, StatefulView)]
pub(super) struct SubmenuLayer {
    pub(super) submenus: Rc<Submenus>,
    /// The popup the menu's page is on.
    pub(super) of: PagePopup,
}

pub(super) struct SubmenuLayerState(Rc<Submenus>);

impl StatefulView for SubmenuLayer {
    type State = SubmenuLayerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let clock = ctx.async_driver().zip(ctx.timer());
        let layer = Layer {
            rebuild: ctx.rebuild_handle(),
            clock: clock.map(|(driver, timer)| Clock { driver, timer }),
            after_frame: ctx.post_frame_handle(),
        };
        drop(self.submenus.layer.replace(Some(layer)));
        self.submenus.follow(&self.of, 0);
        SubmenuLayerState(Rc::clone(&self.submenus))
    }
}

impl ViewState<SubmenuLayer> for SubmenuLayerState {
    fn dispose(&mut self) {
        self.0.left();
        drop(self.0.layer.take());
        drop(self.0.open.take());
    }

    fn build(&self, view: &SubmenuLayer, _ctx: &dyn BuildContext) -> impl IntoView {
        let open = self.0.open.borrow().clone();
        let mut of = view.of.clone();
        let mut pages: Vec<BoxedView> = Vec::with_capacity(open.len());
        for level in open {
            let popup = level.popup.clone();
            let page = SubmenuPage {
                key: ValueKey::new(level.key),
                submenus: Rc::downgrade(&self.0),
                level,
                of,
            };
            pages.push(page.boxed());
            of = popup;
        }
        Stack::new(pages).fit(StackFit::Expand)
    }
}

/// One submenu, beside its line.
#[derive(Clone, StatelessView)]
struct SubmenuPage {
    #[view(key)]
    key: ValueKey<usize>,
    submenus: Weak<Submenus>,
    level: Rc<Level>,
    /// The popup of the menu it hangs from.
    of: PagePopup,
}

impl StatelessView for SubmenuPage {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let (submenus, level) = (Weak::clone(&self.submenus), Rc::downgrade(&self.level));
        let dismiss = move || {
            if let Some(submenus) = submenus.upgrade() {
                submenus.dismissed(&level);
            }
        };
        AnchoredPage {
            anchor: Rc::new(PageAnchor {
                popup: self.level.popup.clone(),
                parent: Some(ParentPage {
                    popup: self.of.clone(),
                    dismiss: Rc::new(dismiss),
                }),
                ..PageAnchor::new(
                    self.level.anchor.clone(),
                    placement(),
                    self.level.opener.look.direction,
                )
            }),
            inside_window: false,
            page: self.level.panel.clone().boxed(),
        }
    }
}

/// Where a submenu stands: after its line in reading order, before it where
/// there is no room, and over it where neither side has any.
fn placement() -> PopupPlacement {
    PopupPlacement::new(PlacementSide::End)
        .fallback(PlacementSide::Start)
        .alignment(PlacementAlignment::Start)
        .no_fit(NoFit::Overlap)
}

/// The glyph at the end of a line with a submenu, which points to it.
pub(super) const fn arrow(direction: TextDirection) -> &'static str {
    match direction {
        TextDirection::Ltr => "\u{203A}",
        TextDirection::Rtl => "\u{2039}",
    }
}

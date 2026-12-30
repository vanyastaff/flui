//! The strip of a [`MenuBar`] and the one menu it has open.
//!
//! The menus are popup routes of a navigator the bar has for them alone, which
//! stands around the content: the strip is above that navigator, outside a
//! menu's barrier, so the titles hear the pointer while a menu is open. From
//! one title to the next the route stays, on the popup it is on, and its page
//! and its anchor change: the grab of the press that opened the first menu
//! stands for all of them (ADR-0557 §13).

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use flui_foundation::{Subscription, TextDirection};
use flui_interaction::events::PointerEvent;
use flui_interaction::focus::{FocusManager, FocusNode, FocusRequestOutcome, KeyEventResult};
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{CrossAxisAlignment, StackFit, SubtreeAnchor};
use flui_painting::styling::Color;
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::{Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey};
use flui_platform::input::pointer::PointerButton;
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::PostFrameHandle;
use flui_semantics::{HasPopup, SemanticsRole};
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;
use flui_view::{
    BoxedView, InheritedView, RebuildHandle, RebuildReason, WindowSubscription, impl_inherited_view,
};

use super::system::SystemBar;
use super::{BarMenu, MenuBar, MenuBarStyle};
use crate::anchored_box::AnchoredBox;
use crate::interaction::actions::{ActionChain, EnclosingActions, chain_at};
use crate::interaction::page_actions::{PageMarkScope, PageMarks, ShownMarks};
use crate::interaction::{
    Focus, GestureCommand, Listener, Menu, MenuItem, MouseRegion, SingleActivator, UnboundKeys,
    begins_with, latin_of_code, menu_items,
};
use crate::localization::{BoxedWidgetsLocalizations, Directionality};
use crate::navigator::anchored_page::AnchorRect;
use crate::navigator::{Navigator, NavigatorHandle, PageRoute};
use crate::popup_menu::{
    CloseMenu, MenuPanel, MenuSession, Presenter, Submenus, as_the_user_leaves,
};
use crate::support::command_modifiers;
use crate::{
    ColoredBox, Column, ExcludeSemantics, Expanded, Padding, Positioned, Semantics, Stack, Text,
    Wrap,
};

/// What a mounted bar keeps, shared with its handlers.
pub(super) struct Bar {
    session: Rc<MenuSession>,
    /// The navigator of the menus alone.
    navigator: NavigatorHandle,
    focus: RefCell<Rc<FocusManager>>,
    /// Rebuilds the strip as another menu is open.
    strip: RebuildHandle,
    shown: RefCell<Shown>,
    /// The menu that is open, or was last.
    open: RefCell<Option<Open>>,
    /// Where the user worked before the strip or a menu took the focus.
    user: RefCell<Option<User>>,
    /// The bar's own move of the focus that is under way.
    moving: Cell<Option<Move>>,
    /// The actions the pages of the content call their own.
    marks: Rc<PageMarks>,
    /// The system's menu bar, where the menus stand there and no strip is shown.
    pub(super) system: Option<SystemBar>,
}

/// A move of the focus the bar makes itself.
#[derive(Clone, Copy)]
enum Move {
    /// To a title, from where the user works.
    Enter,
    /// From the menu that closes to the title at this index.
    ToTitle(usize),
    /// From the bar to where the user works.
    ToUser,
}

/// Where the user worked before the bar took the focus.
#[derive(Clone)]
struct User {
    /// The node that had the focus, where one had it.
    node: Option<Weak<FocusNode>>,
    /// The pages shown then: a menu of the bar covers them.
    pages: ShownMarks,
    /// The menus then, and which entries of each could run.
    menus: Rc<[BarMenu]>,
    could_run: Rc<[Vec<bool>]>,
}

impl User {
    /// Whether `command`, now the entry at `entry` of the menu at `menu`,
    /// could run; `None` where another command stood there.
    fn could_run(&self, menu: usize, entry: usize, command: &GestureCommand) -> Option<bool> {
        let then = self.menus.get(menu)?.commands().nth(entry)?;
        let answer = *self.could_run.get(menu)?.get(entry)?;
        then.same_command(command).then_some(answer)
    }
}

/// The keys bound to each command of each menu.
pub(super) type BoundKeys = Rc<[Box<[Vec<SingleActivator>]>]>;

/// What the last build of the bar put together.
struct Shown {
    menus: Rc<[BarMenu]>,
    keys: BoundKeys,
    titles: Vec<Title>,
    /// The bindings at the bar's own place.
    chain: Option<ActionChain>,
    owner: Option<PipelineCell>,
    platform: TargetPlatform,
    direction: TextDirection,
    style: Rc<MenuBarStyle>,
}

/// The title of one menu.
#[derive(Clone)]
struct Title {
    node: Rc<FocusNode>,
    anchor: SubtreeAnchor,
}

/// The open menu.
struct Open {
    index: usize,
    anchor: AnchorRect,
    page: Rc<OpenPage>,
    close: CloseMenu,
    submenus: Rc<Submenus>,
    /// Whether it was opened from a title that had the focus, which Escape
    /// gives back.
    by_key: bool,
}

/// What the page of the menus' route shows.
struct OpenPage {
    panel: RefCell<MenuPanel>,
    page: RefCell<Option<RebuildHandle>>,
}

impl Bar {
    fn open_index(&self) -> Option<usize> {
        let open = self.open.borrow();
        let index = open.as_ref().map(|open| open.index);
        index.filter(|_| self.session.is_open())
    }

    fn focused_title(&self) -> Option<usize> {
        let shown = self.shown.borrow();
        shown.titles.iter().position(|title| title.node.has_focus())
    }

    /// Whether the focus is in the strip or in its menu.
    fn has_focus(&self) -> bool {
        self.session.is_open() || self.focused_title().is_some()
    }

    /// The node the user works at: the focused one, or while the bar has the
    /// focus the one that had it before.
    fn user_node(&self) -> Option<Rc<FocusNode>> {
        if self.has_focus() {
            self.user.borrow().as_ref()?.node.as_ref()?.upgrade()
        } else {
            self.focus.borrow().primary_focus()
        }
    }

    /// Remember where the user works, before the bar takes the focus.
    fn remember_user(&self) {
        if self.has_focus() {
            return;
        }
        let node = self.focus.borrow().primary_focus();
        let menus = Rc::clone(&self.shown.borrow().menus);
        // The application's code answers: nothing is borrowed.
        let could_run = (0..menus.len())
            .map(|menu| {
                let menu = self.menu(menu);
                let items = menu.iter().flat_map(|menu| menu.items.iter());
                items.map(MenuItem::is_enabled).collect()
            })
            .collect();
        self.user.replace(Some(User {
            node: node.as_ref().map(Rc::downgrade),
            pages: self.marks.shown(),
            menus,
            could_run,
        }));
    }

    pub(super) fn primary_focus(&self) -> Option<Rc<FocusNode>> {
        self.focus.borrow().primary_focus()
    }

    pub(super) fn shown_marks(&self) -> ShownMarks {
        self.marks.shown()
    }

    /// The bindings at the bar's own place.
    pub(super) fn own_chain(&self) -> Option<ActionChain> {
        self.shown.borrow().chain.clone()
    }

    fn watch_focus(self: &Rc<Self>) -> Subscription {
        let bar = Rc::downgrade(self);
        let focus = Rc::clone(&self.focus.borrow());
        focus.listen(move |from, to| {
            if let Some(bar) = bar.upgrade() {
                bar.focus_moved(from.as_ref(), to.as_ref());
            }
        })
    }

    /// The focus went from `from` to `to`. Where the bar did not move it, a
    /// screen reader or the application gave it to a title: the user worked at
    /// `from`, and the entries are asked as their menu opens.
    fn focus_moved(&self, from: Option<&Rc<FocusNode>>, to: Option<&Rc<FocusNode>>) {
        let is_title = |node: Option<&Rc<FocusNode>>| {
            let shown = self.shown.borrow();
            let mut titles = shown.titles.iter();
            node.is_some_and(|node| titles.any(|title| Rc::ptr_eq(&title.node, node)))
        };
        // A node that has the focus as it mounts has its bindings only later.
        for at in [from, to].into_iter().flatten() {
            if let Some(at) = chain_at(at) {
                self.marks.focused(&at);
            }
        }
        // From a menu of the bar the user's place stays what it was.
        let from_menu = self.session.is_open();
        if self.moving.get().is_none() && !from_menu && is_title(to) && !is_title(from) {
            let user = User {
                node: from.map(Rc::downgrade),
                pages: self.marks.shown(),
                menus: Rc::from([]),
                could_run: Rc::from([]),
            };
            drop(self.user.replace(Some(user)));
        }
    }

    /// Move the focus by `act`, which the bar does itself.
    fn moving(&self, to: Move, act: impl FnOnce()) {
        /// Under way for as long as it lives, also where a listener of the
        /// focus panics.
        struct Moving<'a>(&'a Cell<Option<Move>>);
        impl Drop for Moving<'_> {
            fn drop(&mut self) {
                self.0.set(None);
            }
        }
        self.moving.set(Some(to));
        let _moving = Moving(&self.moving);
        act();
    }

    /// The content is on top again, as a popup over it closed: place the
    /// focus, where it was the bar's menu, however it closed.
    fn regain(&self) -> bool {
        match self.moving.get() {
            Some(Move::ToTitle(index)) => self
                .title(index)
                .is_some_and(|title| title.node.request_focus() == FocusRequestOutcome::Focused),
            Some(Move::ToUser) => self.give_back(),
            None | Some(Move::Enter) => self.session.is_open() && self.give_back(),
        }
    }

    /// The menu at `index`, whose items act where the user works.
    fn menu(&self, index: usize) -> Option<Menu> {
        let (menus, own, keys) = {
            let shown = self.shown.borrow();
            (
                Rc::clone(&shown.menus),
                shown.chain.clone(),
                Rc::clone(&shown.keys),
            )
        };
        let entries = &menus.get(index)?.entries;

        let nth = Cell::new(0);
        let menu = menu_items(entries.iter(), own.as_ref(), |_command| {
            keys[index][nth.replace(nth.get() + 1)].clone()
        });
        let before = self.has_focus().then(|| self.user.borrow().clone());
        let before = before.flatten();
        let pages = before
            .as_ref()
            .map_or_else(|| self.marks.shown(), |user| user.pages.clone());
        let place = Place::new(self.user_node(), pages);
        let commands = menus.get(index)?.commands().enumerate();
        let items = menu.items.iter().zip(commands);
        let items = items.map(|(item, (entry, command))| {
            let mut item = place.of(item.clone());
            let could_run = before
                .as_ref()
                .and_then(|user| user.could_run(index, entry, command));
            if let Some(could_run) = could_run {
                item = item.answered(could_run);
            }
            item
        });
        Some(Menu {
            items: items.collect(),
            lines: menu.lines,
        })
    }

    fn title(&self, index: usize) -> Option<Title> {
        self.shown.borrow().titles.get(index).cloned()
    }

    /// The anchor below the title at `index`, and the panel of its menu.
    fn presenter(&self, index: usize) -> Option<Presenter> {
        let title = self.title(index)?;
        let shown = self.shown.borrow();
        Some(Presenter {
            session: Rc::clone(&self.session),
            navigator: Some(self.navigator.clone()),
            anchor: title.anchor,
            owner: shown.owner.clone(),
            direction: shown.direction,
            style: Some(Rc::clone(&shown.style.menu)),
            offset: flui_foundation::geometry::Offset::ZERO,
            name: "MenuBar",
        })
    }

    /// Open the menu at `index`, in place of another that is open. `by_key`
    /// puts the focus on its first entry.
    fn open(self: &Rc<Self>, index: usize, by_key: bool) {
        self.remember_user();
        let (Some(menu), Some(presenter)) = (self.menu(index), self.presenter(index)) else {
            return;
        };
        let rect = presenter.anchor_rect(&self.navigator, None);
        let panel = |close, submenus: &Rc<Submenus>| {
            let style = presenter.style.clone();
            MenuPanel::new(&menu, presenter.direction, style, close, submenus)
                .nth(index)
                .entered(by_key)
        };
        let now = self.open.borrow().as_ref().and_then(|open| {
            let now = (
                Rc::clone(&open.page),
                Rc::clone(&open.close),
                Rc::clone(&open.submenus),
            );
            self.session.is_open().then_some(now)
        });
        if let Some((page, close, submenus)) = now {
            submenus.close_from(0);
            // The panel asks each action whether it can run, which is the
            // application's code: nothing is borrowed.
            let next = panel(close, &submenus);
            if let Some(open) = &mut *self.open.borrow_mut() {
                open.index = index;
                open.by_key |= by_key;
                open.anchor.move_to(rect);
            }
            let outgoing = page.panel.replace(next);
            if let Some(page) = &*page.page.borrow() {
                page.schedule(RebuildReason::StateChange);
            }
            self.strip.schedule(RebuildReason::StateChange);
            drop(outgoing);
            return;
        }
        let anchor = AnchorRect::new(rect);
        let bar = Rc::downgrade(self);
        let is_open = presenter.show(&self.navigator, anchor.clone(), |close, submenus| {
            submenus.leave_arrows();
            // Chosen: the focus goes back to where the user works, and the
            // command is performed after that.
            let close: CloseMenu = Rc::new(move || {
                let Some(bar) = bar.upgrade() else {
                    return close();
                };
                bar.moving(Move::ToUser, || close());
                bar.give_back();
            });
            let page = Rc::new(OpenPage {
                panel: RefCell::new(panel(Rc::clone(&close), submenus)),
                page: RefCell::new(None),
            });
            let next = Open {
                index,
                anchor,
                page: Rc::clone(&page),
                close,
                submenus: Rc::clone(submenus),
                by_key,
            };
            drop(self.open.replace(Some(next)));
            BarPage { page }.boxed()
        });
        if !is_open {
            drop(self.open.take());
        }
    }

    /// Close the open menu one step back: to its title where a key opened it.
    fn close(&self) {
        let back = self
            .open
            .borrow()
            .as_ref()
            .filter(|open| open.by_key)
            .map(|open| open.index);
        let to = back.map_or(Move::ToUser, Move::ToTitle);
        self.moving(to, || {
            self.session.close_current();
            // Another popup may be on top now, which took the focus.
            let title = back.and_then(|index| self.title(index));
            if let Some(title) = title.filter(|title| !title.node.has_primary_focus()) {
                let _ = title.node.request_focus();
            }
        });
    }

    /// Close the menu, where one is open, and leave the strip.
    fn leave(&self) {
        self.moving(Move::ToUser, || self.session.close_current());
        self.give_back();
    }

    /// Give the focus the bar took back to where the user works: to nothing,
    /// where nothing had it. Whether that place took it; does nothing the
    /// second time.
    fn give_back(&self) -> bool {
        let Some(user) = self.user.take() else {
            return false;
        };
        let was_nowhere = user.node.is_none();
        let node = user.node.and_then(|node| node.upgrade());
        if let Some(node) = node.filter(|node| node.is_attached())
            && node.request_focus() == FocusRequestOutcome::Focused
        {
            return true;
        }
        if was_nowhere || self.focused_title().is_some() {
            let focus = Rc::clone(&self.focus.borrow());
            focus.unfocus();
        }
        was_nowhere
    }

    fn enter(&self, index: usize) {
        self.remember_user();
        if let Some(title) = self.title(index) {
            self.moving(Move::Enter, || {
                let _ = title.node.request_focus();
            });
        }
    }

    /// A key the content left: one that performs an entry, or one that works
    /// the strip.
    fn key(self: &Rc<Self>, ctx: &mut EventContext<'_>, event: &KeyEvent) -> KeyEventResult {
        match self.command_key(ctx, event) {
            KeyEventResult::Ignored => self.strip_key(event),
            heard => heard,
        }
    }

    fn command_key(&self, ctx: &mut EventContext<'_>, event: &KeyEvent) -> KeyEventResult {
        let (keys, platform) = {
            let shown = self.shown.borrow();
            (Rc::clone(&shown.keys), shown.platform)
        };
        let place = keys.iter().enumerate().find_map(|(index, menu)| {
            let hears = |keys: &Vec<SingleActivator>| keys.iter().any(|key| key.matches(event));
            Some((index, menu.iter().position(hears)?))
        });
        let Some((index, entry)) = place else {
            return KeyEventResult::Ignored;
        };
        // A chord that edits text is the focused field's before it is a
        // menu's: undo takes back what is typed there.
        let has_focus = self.has_focus();
        if !has_focus
            && let Some(node) = self.user_node()
            && let Some(heard) = crate::interaction::offer_text_chord(ctx, &node, platform, event)
        {
            return heard;
        }
        let Some(menu) = self.menu(index) else {
            return KeyEventResult::Ignored;
        };
        let can_run = |item: &&MenuItem| item.opens_enabled() || item.is_enabled();
        let Some(item) = menu.items.get(entry).filter(can_run) else {
            return KeyEventResult::Ignored;
        };
        if has_focus {
            self.leave();
        }
        let _ = item.perform(ctx);
        KeyEventResult::Handled
    }

    /// F10, and Alt tapped where the platform has that: into the strip, or out
    /// of it.
    fn enter_or_leave(&self) {
        if self.open_index().is_some() || self.focused_title().is_some() {
            self.leave();
        } else {
            self.enter(0);
        }
    }

    /// Alt with a letter: opens the title that begins with it, as typed or, on
    /// a layout without Latin letters, by the key's place.
    fn open_by_letter(self: &Rc<Self>, event: &KeyEvent) -> KeyEventResult {
        let Key::Character(typed) = &event.key else {
            return KeyEventResult::Ignored;
        };
        let place = (!typed.as_str().is_ascii()).then(|| latin_of_code(event.code));
        let found = {
            let shown = self.shown.borrow();
            let begins = |letter: &str| {
                let titles = shown.menus.iter().map(|menu| &*menu.title);
                begins_with(titles, None, letter)
            };
            begins(typed.as_str()).or_else(|| begins(place??))
        };
        let Some(index) = found else {
            return KeyEventResult::Ignored;
        };
        // One the pointer opened has the focus on its first entry as well.
        if self.open_index() != Some(index) {
            self.open(index, true);
        }
        KeyEventResult::Handled
    }

    fn strip_key(self: &Rc<Self>, event: &KeyEvent) -> KeyEventResult {
        if self.system.is_some() {
            return KeyEventResult::Ignored;
        }
        let platform = self.shown.borrow().platform;
        let apple = matches!(platform, TargetPlatform::MacOS | TargetPlatform::iOS);
        let shows_menus = !self.shown.borrow().menus.is_empty();
        let KeyState::Down(press) = event.state else {
            let opens = event.key == Key::Named(NamedKey::Alt)
                && platform == TargetPlatform::Windows
                && shows_menus
                && self.focus.borrow().is_tap(event);
            if !opens {
                return KeyEventResult::Ignored;
            }
            self.enter_or_leave();
            return KeyEventResult::Handled;
        };
        let held = command_modifiers(event.modifiers);
        if held == Modifiers::ALT && !apple {
            return self.open_by_letter(event);
        }
        if !held.is_empty() {
            return KeyEventResult::Ignored;
        }
        let (open, focused) = (self.open_index(), self.focused_title());
        if event.key == Key::Named(NamedKey::F10) {
            if apple || press == KeyPress::AutoRepeat || !shows_menus {
                return KeyEventResult::Ignored;
            }
            self.enter_or_leave();
            return KeyEventResult::Handled;
        }
        // The menus may be gone while the bar lets go of the open one.
        let count = self.shown.borrow().menus.len();
        let Some(at) = open.or(focused).filter(|&at| at < count) else {
            return KeyEventResult::Ignored;
        };
        match &event.key {
            Key::Named(key @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) => {
                let rtl = self.shown.borrow().direction == TextDirection::Rtl;
                let forward = (*key == NamedKey::ArrowRight) != rtl;
                let step = if forward { 1 } else { count - 1 };
                let next = (at + step) % count;
                match open {
                    Some(_) if next == at => {}
                    Some(_) => self.open(next, true),
                    None => self.enter(next),
                }
            }
            Key::Named(NamedKey::Escape) if open.is_some() => self.close(),
            Key::Named(NamedKey::Escape) => self.leave(),
            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp | NamedKey::Enter)
                if open.is_none() =>
            {
                self.open(at, true);
            }
            Key::Character(typed) if open.is_none() => {
                if typed.as_str() == " " {
                    self.open(at, true);
                } else {
                    let next = {
                        let shown = self.shown.borrow();
                        let titles = shown.menus.iter().map(|menu| &*menu.title);
                        begins_with(titles, Some(at), typed.as_str())
                    };
                    let Some(next) = next else {
                        return KeyEventResult::Ignored;
                    };
                    self.open(next, true);
                }
            }
            _ => return KeyEventResult::Ignored,
        }
        KeyEventResult::Handled
    }
}

/// Where an entry of the bar acts: at the node the user works at, or where
/// nothing around that is bound to it, where the page says.
pub(super) struct Place {
    node: Option<(Rc<FocusNode>, ActionChain)>,
    /// The marks in the scope that has the focus, where a scope has it.
    inside: ShownMarks,
    pages: ShownMarks,
}

impl Place {
    pub(super) fn new(node: Option<Rc<FocusNode>>, pages: ShownMarks) -> Self {
        // The focus on a scope is on no widget: what is inside comes first.
        let scope = node.as_ref().filter(|node| node.is_scope());
        let inside = scope.map_or_else(ShownMarks::default, |scope| pages.inside(scope));
        let node = node.and_then(|node| {
            let at = chain_at(&node)?;
            Some((node, at))
        });
        Self {
            node,
            inside,
            pages,
        }
    }

    /// `item`, acting there.
    pub(super) fn of(&self, mut item: MenuItem) -> MenuItem {
        if let Some((node, at)) = &self.node {
            item = item.at_node(node, at);
        }
        let mark = self.inside.binding(item.intent_type()).or_else(|| {
            // Bound nowhere below the bar: the page's own action counts.
            let elsewhere = (!item.acts_at_node()).then_some(&self.pages);
            elsewhere.and_then(|pages| pages.binding(item.intent_type()))
        });
        let item = match mark {
            Some(mark) => item.at_mark(mark),
            None => item,
        };
        item.off_unbound()
    }
}

/// The keys bound to each command of `menus` on `platform`, menu by menu. A
/// key belongs to the first command that has it: no later one hears it, also
/// where the first leaves its repeats.
fn bound_keys(menus: &[BarMenu], platform: TargetPlatform) -> BoundKeys {
    let mut taken: Vec<SingleActivator> = Vec::new();
    let of_menus = menus.iter().map(|menu| {
        let of_commands = menu.commands().map(|command| {
            let free = |key: &SingleActivator| !taken.iter().any(|had| had.overlaps(key));
            let bound: Vec<_> = command.bar_keys(platform).filter(free).collect();
            taken.extend_from_slice(&bound);
            bound
        });
        of_commands.collect()
    });
    of_menus.collect()
}

/// What a mounted [`MenuBar`] keeps.
pub struct MenuBarState {
    bar: Rc<Bar>,
    keys: Rc<FocusNode>,
    /// Tells the bar of a title focused by others.
    watch: Subscription,
    unbound: UnboundKeys,
    post_frame: Option<PostFrameHandle>,
    _window: Option<WindowSubscription>,
}

impl fmt::Debug for MenuBarState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuBarState")
            .field("open", &self.bar.open_index())
            .finish_non_exhaustive()
    }
}

impl StatefulView for MenuBar {
    type State = MenuBarState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let navigator = NavigatorHandle::new(ctx.build_phase());
        let bar = Rc::new_cyclic(|bar| Bar {
            system: SystemBar::claim(ctx, bar),
            session: Rc::new(MenuSession::watched_by(ctx.rebuild_handle())),
            navigator,
            focus: RefCell::new(ctx.focus_manager()),
            strip: ctx.rebuild_handle(),
            shown: RefCell::new(Shown {
                menus: Rc::from([]),
                keys: Rc::from([]),
                titles: Vec::new(),
                chain: None,
                owner: ctx.pipeline_owner(),
                platform: PlatformConvention::of(ctx),
                direction: TextDirection::Ltr,
                style: Rc::clone(&self.style),
            }),
            open: RefCell::new(None),
            user: RefCell::new(None),
            moving: Cell::new(None),
            marks: Rc::default(),
        });
        let shown = Rc::downgrade(&bar);
        let content = PageRoute::<()>::new(|_ctx, _animation, _secondary| ContentPage.boxed())
            .showing_host(move || shown.upgrade().is_some_and(|bar| bar.regain()));
        bar.navigator.seed_initial(content);
        let left = Rc::downgrade(&bar);
        let window = as_the_user_leaves(ctx, move || {
            if let Some(bar) = left.upgrade().filter(|bar| bar.has_focus()) {
                bar.leave();
            }
        });
        MenuBarState {
            _window: window,
            watch: bar.watch_focus(),
            bar,
            keys: FocusNode::with_debug_label("MenuBar"),
            unbound: UnboundKeys::default(),
            post_frame: ctx.post_frame_handle(),
        }
    }
}

impl ViewState<MenuBar> for MenuBarState {
    /// The bar hears the keys of a window nobody has clicked into.
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.bar.focus.borrow().claim_unfocused_keys(&self.keys);
    }

    /// The bar lets go when the menus are no longer the same: an open one
    /// would hang from another's title. After the frame, because the focus
    /// that moves then is heard by the application, which may not write while
    /// the tree is built.
    fn did_update_view(&mut self, old: &MenuBar, new: &MenuBar) {
        if !self.bar.has_focus() || old.shape() == new.shape() {
            return;
        }
        let bar = Rc::downgrade(&self.bar);
        let let_go = move |_: &_| {
            if let Some(bar) = bar.upgrade() {
                bar.leave();
            }
        };
        let scheduled = self.post_frame.as_ref().map(|frame| frame.schedule(let_go));
        if !matches!(scheduled, Some(Ok(()))) {
            tracing::debug!("a menu bar whose window is closing keeps its menu");
        }
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.bar.shown.borrow_mut().owner = ctx.pipeline_owner();
        let focus = ctx.focus_manager();
        if !Rc::ptr_eq(&focus, &self.bar.focus.borrow()) {
            self.bar.focus.borrow().release_unfocused_keys(&self.keys);
            focus.claim_unfocused_keys(&self.keys);
            drop(self.bar.focus.replace(focus));
            let watch = self.bar.watch_focus();
            drop(std::mem::replace(&mut self.watch, watch));
        }
    }

    fn dispose(&mut self) {
        self.bar.focus.borrow().release_unfocused_keys(&self.keys);
        if let Some(system) = &self.bar.system {
            system.leave();
        }
        self.bar.session.close_current();
        drop(self.bar.open.take());
    }

    fn build(&self, view: &MenuBar, ctx: &dyn BuildContext) -> impl IntoView {
        let strings = BoxedWidgetsLocalizations::of(ctx);
        let in_system = self.bar.system.is_some();
        let menus = view.arranged(in_system, |menu| Rc::from(strings.menu_title(menu)));
        let chain = EnclosingActions::depend_on(ctx);
        let platform = PlatformConvention::of(ctx);
        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
        let keys = bound_keys(&menus, platform);
        let outgoing = {
            let mut shown = self.bar.shown.borrow_mut();
            // The system writes the titles of its own bar.
            let count = if in_system { 0 } else { menus.len() };
            let kept = count.min(shown.titles.len());
            let left_over = shown.titles.split_off(kept);
            shown.titles.resize_with(count, || Title {
                node: FocusNode::with_debug_label("menu title"),
                anchor: SubtreeAnchor::new(),
            });
            shown.platform = platform;
            shown.direction = direction;
            (
                left_over,
                std::mem::replace(&mut shown.menus, Rc::clone(&menus)),
                std::mem::replace(&mut shown.keys, Rc::clone(&keys)),
                std::mem::replace(&mut shown.chain, chain),
                std::mem::replace(&mut shown.style, Rc::clone(&view.style)),
            )
        };
        drop(outgoing);
        let commands = menus.iter().flat_map(BarMenu::commands);
        let bound = keys.iter().flatten().cloned();
        self.unbound.report(commands.zip(bound), platform);
        if in_system {
            self.publish_after_the_frame();
        }
        let titles: Vec<BoxedView> = menus
            .iter()
            .filter(|_| !in_system)
            .enumerate()
            .map(|(index, menu)| self.title(index, menu, &view.style))
            .collect();
        let content = BarContent {
            content: PageMarkScope::new(Rc::clone(&self.bar.marks), view.child.clone()).boxed(),
            child: Navigator::new(self.bar.navigator.clone()).boxed(),
        };
        let mut parts: Vec<BoxedView> = Vec::with_capacity(2);
        if !titles.is_empty() {
            let strip = Semantics::new()
                .container(true)
                .role(SemanticsRole::MenuBar)
                .child(
                    Stack::new(vec![
                        Positioned::fill(self.backdrop(view.style.surface)).boxed(),
                        Wrap::new(titles).boxed(),
                    ])
                    // As wide as the strip, where the titles are read from the right.
                    .fit(StackFit::Passthrough),
                );
            parts.push(strip.boxed());
        }
        parts.push(Expanded::new(content).boxed());
        let bar = Rc::clone(&self.bar);
        Focus::new(Column::new(parts).cross_axis_alignment(CrossAxisAlignment::Stretch))
            .focus_node(Rc::clone(&self.keys))
            .can_request_focus(false)
            .debug_label("MenuBar")
            .on_key_event(move |ctx, event| bar.key(ctx, event))
    }
}

impl MenuBarState {
    /// Give the system the menus just built: once the frame is through, since
    /// one that is not leaves the bar as it was.
    fn publish_after_the_frame(&self) {
        let bar = Rc::downgrade(&self.bar);
        let publish = move |_: &_| {
            let Some(bar) = bar.upgrade() else {
                return;
            };
            let (menus, keys) = {
                let shown = bar.shown.borrow();
                (Rc::clone(&shown.menus), Rc::clone(&shown.keys))
            };
            if let Some(system) = &bar.system {
                system.publish(&menus, &keys);
            }
        };
        let scheduled = self
            .post_frame
            .as_ref()
            .map(|frame| frame.schedule(publish));
        if !matches!(scheduled, Some(Ok(()))) {
            tracing::debug!("a menu bar whose window is closing gives the system no menus");
        }
    }

    /// The strip beside its titles. A press there closes an open menu, as one
    /// on the content does: no barrier of the menu stands over the strip.
    fn backdrop(&self, surface: Color) -> impl IntoView + use<> {
        let bar = Rc::clone(&self.bar);
        Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(move |_ctx, _dispatch| {
                if bar.session.is_open() {
                    bar.leave();
                }
            })
            .child(ColoredBox::new(surface))
    }

    /// The title of `menu`. A press opens its menu or closes it, and with a
    /// menu open the pointer opens the one it comes to.
    fn title(&self, index: usize, menu: &BarMenu, style: &MenuBarStyle) -> BoxedView {
        let title = self.bar.title(index);
        let Some(Title { node, anchor }) = title else {
            return ColoredBox::new(style.surface).boxed();
        };
        let is_open = self.bar.open_index() == Some(index);
        let words = Padding::new(style.title_padding).child(
            ExcludeSemantics::new()
                .child(Text::new(menu.title.to_string()).style(style.title.clone())),
        );
        // Opens the menu or closes it, and leaves one that is so already.
        let turn: Rc<dyn Fn(bool)> = {
            let bar = Rc::clone(&self.bar);
            Rc::new(move |opens| match bar.open_index() == Some(index) {
                true if !opens => bar.leave(),
                false if opens => bar.open(index, false),
                _ => {}
            })
        };
        let toggle: Rc<dyn Fn()> = {
            let (bar, turn) = (Rc::clone(&self.bar), Rc::clone(&turn));
            Rc::new(move || turn(bar.open_index() != Some(index)))
        };
        let (opens, closes) = (Rc::clone(&turn), turn);
        let bar = Rc::clone(&self.bar);
        let pressed = Rc::clone(&toggle);
        let face = TitleFace {
            node: Rc::clone(&node),
            is_open,
            highlight: style.highlight,
            surface: style.surface,
            words: words.boxed(),
        };
        let hears = Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(move |_ctx, dispatch| {
                if let PointerEvent::Down(press) = dispatch.local
                    && press.button() == PointerButton::PRIMARY
                {
                    pressed();
                }
            })
            .child(face);
        let hears = MouseRegion::new()
            .on_enter(move |_ctx, _source, _at| {
                if bar.open_index().is_some_and(|open| open != index) {
                    bar.open(index, false);
                }
            })
            .child(hears);
        AnchoredBox::new(
            anchor,
            Semantics::new()
                .container(true)
                .role(SemanticsRole::MenuItem)
                .label(&*menu.title)
                .has_popup(HasPopup::Menu)
                .expandable(is_open, move |_ctx| opens(true), move |_ctx| closes(false))
                .on_click(move |_ctx| toggle())
                .child(hears),
        )
        .boxed()
    }
}

/// A title as it is drawn: highlighted while its menu is open, the pointer is
/// on it or it has the focus.
#[derive(Clone, StatefulView)]
struct TitleFace {
    node: Rc<FocusNode>,
    is_open: bool,
    highlight: Color,
    surface: Color,
    words: BoxedView,
}

struct TitleFaceState {
    hovered: Signal<bool>,
    focused: Signal<bool>,
}

impl StatefulView for TitleFace {
    type State = TitleFaceState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        TitleFaceState {
            hovered: ctx.signal(false),
            focused: ctx.signal(false),
        }
    }
}

impl ViewState<TitleFace> for TitleFaceState {
    fn build(&self, view: &TitleFace, ctx: &dyn BuildContext) -> impl IntoView {
        let lit = view.is_open || self.hovered.get(ctx) || self.focused.get(ctx);
        let color = if lit { view.highlight } else { view.surface };
        let (hovered, focused) = (self.hovered, self.focused);
        let face = MouseRegion::new()
            .on_enter(move |ctx, _source, _at| hovered.set(ctx, true))
            .on_exit(move |ctx, _source, _at| hovered.set(ctx, false))
            .child(ColoredBox::new(color).child(view.words.clone()));
        // The strip is reached by F10, not by Tab: Tab goes through the
        // content.
        Focus::new(face)
            .focus_node(Rc::clone(&view.node))
            .skip_traversal(true)
            .on_focus_change(move |ctx, has| focused.set(ctx, has))
            .debug_label("menu title")
    }
}

/// The page of the menus' route: the panel of the menu that is open now.
#[derive(Clone, StatefulView)]
struct BarPage {
    page: Rc<OpenPage>,
}

struct BarPageState;

impl StatefulView for BarPage {
    type State = BarPageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        drop(self.page.page.replace(Some(ctx.rebuild_handle())));
        BarPageState
    }
}

impl ViewState<BarPage> for BarPageState {
    fn build(&self, view: &BarPage, _ctx: &dyn BuildContext) -> impl IntoView {
        view.page.panel.borrow().clone()
    }
}

/// Hands the content of the bar to its page below the menus' navigator, which
/// keeps the page across builds of the bar.
#[derive(Clone)]
struct BarContent {
    content: BoxedView,
    child: BoxedView,
}

impl fmt::Debug for BarContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BarContent").finish_non_exhaustive()
    }
}

impl InheritedView for BarContent {
    type Data = BoxedView;

    fn data(&self) -> &Self::Data {
        &self.content
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, _old: &Self) -> bool {
        true
    }
}

impl_inherited_view!(BarContent);

/// The first page of the menus' navigator: the content of the bar.
#[derive(Clone, StatelessView)]
struct ContentPage;

impl StatelessView for ContentPage {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        ctx.depend_on::<BarContent, _>(|bar| bar.content.clone())
            .expect("BUG: the bar puts its content above its navigator")
    }
}

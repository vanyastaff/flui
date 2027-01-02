//! The application's menu bar while the loop runs: the standard menus of
//! [`standard_menus`] with the entries of the window the user works in
//! ([`joined_menus`]), as `NSMenu`s (ADR-0535 §1, ADR-0557 §7 to §11).
//!
//! AppKit looks for a key in these menus after the content of the window left it
//! (`owner::apple::key_route`). The content binds the keys of the application's
//! entries, so one acts here only on a key the user gave it in System Settings,
//! and on its own where no content heard it: a panel of the system has the keyboard.
//!
//! [`standard_menus`]: crate::owner::apple::standard_menus
//! [`joined_menus`]: crate::owner::apple::joined_menus

use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::rc::{Rc, Weak};

use flui_platform::WindowId;
use flui_platform::input::keyboard::Modifiers;
use flui_platform::menu::{MenuBarEvent, MenuBarPicture, MenuEntryId, MenuMark};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSMenu,
    NSMenuDelegate, NSMenuItem, NSRunningApplication,
};
use objc2_foundation::{NSBundle, NSInteger, NSObject, NSObjectProtocol, NSString};

use super::WindowRegistry;
use crate::owner::apple::joined_menus::{
    BarOwner, Equivalent, JoinedColumn, JoinedRow, Title, acts_on_offered_key, joined,
};
use crate::owner::apple::standard_menus::{Beside, MenuRole, Row, columns};
use crate::owner::panic_boundary::{AfterPanic, ContainedIvars, os_entry};
use crate::window::apple::macos::MacOSWindow;

/// The application's bar, from before the loop runs: windows say here what they
/// have in it.
#[derive(Debug)]
pub(crate) struct MenuBar {
    windows: WindowRegistry,
    owner: RefCell<BarOwner>,
    /// The bar this process installed.
    installed_menu_bar: RefCell<Option<InstalledMenuBar>>,
    /// The menus are not those of the window in front any more.
    is_stale: Cell<bool>,
    /// The user is in a menu of the bar, and may go from one to the next.
    is_open: Cell<bool>,
    /// [`Self::settle`] is to come.
    settles: Cell<bool>,
}

/// The bar AppKit has.
#[derive(Debug)]
struct InstalledMenuBar {
    app: Retained<NSApplication>,
    bar: Retained<NSMenu>,
    language: String,
    name: String,
    /// The menus in it and what each was made of.
    drawn: Vec<(JoinedColumn, Retained<NSMenuItem>)>,
    /// The delegate of its menus and the target of the application's entries, both
    /// of which AppKit holds weakly: the last to go.
    keeper: Retained<Keeper>,
}

/// Takes the bar away as it is dropped.
#[derive(Debug)]
pub(super) struct Hold(Rc<MenuBar>);

impl Drop for Hold {
    fn drop(&mut self) {
        let installed_menu_bar = self.0.installed_menu_bar.take();
        let Some(InstalledMenuBar { app, bar, .. }) = &installed_menu_bar else {
            return;
        };
        let is_ours = app
            .mainMenu()
            .is_some_and(|now| Retained::as_ptr(&now) == Retained::as_ptr(bar));
        if is_ours {
            app.setMainMenu(None);
            app.setServicesMenu(None);
            app.setWindowsMenu(None);
            app.setHelpMenu(None);
        }
    }
}

impl MenuBar {
    pub(crate) fn new(windows: WindowRegistry) -> Rc<Self> {
        Rc::new(Self {
            windows,
            owner: RefCell::default(),
            installed_menu_bar: RefCell::new(None),
            is_stale: Cell::new(false),
            is_open: Cell::new(false),
            settles: Cell::new(false),
        })
    }

    /// Install the menus, in the language macOS chose for the application; `None`
    /// in a process that has a main menu, which it keeps.
    pub(super) fn install(
        self: &Rc<Self>,
        app: &NSApplication,
        main: MainThreadMarker,
    ) -> Option<Hold> {
        if app.mainMenu().is_some() {
            return None;
        }
        let language = NSBundle::mainBundle()
            .preferredLocalizations()
            .firstObject()
            .map_or_default(|tag| tag.to_string());
        let name = NSRunningApplication::currentApplication()
            .localizedName()
            .map_or_default(|name| name.to_string());
        let bar = NSMenu::new(main);
        self.installed_menu_bar.replace(Some(InstalledMenuBar {
            app: app.retain(),
            bar: bar.clone(),
            keeper: Keeper::new(Rc::downgrade(self), main),
            language,
            name,
            drawn: Vec::new(),
        }));
        self.settles.set(false);
        let hold = Hold(Rc::clone(self));
        self.draw(main);
        app.setMainMenu(Some(&bar));
        Some(hold)
    }

    /// `window`, which has `menus`, became the key window.
    pub(crate) fn became_key(&self, window: WindowId, menus: Option<&MenuBarPicture>) {
        let changes = self.owner.borrow_mut().became_key(window, menus);
        self.redraw(changes);
    }

    /// `window` has `menus` from now on.
    pub(crate) fn changed(&self, window: WindowId, menus: Option<&MenuBarPicture>) {
        let changes = self.owner.borrow_mut().changed(window, menus);
        self.redraw(changes);
    }

    /// `window` closed.
    pub(crate) fn closed(&self, window: WindowId) {
        let changes = self.owner.borrow_mut().closed(window);
        self.redraw(changes);
    }

    /// Draw the bar once no menu of it is open, if `changes`.
    fn redraw(&self, changes: bool) {
        if changes {
            self.is_stale.set(true);
            self.settle_later();
        }
    }

    /// Call [`Self::settle`] once the run loop is in its default mode. A menu that is
    /// open runs the loop in another mode, and AppKit sends the action of the entry
    /// chosen in it before the loop goes on: no entry changes under the pointer, and
    /// none goes between the choice and its action.
    fn settle_later(&self) {
        let installed_menu_bar = self.installed_menu_bar.borrow();
        let Some(InstalledMenuBar { keeper, .. }) = installed_menu_bar.as_ref() else {
            // The bar is drawn as it is installed.
            return;
        };
        if self.settles.replace(true) {
            return;
        }
        // SAFETY: a method of the class without an argument; the run loop keeps the
        // object until it called it.
        unsafe {
            let () = msg_send![
                &**keeper,
                performSelector: sel!(settle),
                withObject: None::<&AnyObject>,
                afterDelay: 0.0_f64,
            ];
        }
    }

    /// No menu of the bar is open: the bar follows the window in front.
    fn settle(&self, main: MainThreadMarker) {
        self.settles.set(false);
        self.is_open.set(false);
        if self.is_stale.get() {
            self.draw(main);
        }
    }

    /// Put the menus of the window in front into the bar. A menu that stays the
    /// same stays the same `NSMenu`.
    fn draw(&self, main: MainThreadMarker) {
        self.is_stale.set(false);
        let mut installed_menu_bar = self.installed_menu_bar.borrow_mut();
        let Some(installed_menu_bar) = installed_menu_bar.as_mut() else {
            return;
        };
        let columns = {
            let mut owner = self.owner.borrow_mut();
            joined(columns(&installed_menu_bar.language), owner.draw())
        };
        let mut before = std::mem::take(&mut installed_menu_bar.drawn);
        let drawn = columns.into_iter().map(|column| {
            let kept = before.iter().position(|(had, _)| *had == column);
            let item = match kept {
                Some(at) => before.swap_remove(at).1,
                None => installed_menu_bar.menu(&column, main),
            };
            (column, item)
        });
        let drawn: Vec<_> = drawn.collect();
        installed_menu_bar.bar.removeAllItems();
        for (_, item) in &drawn {
            installed_menu_bar.bar.addItem(item);
        }
        installed_menu_bar.drawn = drawn;
    }

    /// Whether entry `id` acts on the key the bar is offered, if it is offered one.
    fn acts_on_offered_key(&self, id: MenuEntryId, has_users_key: bool) -> bool {
        let offers = MacOSWindow::offers_the_handlers_key;
        let mut windows = self.windows.walk();
        let is_a_windows = windows.any(|it| MacOSWindow::among(&*it).is_some_and(offers));
        let installed_menu_bar = self.installed_menu_bar.borrow();
        let drawn = installed_menu_bar.iter().flat_map(|bar| &bar.drawn);
        acts_on_offered_key(
            drawn.map(|(column, _)| column),
            id,
            is_a_windows,
            has_users_key,
        )
    }

    /// The window whose menus are on the screen, which another may be in front of
    /// already.
    fn with_window<R>(&self, act: impl FnOnce(&MacOSWindow) -> R) -> Option<R> {
        let id = self.owner.borrow().drawn()?;
        let window = self.windows.get(id)?;
        MacOSWindow::among(&*window).map(act)
    }
}

impl InstalledMenuBar {
    /// `column` as an item of the bar with its menu under it, told to AppKit where
    /// it fills the menu.
    fn menu(&self, column: &JoinedColumn, main: MainThreadMarker) -> Retained<NSMenuItem> {
        let menu = self.submenu(&column.title, &column.rows, main);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*self.keeper)));
        match column.role {
            Some(MenuRole::Windows) => self.app.setWindowsMenu(Some(&menu)),
            Some(MenuRole::Help) => self.app.setHelpMenu(Some(&menu)),
            None => {}
        }
        under(&menu, main)
    }

    fn submenu(&self, title: &str, rows: &[JoinedRow], main: MainThreadMarker) -> Retained<NSMenu> {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(main), &NSString::from_str(title));
        for row in rows {
            menu.addItem(&self.item(row, main));
        }
        menu
    }

    fn item(&self, row: &JoinedRow, main: MainThreadMarker) -> Retained<NSMenuItem> {
        match row {
            JoinedRow::Separator => NSMenuItem::separatorItem(main),
            JoinedRow::Standard { row, has_key } => self.standard(*row, *has_key, main),
            JoinedRow::Submenu { label, rows } => under(&self.submenu(label, rows, main), main),
            JoinedRow::Own {
                id,
                title,
                mark,
                key,
                ..
            } => {
                let item = NSMenuItem::new(main);
                let title = match title {
                    Title::Own(label) => NSString::from_str(label),
                    Title::Standard(title) => self.named(title),
                };
                item.setTitle(&title);
                item.setTag(tag(*id));
                // SAFETY: the target is an object of the class below, which has the
                // action, and takes the item as its sender. The bar lets go of its
                // items before the target.
                unsafe {
                    item.setTarget(Some(&self.keeper));
                    item.setAction(Some(sel!(chooseEntry:)));
                }
                let is_set = matches!(mark, Some(MenuMark::Check(true) | MenuMark::Radio(true)));
                item.setState(if is_set {
                    NSControlStateValueOn
                } else {
                    NSControlStateValueOff
                });
                if let Some(Equivalent { letter, modifiers }) = key {
                    set_key(&item, letter, flags(*modifiers));
                }
                item
            }
        }
    }

    fn standard(&self, row: Row, has_key: bool, main: MainThreadMarker) -> Retained<NSMenuItem> {
        match row {
            Row::Separator => NSMenuItem::separatorItem(main),
            Row::Services(title) => {
                let services = self.submenu(title, &[], main);
                self.app.setServicesMenu(Some(&services));
                under(&services, main)
            }
            Row::Entry {
                title,
                selector,
                key,
            } => {
                let item = NSMenuItem::new(main);
                item.setTitle(&self.named(title));
                set_action(&item, selector);
                if let Some((letter, beside)) = key.filter(|_| has_key) {
                    let beside = match beside {
                        Beside::Nothing => NSEventModifierFlags::empty(),
                        Beside::Shift => NSEventModifierFlags::Shift,
                        Beside::Option => NSEventModifierFlags::Option,
                        Beside::Control => NSEventModifierFlags::Control,
                    };
                    set_key(&item, letter, NSEventModifierFlags::Command | beside);
                }
                item
            }
        }
    }

    /// `title` with the application's name in it.
    fn named(&self, title: &str) -> Retained<NSString> {
        NSString::from_str(&title.replace("{}", &self.name))
    }
}

/// An item that opens `menu`.
fn under(menu: &NSMenu, main: MainThreadMarker) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(main);
    item.setTitle(&menu.title());
    item.setSubmenu(Some(menu));
    item
}

fn set_key(item: &NSMenuItem, letter: &str, modifiers: NSEventModifierFlags) {
    item.setKeyEquivalent(&NSString::from_str(letter));
    item.setKeyEquivalentModifierMask(modifiers);
}

fn flags(modifiers: Modifiers) -> NSEventModifierFlags {
    let held = [
        (Modifiers::META, NSEventModifierFlags::Command),
        (Modifiers::SHIFT, NSEventModifierFlags::Shift),
        (Modifiers::ALT, NSEventModifierFlags::Option),
        (Modifiers::CONTROL, NSEventModifierFlags::Control),
    ];
    let held = held.into_iter().filter(|(one, _)| modifiers.contains(*one));
    held.fold(NSEventModifierFlags::empty(), |all, (_, flag)| all | flag)
}

/// `id` as an item carries it.
fn tag(id: MenuEntryId) -> NSInteger {
    NSInteger::try_from(id.get().get()).expect("BUG: a tag of macOS has 64 bits")
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements; the ivars are Rust values
    // the class drops in its `dealloc` (`ContainedIvars`), and AppKit sends a menu's
    // delegate and an item's target their methods on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUIMenuBarKeeper"]
    #[ivars = ContainedIvars<Weak<MenuBar>>]
    /// Hears the menus of the bar: their delegate, and the target of the
    /// application's entries.
    #[derive(Debug)]
    struct Keeper;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for Keeper {}

    // SAFETY: the method has the signature `NSMenuDelegate` declares.
    unsafe impl NSMenuDelegate for Keeper {
        // Before AppKit asks which entries can be chosen, as `menuWillOpen:` is not;
        // and before it looks for a key in the menu. The window hears of the first
        // menu alone where the user goes from one to the next: the others are of the
        // same picture.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _menu: &NSMenu) {
            os_entry("menuNeedsUpdate:", (), AfterPanic::Answer(|()| ()), || {
                if self.ivars().upgrade().is_some_and(|bar| !bar.is_open.get()) {
                    self.tell(MenuBarEvent::Opened);
                }
            });
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            os_entry("menuWillOpen:", (), AfterPanic::Answer(|()| ()), || {
                if let Some(bar) = self.ivars().upgrade() {
                    bar.is_open.set(true);
                    bar.settle_later();
                }
            });
        }
    }

    impl Keeper {
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            os_entry("validateMenuItem:", (), AfterPanic::Answer(|()| false), || {
                self.offers(item)
            })
        }

        #[unsafe(method(chooseEntry:))]
        fn choose_entry(&self, item: &NSMenuItem) {
            os_entry("chooseEntry:", (), AfterPanic::Answer(|()| ()), || {
                if let Some(id) = id_of(item) {
                    self.tell(MenuBarEvent::Chosen(id));
                }
            });
        }

        #[unsafe(method(settle))]
        fn settle(&self) {
            os_entry("the settling of the menu bar", (), AfterPanic::Answer(|()| ()), || {
                if let Some(bar) = self.ivars().upgrade() {
                    bar.settle(self.mtm());
                }
            });
        }
    }
);

fn id_of(item: &NSMenuItem) -> Option<MenuEntryId> {
    MenuEntryId::from_system(i64::try_from(item.tag()).ok()?)
}

impl Keeper {
    fn new(bar: Weak<MenuBar>, main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(ContainedIvars::new(bar));
        // SAFETY: `init` is `NSObject`'s designated initializer, sent once to the
        // instance just allocated with its ivars set.
        unsafe { msg_send![super(this), init] }
    }

    fn tell(&self, event: MenuBarEvent) {
        let bar = self.ivars().upgrade();
        let told = bar.and_then(|bar| bar.with_window(|window| window.menu_bar_event(event)));
        if told.is_none() && event != MenuBarEvent::Opened {
            tracing::debug!(?event, "the window whose menus these were is gone");
        }
    }

    /// Whether the entry of `item` can be chosen: none while a dialog of the system
    /// holds the application, as AppKit does with the entries of a window, and none
    /// by its own key where the content hears that key.
    fn offers(&self, item: &NSMenuItem) -> bool {
        let app = NSApplication::sharedApplication(self.mtm());
        if app.modalWindow().is_some() {
            return false;
        }
        let (Some(id), Some(bar)) = (id_of(item), self.ivars().upgrade()) else {
            return false;
        };
        if !bar.acts_on_offered_key(id, !item.userKeyEquivalent().is_empty()) {
            return false;
        }
        let answer = bar.with_window(|window| window.is_menu_entry_enabled(id));
        answer.unwrap_or(false)
    }
}

/// `item` sends `selector` along the responder chain, whose first object that has it
/// acts for it and says whether the item is enabled.
fn set_action(item: &NSMenuItem, selector: &str) {
    let name = CString::new(selector).expect("BUG: a selector of the table has no zero");
    // SAFETY: each selector of the table is an action, which takes the sender alone.
    unsafe { item.setAction(Some(Sel::register(&name))) };
}

//! Status icons as `NSStatusItem`s of the menu bar (ADR-0534).
//!
//! An item always has its menu (`statusItem.menu`), the one form each macOS shows:
//! macOS 27 tells an application of a press on an item only within a session of its
//! own. So no default command is performed by a press here; the user finds it in
//! the menu.
//!
//! AppKit runs an open menu on the main thread, in a mode of the run loop the
//! host's turns go on in, so the application may change its icon meanwhile. The
//! picture and the text change at once, the menu once it closed. macOS says
//! nothing of an item the user forbade or that found no room, so an icon is
//! [`Presence::Unconfirmed`].

use std::cell::{Cell, RefCell};

use flui_foundation::panic::{AfterPanic, ContainedIvars, os_entry};
use flui_platform::menu::{MenuEntryId, MenuMark, MenuPicture, PictureEntry, PictureKind};
use flui_platform::{IconImage, SystemFailure};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageRep, NSControlStateValueOff, NSControlStateValueOn,
    NSDeviceRGBColorSpace, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{NSSize, NSString};

use crate::status_icon::{
    Presence, StatusArea, StatusDrawing, StatusError, StatusFeed, StatusHold, StatusIconId,
    StatusPicture,
};

/// The side of an icon in the menu bar, in points.
const SIDE: u16 = 18;

/// The menu bar.
pub(crate) struct MenuBar(MainThreadMarker);

impl MenuBar {
    pub(crate) fn new(mtm: MainThreadMarker) -> Self {
        Self(mtm)
    }
}

impl StatusArea for MenuBar {
    fn show(
        &self,
        id: &StatusIconId,
        drawing: StatusDrawing,
        feed: StatusFeed,
    ) -> Result<Box<dyn StatusHold>, StatusError> {
        // Before the item, which shows an empty place without it.
        let image = image(&drawing.picture)?;
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        // Where the user moved it to is kept by this name.
        item.setAutosaveName(Some(&NSString::from_str(id.as_str())));
        let keeper = Keeper::new(
            self.0,
            Icon {
                item,
                menu: RefCell::new(drawing.menu.clone()),
                drawing: RefCell::new(drawing),
                feed: feed.clone(),
                is_open: Cell::new(false),
                is_menu_due: Cell::new(false),
            },
        );
        keeper.draw(&image);
        keeper.set_menu();
        feed.presence(Presence::Unconfirmed);
        Ok(Box::new(MenuBarItem(keeper)))
    }
}

/// An item of the menu bar, there until this is dropped.
struct MenuBarItem(Retained<Keeper>);

impl StatusHold for MenuBarItem {
    fn update(&self, drawing: StatusDrawing) {
        let icon = self.0.ivars();
        let before = icon.drawing.replace(drawing);
        let (is_other_picture, is_other_menu) = {
            let now = icon.drawing.borrow();
            (
                before.picture != now.picture || before.text != now.text,
                before.menu != now.menu,
            )
        };
        if is_other_picture {
            let picture = icon.drawing.borrow().picture.clone();
            match image(&picture) {
                Ok(image) => self.0.draw(&image),
                Err(error) => tracing::warn!(%error, "a status icon keeps its picture"),
            }
        }
        if is_other_menu {
            icon.is_menu_due.set(true);
            if !icon.is_open.get() {
                self.0.set_menu();
            }
        }
    }
}

impl Drop for MenuBarItem {
    fn drop(&mut self) {
        let icon = self.0.ivars();
        icon.is_menu_due.set(false);
        let item = &icon.item;
        if let Some(menu) = item.menu(self.0.mtm()) {
            menu.cancelTracking();
            menu.setDelegate(None);
        }
        item.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(item);
    }
}

/// One icon as its [`Keeper`] knows it.
struct Icon {
    item: Retained<NSStatusItem>,
    /// What is to be shown; the menu may still be the one before.
    drawing: RefCell<StatusDrawing>,
    feed: StatusFeed,
    /// The menu is open, or closed and its choice may still come.
    is_open: Cell<bool>,
    /// What the item's menu shows.
    menu: RefCell<MenuPicture>,
    /// The item has the menu before.
    is_menu_due: Cell<bool>,
}

define_class!(
    /// Hears an icon's menu: the delegate of the menu and the target of its
    /// entries, both of which hold it weakly.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FluiSystemStatusIcon"]
    #[ivars = ContainedIvars<Icon>]
    struct Keeper;

    unsafe impl NSObjectProtocol for Keeper {}

    unsafe impl NSMenuDelegate for Keeper {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            os_entry("menuWillOpen:", (), AfterPanic::Answer(|()| ()), || {
                self.opened();
            });
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            os_entry("menuDidClose:", (), AfterPanic::Answer(|()| ()), || {
                // AppKit sends the entry's action after this, before the run loop
                // goes on: what the menu shows is let go of behind it.
                // SAFETY: a method of this class without an argument; the run loop
                // keeps this object until it called it.
                unsafe {
                    let () = msg_send![
                        self,
                        performSelector: sel!(menuSettled),
                        withObject: None::<&AnyObject>,
                        afterDelay: 0.0_f64
                    ];
                }
            });
        }
    }

    impl Keeper {
        #[unsafe(method(menuSettled))]
        fn menu_settled(&self) {
            os_entry("menuSettled", (), AfterPanic::Answer(|()| ()), || {
                self.settled();
            });
        }

        #[unsafe(method(choose:))]
        fn choose(&self, entry: &NSMenuItem) {
            os_entry("choose:", (), AfterPanic::Answer(|()| ()), || {
                if let Some(id) = i64::try_from(entry.tag())
                    .ok()
                    .and_then(MenuEntryId::from_system)
                {
                    self.ivars().feed.chosen(id, None);
                }
            });
        }
    }
);

impl Keeper {
    fn new(mtm: MainThreadMarker, icon: Icon) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ContainedIvars::new(icon));
        // SAFETY: `NSObject`'s `init`, on an instance whose ivars are set.
        unsafe { msg_send![super(this), init] }
    }

    fn draw(&self, image: &NSImage) {
        let icon = self.ivars();
        let text = NSString::from_str(&icon.drawing.borrow().text);
        // What VoiceOver says of the item.
        image.setAccessibilityDescription(Some(&text));
        if let Some(button) = icon.item.button(self.mtm()) {
            button.setImage(Some(image));
            button.setToolTip(Some(&text));
        }
    }

    /// Give the item the menu to be shown.
    fn set_menu(&self) {
        let icon = self.ivars();
        let picture = icon.drawing.borrow().menu.clone();
        let menu = self.menu_of(picture.entries());
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        icon.item.setMenu(Some(&menu));
        icon.menu.replace(picture);
        icon.is_menu_due.set(false);
    }

    fn menu_of(&self, entries: &[PictureEntry]) -> Retained<NSMenu> {
        let mtm = self.mtm();
        let menu = NSMenu::new(mtm);
        // Whether an entry can be chosen is what it says, not whether AppKit finds
        // its target.
        menu.setAutoenablesItems(false);
        for entry in entries {
            let item = match &entry.kind {
                PictureKind::Separator => NSMenuItem::separatorItem(mtm),
                PictureKind::Command {
                    label,
                    is_enabled,
                    mark,
                    ..
                } => {
                    let item = titled(mtm, label);
                    // SAFETY: this class has the method, which takes the entry; the
                    // entry holds its target weakly.
                    unsafe {
                        item.setAction(Some(sel!(choose:)));
                        item.setTarget(Some(self));
                    }
                    item.setTag(
                        isize::try_from(entry.id.get().get()).expect("BUG: an id fits an `i32`"),
                    );
                    item.setEnabled(*is_enabled);
                    let is_set =
                        matches!(mark, Some(MenuMark::Check(true) | MenuMark::Radio(true)));
                    item.setState(if is_set {
                        NSControlStateValueOn
                    } else {
                        NSControlStateValueOff
                    });
                    item
                }
                PictureKind::Submenu { label, entries } => {
                    let item = titled(mtm, label);
                    item.setSubmenu(Some(&self.menu_of(entries)));
                    item
                }
            };
            menu.addItem(&item);
        }
        menu
    }

    fn opened(&self) {
        let icon = self.ivars();
        icon.is_open.set(true);
        let menu = icon.menu.borrow().clone();
        icon.feed.opened(menu);
    }

    /// The menu closed and its choice is told. The run loop says so in its default
    /// mode, so never while a menu is open.
    fn settled(&self) {
        let icon = self.ivars();
        icon.is_open.set(false);
        icon.feed.closed();
        if icon.is_menu_due.get() {
            self.set_menu();
        }
    }
}

/// An entry that says `label`.
fn titled(mtm: MainThreadMarker, label: &str) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(label));
    item
}

/// `picture` for the menu bar, at the scale of either display.
fn image(picture: &StatusPicture) -> Result<Retained<NSImage>, StatusError> {
    let side = f64::from(SIDE);
    let size = NSSize::new(side, side);
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    for pixels in [SIDE, SIDE * 2] {
        let bitmap = bitmap(&picture.icon().at_side(pixels))
            .ok_or(StatusError::System(SystemFailure::MalformedAnswer))?;
        bitmap.setSize(size);
        image.addRepresentation(&bitmap);
    }
    image.setTemplate(picture.is_stencil());
    Ok(image)
}

/// `None` where AppKit has no memory for it.
fn bitmap(image: &IconImage) -> Option<Retained<NSBitmapImageRep>> {
    let side = isize::try_from(image.side()).ok()?;
    // SAFETY: the planes pointer is null, so the representation allocates its own
    // buffer; `NSDeviceRGBColorSpace` is a constant of AppKit, which is loaded.
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            side,
            side,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            // The alpha is straight, as an `IconImage`'s is.
            NSBitmapFormat::AlphaNonpremultiplied,
            side * 4,
            32,
        )
    }?;
    let data = bitmap.bitmapData();
    if data.is_null() {
        return None;
    }
    // SAFETY: the representation allocated `side * 4` bytes for each of `side` rows,
    // which an `IconImage` of that side holds exactly; `bitmap` keeps them across
    // the copy.
    unsafe {
        std::ptr::copy_nonoverlapping(image.rgba().as_ptr(), data, image.rgba().len());
    }
    Some(bitmap)
}

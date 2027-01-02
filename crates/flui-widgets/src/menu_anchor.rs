//! [`MenuAnchor`]: a menu that hangs from the view that opens it, such as a
//! button, shown as a popup route of the nearest navigator.
//!
//! The Flutter counterpart is `MenuAnchor` (flutter/flutter@3.50.3,
//! `packages/flutter/lib/src/material/menu_anchor.dart`, over `RawMenuAnchor`
//! in `widgets/raw_menu_anchor.dart`). Where this one differs:
//!
//! - The items are [`GestureCommand`]s, performed through the
//!   [`Actions`](crate::Actions) chain where the anchor is mounted, so a menu
//!   item, a key and assistive technology perform the same intent; Flutter's
//!   `menuChildren` are free widgets with their own `onPressed`.
//! - The [`MenuHandle`] exists only inside the anchor's builder, so there is
//!   no controller to open before it is attached (Flutter's
//!   `MenuController.open` asserts on an unattached controller in debug and
//!   throws a null-check error in release, `raw_menu_anchor.dart:1050`).
//! - Opening and closing rebuild the anchor alone, however the menu closed
//!   (a choice, Escape, a tap outside, the navigator removing it), so a
//!   builder that reads [`MenuHandle::is_open`] is never stale; Flutter's
//!   anchor rebuilds through `setState`, deferred to after the frame when the
//!   change comes during one (`raw_menu_anchor.dart:574`).
//! - The menu is the crate's popup menu: placed below the anchor, flipped
//!   above it without room, kept on the monitor where the window shows popups
//!   past its edge and else inside the overlay less the keyboard and the
//!   safe area, with the arrow keys, Home, End, Escape and the focus restored
//!   on close.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::geometry::Offset;
use flui_foundation::{CreationSite, TextDirection};
use flui_objects::SubtreeAnchor;
use flui_rendering::pipeline::PipelineCell;
use flui_view::BoxedView;
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;

use crate::anchored_box::AnchoredBox;
use crate::interaction::actions::EnclosingActions;
use crate::interaction::{
    GestureCommand, Menu, MenuCause, MenuEntry, MenuRequest, Shortcuts, UnboundKeys, menu_items,
};
use crate::localization::Directionality;
use crate::navigator::NavigatorHandle;
use crate::popup_menu::{MenuSession, MenuStyle, Presenter};

/// What builds the view a menu hangs from, given the handle that opens it.
type AnchorBuilder = Rc<dyn Fn(MenuHandle, &dyn BuildContext) -> BoxedView>;

/// A menu of commands that hangs from the view its builder returns.
///
/// ```no_run
/// # use flui_view::{BoxedView, IntoView, ViewExt};
/// # use flui_widgets::prelude::*;
/// # use flui_widgets::{GestureCommand, MenuAnchor, RawButton};
/// # #[derive(Clone, Debug, flui_widgets::Intent)]
/// # enum Export { Csv, Pdf }
/// # let _ = {
/// MenuAnchor::new(|menu, _ctx| {
///     RawButton::new(Text::new("Export"))
///         .on_pressed(move |ctx| menu.toggle(ctx))
/// })
/// .item(GestureCommand::new("Export CSV", Export::Csv))
/// .item(GestureCommand::new("Export PDF", Export::Pdf))
/// # };
/// ```
///
/// The menu opens below the anchor's view, starting at the reading
/// direction's leading edge and moved by [`offset`](Self::offset), as a
/// popup route of the nearest navigator: opening it builds the menu and
/// rebuilds the anchor, and nothing else of the page. Choosing an item
/// closes the menu and performs its command's intent through the
/// [`Actions`](crate::Actions) chain where the anchor is mounted. Escape or
/// a tap outside closes it, and the tap does not reach what is under it
/// (the route's barrier; Flutter's `consumeOutsideTaps` is off by default,
/// and ADR-0424 §5's outside form, which would let it through, is not
/// built yet).
/// Unmounting the anchor closes its menu.
///
/// The anchor's position is read when the menu opens: a menu open while its
/// anchor moves stays where it opened, and an anchor rebuilt with other
/// items, style or offset shows them from the next opening.
#[derive(Clone, StatefulView)]
pub struct MenuAnchor {
    builder: AnchorBuilder,
    entries: Rc<Vec<MenuEntry>>,
    style: Option<Rc<MenuStyle>>,
    offset: Offset<f64>,
    #[view(site)]
    site: CreationSite,
}

impl MenuAnchor {
    /// An anchor with no items, hanging its menu from what `builder` returns.
    /// The builder runs in the anchor's `build`, each time a menu opens or
    /// closes among others, and gets the handle that opens the menu.
    #[must_use]
    #[track_caller]
    pub fn new<F, V>(builder: F) -> Self
    where
        F: Fn(MenuHandle, &dyn BuildContext) -> V + 'static,
        V: IntoView,
    {
        Self {
            builder: Rc::new(move |menu, ctx| builder(menu, ctx).into_view().boxed()),
            entries: Rc::new(Vec::new()),
            style: None,
            offset: Offset::ZERO,
            site: CreationSite::here(),
        }
    }

    /// Add `entry` at the end of the menu: a command, a
    /// [`MenuEntry::separator`] or a [`MenuEntry::submenu`].
    ///
    /// A command's keys perform it while the focus is in the anchor's view or
    /// in the open menu, and the menu shows the first of them. A key two
    /// commands have is the earlier one's, with a warning for the other.
    #[must_use]
    pub fn item(mut self, entry: impl Into<MenuEntry>) -> Self {
        Rc::make_mut(&mut self.entries).push(entry.into());
        self
    }

    fn commands(&self) -> impl Iterator<Item = &GestureCommand> + '_ {
        MenuEntry::commands(&self.entries).into_iter()
    }

    /// How the menu looks, in place of the theme-free [`MenuStyle::new`].
    #[must_use]
    pub fn style(mut self, style: MenuStyle) -> Self {
        self.style = Some(Rc::new(style));
        self
    }

    /// Stand the menu off its anchor: `dx` towards the reading direction's
    /// trailing side, `dy` the gap between the anchor and the menu on the
    /// side it opens, below or, flipped, above. Flutter's `alignmentOffset`
    /// drops its `dy` when the menu flips, so a flipped menu touches its
    /// anchor (`menu_anchor.dart:3527`). An offset that is not finite is
    /// ignored.
    #[must_use]
    pub fn offset(mut self, offset: Offset<f64>) -> Self {
        if offset.dx.is_finite() && offset.dy.is_finite() {
            self.offset = offset;
        }
        self
    }
}

impl fmt::Debug for MenuAnchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuAnchor")
            .field(
                "items",
                &self
                    .commands()
                    .map(GestureCommand::label)
                    .collect::<Vec<_>>(),
            )
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

/// What a mounted anchor shares with its handles.
struct AnchorShared {
    session: Rc<MenuSession>,
    /// How the last build would show the menu, and its items; `None` before
    /// the first build and after the anchor is gone.
    request: RefCell<Option<(Presenter, Menu)>>,
}

/// Opens and closes the menu of one mounted [`MenuAnchor`]: the handle its
/// builder gets. Clones share the menu.
#[derive(Clone)]
pub struct MenuHandle {
    shared: Rc<AnchorShared>,
}

impl MenuHandle {
    /// Whether the menu is open. The anchor rebuilds each time this changes,
    /// so its builder reads it like a signal.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.shared.session.is_open()
    }

    /// Open the menu, unless it has no items or the anchor is gone. A menu
    /// already open opens again from where the anchor is now.
    /// The event context is what proves the call is not part of a build.
    pub fn open(&self, _ctx: &mut EventContext<'_>) {
        // The request leaves the cell before it is shown: showing pushes a
        // route, whose page reads nothing of the anchor.
        let request = self
            .shared
            .request
            .borrow()
            .as_ref()
            .map(|(presenter, menu)| (presenter.clone(), menu.clone()));
        let Some((presenter, menu)) = request else {
            return;
        };
        if menu.items.is_empty() {
            return;
        }
        presenter.present(MenuRequest::new(menu, MenuCause::Anchor, None));
    }

    /// Close the menu, if it is open.
    pub fn close(&self, _ctx: &mut EventContext<'_>) {
        self.shared.session.close_current();
    }

    /// Open the menu when it is closed, close it when it is open.
    pub fn toggle(&self, ctx: &mut EventContext<'_>) {
        if self.is_open() {
            self.close(ctx);
        } else {
            self.open(ctx);
        }
    }
}

impl fmt::Debug for MenuHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuHandle")
            .field("open", &self.is_open())
            .finish_non_exhaustive()
    }
}

impl StatefulView for MenuAnchor {
    type State = MenuAnchorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        MenuAnchorState {
            anchor: SubtreeAnchor::new(),
            shared: Rc::new(AnchorShared {
                session: Rc::new(MenuSession::watched_by(ctx.rebuild_handle())),
                request: RefCell::new(None),
            }),
            owner: ctx.pipeline_owner(),
            unbound: UnboundKeys::default(),
        }
    }
}

/// What a mounted [`MenuAnchor`] keeps: where its view is, and its menu.
pub struct MenuAnchorState {
    anchor: SubtreeAnchor,
    shared: Rc<AnchorShared>,
    owner: Option<PipelineCell>,
    unbound: UnboundKeys,
}

impl fmt::Debug for MenuAnchorState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuAnchorState")
            .field("open", &self.shared.session.is_open())
            .finish_non_exhaustive()
    }
}

impl ViewState<MenuAnchor> for MenuAnchorState {
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.owner = ctx.pipeline_owner();
    }

    /// The anchor of an open menu is gone, so the menu closes with it, and
    /// a handle kept past it opens nothing.
    fn dispose(&mut self) {
        let outgoing = self.shared.request.take();
        drop(outgoing);
        self.shared.session.close_current();
    }

    fn build(&self, view: &MenuAnchor, ctx: &dyn BuildContext) -> impl IntoView {
        let chain = EnclosingActions::depend_on(ctx);
        let platform = PlatformConvention::of(ctx);
        let menu = menu_items(view.entries.iter(), chain.as_ref(), |command| {
            command.keys(platform).collect()
        });
        let items = Rc::clone(&menu.items);
        let bound = items.iter().map(|item| item.keys().to_vec());
        self.unbound.report(view.commands().zip(bound), platform);
        let presenter = Presenter {
            session: Rc::clone(&self.shared.session),
            navigator: NavigatorHandle::maybe_of(ctx),
            anchor: self.anchor.clone(),
            owner: self.owner.clone(),
            direction: Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr),
            style: view.style.clone(),
            offset: view.offset,
            name: "MenuAnchor",
        };
        let outgoing = self.shared.request.replace(Some((presenter, menu)));
        drop(outgoing);
        let handle = MenuHandle {
            shared: Rc::clone(&self.shared),
        };
        let content = AnchoredBox::new(self.anchor.clone(), (view.builder)(handle, ctx));
        items.iter().fold(Shortcuts::new(content), |keys, item| {
            item.keys().iter().fold(keys, |keys, activator| {
                keys.shared_shortcut(activator.clone(), item.shared_intent())
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::MenuAnchor;
    use crate::SizedBox;
    use crate::interaction::MenuEntry;

    #[test]
    fn menu_anchor_item_grows_in_place_and_preserves_cow_clones() {
        let base = MenuAnchor::new(|_menu, _ctx| SizedBox::shrink())
            .item(MenuEntry::separator())
            .item(MenuEntry::separator());
        assert_eq!(base.entries.len(), 2);

        // Cloning shares the buffer; extending one branch leaves the clone untouched.
        let snapshot = base.clone();
        let extended = base.item(MenuEntry::separator());
        assert_eq!(snapshot.entries.len(), 2);
        assert_eq!(extended.entries.len(), 3);
    }
}

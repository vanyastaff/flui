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
use flui_platform::TargetPlatform;
use flui_rendering::pipeline::PipelineCell;
use flui_view::BoxedView;
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;

use crate::anchored_box::AnchoredBox;
use crate::interaction::actions::EnclosingActions;
use crate::interaction::{
    GestureCommand, MenuCause, MenuEntry, MenuItem, MenuRequest, Shortcuts, SingleActivator,
    menu_items,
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
    entries: Rc<[MenuEntry]>,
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
            entries: Rc::from([]),
            style: None,
            offset: Offset::ZERO,
            site: CreationSite::here(),
        }
    }

    /// Add `entry` at the end of the menu: a command, or a
    /// [`MenuEntry::separator`].
    ///
    /// A command's keys perform it while the focus is in the anchor's view or
    /// in the open menu, and the menu shows the first of them. A key two
    /// commands have is the earlier one's, with a warning for the other.
    #[must_use]
    pub fn item(mut self, entry: impl Into<MenuEntry>) -> Self {
        let mut entries = self.entries.to_vec();
        entries.push(entry.into());
        self.entries = Rc::from(entries);
        self
    }

    fn commands(&self) -> impl Iterator<Item = &GestureCommand> + '_ {
        self.entries.iter().filter_map(MenuEntry::command)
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
    request: RefCell<Option<(Presenter, Rc<[MenuItem]>)>>,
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
            .map(|(presenter, items)| (presenter.clone(), Rc::clone(items)));
        let Some((presenter, items)) = request else {
            return;
        };
        if items.is_empty() {
            return;
        }
        presenter.present(MenuRequest::new(items, MenuCause::Anchor, None));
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
            reported: RefCell::default(),
        }
    }
}

/// What a mounted [`MenuAnchor`] keeps: where its view is, and its menu.
pub struct MenuAnchorState {
    anchor: SubtreeAnchor,
    shared: Rc<AnchorShared>,
    owner: Option<PipelineCell>,
    /// The keys the last build looked at, so that a rebuild reports only new
    /// ones that do nothing.
    reported: RefCell<Vec<SingleActivator>>,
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
        let items = menu_items(view.entries.iter(), chain.as_ref(), platform);
        self.report_unbound_keys(view, &items, platform);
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
        let outgoing = self
            .shared
            .request
            .replace(Some((presenter, Rc::clone(&items))));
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

impl MenuAnchorState {
    /// Report each key of a command that performs nothing: one the platform
    /// reserves, and one an earlier command of the menu has. Once a key, not
    /// at every build.
    fn report_unbound_keys(&self, view: &MenuAnchor, items: &[MenuItem], platform: TargetPlatform) {
        let already = self.reported.take();
        let mut seen = Vec::new();
        for (command, item) in view.commands().zip(items) {
            command.warn_reserved_keys(platform, &already);
            for key in command.keys(platform) {
                if !item.keys().contains(&key) && !already.contains(&key) {
                    tracing::warn!(
                        target: "flui.a11y",
                        command = command.label(),
                        ?key,
                        "a menu command's key is an earlier command's and does not perform it"
                    );
                }
            }
            seen.extend(command.resolved_keys(platform));
        }
        self.reported.replace(seen);
    }
}

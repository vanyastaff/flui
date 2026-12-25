# ADR-0536: A popup is a subtree of its window, drawn on a surface of its own that the host places

- **Status:** Proposed (2026-12-25)
- **Date:** 2026-12-25
- **Related:** [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) §2 (a menu, a context menu and a
  dropdown are a `PopupRoute`); [ADR-0424](ADR-0424-a-tap-is-classified-against-the-regions-on-the-path-of-its-down-by-the-binding.md) §5 (a route
  dismissed outside); [ADR-0446](ADR-0446-a-window-is-opened-through-a-context-capability-and-closes-with-its-owner.md) (a
  window of its own, with a tree of its own); [ADR-0534](ADR-0534-a-native-menu-is-a-value-and-a-status-icon-is-a-menu-with-a-picture.md)
  (a menu the system draws); [ADR-0063](ADR-0063-the-renderer-owns-its-surface-target.md) (the renderer owns each
  surface)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4), `JetBrains/compose-multiplatform-core@f39822e6` (v1.13.0-rc01),
  `zed-industries/gpui@cdd4e3f8`, `rust-windowing/winit@36731014`

## Context and problem statement

A menu, a dropdown, a context menu and a tooltip of FLUI are pages of a `PopupRoute` in their window's overlay,
placed by `flui_widgets::overlay::AnchoredPlacement` against the overlay less the keyboard and the safe area. A menu
opened near the window's edge is pushed inside it, shrunk or laid over its anchor, where every desktop toolkit shows
it past the edge (`docs/gaps.md`, "popups stay inside their window"). A dropdown of forty fonts in a window 300
pixels high scrolls in a box of 260.

Each desktop has a surface for this, and each differs in who places it, how it is dismissed and where its keys go:

- Wayland gives a client no global coordinates. A popup is an `xdg_popup` whose place the compositor solves from an
  `xdg_positioner`: an anchor rectangle on the parent, an anchor edge, a gravity, and which of flip, slide and resize
  it may do on each axis, in that order. A popup that takes the keyboard (`xdg_popup.grab`) needs the serial of a
  press or a key, only nests under another grabbing popup, and is dismissed by the compositor at any time with
  `popup_done`, topmost first.
- Win32 has an owned `WS_POPUP` with `WS_EX_NOACTIVATE`, whose owner stays active (`WM_MOUSEACTIVATE` answered
  `MA_NOACTIVATE`), placed by the application against a monitor's work area.
- AppKit has a non-activating `NSPanel` added as a child window at `NSPopUpMenuWindowLevel`; the parent stays key, so
  keys and the input method go to the parent.
- X11 has an override-redirect window of type `_NET_WM_WINDOW_TYPE_POPUP_MENU`, `_DROPDOWN_MENU` or `_TOOLTIP`, placed
  by the application against a RandR monitor, which hears an outside press only through a pointer grab.
- The web, Android and iOS have nothing a canvas application can put a page on outside its window.

What others ship has a defect on each of those lines. Flutter 3.50.4's popup and tooltip windows
(`PopupWindowController`, `TooltipWindowController`, experimental behind `windowing`) are windows of their own,
placed by a solver in Dart on Win32 and macOS and by GTK on Linux, two placements with two meanings; their Win32
dismissal destroys a popup whenever its parent is not the foreground window, which a submenu's parent never is
(`flutter/flutter@fd84ba6d packages/flutter/lib/src/widgets/_window_win32.dart:1155`), and closing a modal window with one open leaves its parent disabled
([flutter#195949](https://github.com/flutter/flutter/issues/195949)). Compose Multiplatform's `compose.layers.type=WINDOW`
gives a popup a window of its own and still places it against the window, clamped into it (`JetBrains/compose-multiplatform-core@f39822e6`
`compose/ui/ui/src/skikoMain/kotlin/androidx/compose/ui/window/Popup.skiko.kt:570`), so the menu never leaves; its tracker records content past the parent taking no mouse events on macOS
(CMP-10891) and popups left on top of other applications on Linux (CMP-10456). winit's unreleased master takes an xdg-style
positioner on Wayland, Win32 and macOS and has no X11 popup; GPUI takes one on Wayland alone, and its's dropped parent does not close its popups first, a protocol error
([gpui#830](https://github.com/zed-industries/gpui/issues/830)).

What does an application author write once, so that a menu leaves its window where the system can show it and stays
inside it where it cannot, with one meaning of where it goes?

## Decision drivers

- A popup near the edge shows whole where the screen has room for it.
- The author writes `MenuAnchor`, `ContextMenuArea`, a dropdown or a tooltip as today, on every host.
- One placement policy: the overlay, each host that places a popup itself and the Wayland positioner mean the same
  sides, alignment and adjustments.
- The popup's page keeps its context: the theme and media query above it, its focus in the window's focus tree, its
  semantics in the window's tree. No second tree copies state from the first.
- Every dismissal a system makes pops the route, once; no route stays open over a surface that is gone, and no
  surface outlives its route or its parent.
- No frame of delay on a host that places the popup itself; one compositor round trip on Wayland.

## Considered options

1. **A window of its own, with a tree of its own** (Flutter's `PopupWindow`, ADR-0446's `Windows::open`): the menu is
   the root of a second presentation.
2. **The same tree on a window the framework places in window coordinates** (Compose's window layers).
3. **The same tree, its page drawn on a surface of its own, placed by a positioner value the host solves**: the
   compositor on Wayland, one solver in `flui-platform` on every other desktop host, the same solver in the overlay
   where no surface is offered.

## Decision

Chosen option: 3, because it is the only one in which the page stays in its tree and the place is solved against the
screen, by one meaning, on every host.

1. **The placement moves down to `flui-platform` as `flui_platform::popup::PopupPlacement`**, the value that
   `AnchoredPlacement` is today: the ordered sides, the alignment along a side, the gap, the margin and what happens
   when no side has room (`NoFit::Shrink`, `NoFit::Overlap`). It maps to `xdg_positioner` one to one: a side is an
   anchor edge with the gravity away from it, the alignment is the anchor's corner along that edge, a fallback side
   is a flip on its axis, the shift along a side is a slide, and `NoFit::Shrink` is a resize. `PopupPlacement::solve`
   is the one solver: it takes the anchor, the child's size and the area, all in one coordinate space, and answers a
   `Placed` (the rectangle, the side, whether it covers its anchor). The overlay's `AnchoredLayout` calls it with the
   overlay's area; a host calls it with the work area of the monitor under the anchor's centre (not the parent's
   monitor, which Flutter's Win32 host takes), in the parent's logical coordinates. `AnchoredPlacement` and its
   `PlacementSide`, `PlacementAlignment` and `NoFit` in `flui-widgets` are deleted in the change that moves them;
   `flui-widgets` re-exports the platform's names.
2. **A window opens a popup surface through `PlatformWindow::open_popup(PopupOptions)`**, offered where
   `WindowCapabilities::popups` is available. `PopupOptions` holds the anchor rectangle in the parent's logical
   coordinates, the content size, the `PopupPlacement`, the parent (`PopupParent::Window` or
   `PopupParent::Popup(PopupId)`, for a submenu), the kind (`PopupKind::Menu`, `Dropdown`, `Tooltip`, which X11 names
   in the window type and a screen reader hears as the role) and the input that opened it, `Option<InputStamp>`. It
   answers a `PopupId` or a `PopupRefusal`; a refusal is not an error of the application, it moves the page into the
   overlay (item 6). `PopupCommand::Place(PopupOptions)` moves or resizes an open popup (`xdg_popup.reposition` from
   xdg-shell 3, a new popup below it), and `PopupCommand::Close` closes it and every popup above it.
3. **The host answers where the popup is.** `WindowEvent::Popup { popup, event }` on the parent window carries
   `PopupEvent::Placed(Placed)` in the parent's logical coordinates, with the scale of the monitor it is on, or
   `PopupEvent::Dismissed(PopupDismissal)`. A host that solves the placement itself answers `Placed` before
   `open_popup` returns; Wayland answers at the popup's first `configure`, reading the side from where the compositor
   put it. Nothing of the popup is drawn or hit before its `Placed`, and the page is laid out at the place answered,
   so what the user sees, what a press hits and what a screen reader reads are one rectangle.
4. **The page stays in its window's tree.** The `PopupRoute`'s page is built, laid out and hit-tested in the parent's
   element and render trees, at the answered rectangle in the parent's coordinates, which may lie past the window's
   edge. Its paint is a `Layer::Popup(PopupLayer)` naming the `PopupId`: the renderer leaves the subtree out of the
   parent's surface and draws it on the popup's surface, translated by the rectangle's origin, at that surface's
   scale, in the same frame. The popup's surface is transparent and larger than the page by the shadow it casts; its
   input region is the page. Its semantics stay in the parent window's tree, with bounds past the window where the
   page is.
5. **Input on a popup is input of its parent.** The host delivers a press, a move, a wheel turn and a key on a popup's
   surface as the parent window's, at the point translated into the parent's coordinates. The pointer crossing from
   the parent into its popup leaves neither; the keyboard moving to a grabbing popup on Wayland, or to a grabbed X11
   popup, is not the parent losing focus. So the focus tree, the gesture arena and the input method see one window,
   and on Win32 and AppKit, where the parent keeps the keys, nothing differs. A `Tooltip` takes no input
   (`WS_EX_TRANSPARENT`, `ignoresMouseEvents`, an empty input region) and never takes the focus.
6. **A popup goes on a surface where the host offers one, and into the overlay otherwise.** A `PopupRoute` whose page
   is anchored asks its window for a surface; without `popups`, after a `PopupRefusal`, on the web, Android and iOS,
   it lays the page in the overlay with the same `PopupPlacement` against the overlay's area, as today. The author's
   code is the same on each; `PopupRoute::inside_window` keeps a page in the overlay for an application that wants
   that.
7. **Every dismissal is the route's pop, and the route owns the surface.** A press outside every window of the
   application, `popup_done`, the parent hidden, minimized or closed, and the monitor removed reach the route as
   `PopupDismissed`, which pops it as a press on its barrier does (ADR-0330 §2), once: the route holds the `PopupId`
   and takes it out as it pops, so a second report finds nothing. A press inside the parent window lands on the
   route's barrier in the parent's overlay, as it does today. Popping the route closes its surface; a host closes a
   parent's popups, topmost first, before the parent's own surface goes. Each host hears the outside press its own
   way: the grab on Wayland and X11, the parent's `WM_ACTIVATEAPP` and its owner losing activation to another
   application's window on Win32, a local event monitor and `NSApplicationDidResignActiveNotification` on AppKit. A
   popup opened by no input (a timer, a screen reader's action) does not grab; it is dismissed when its parent stops
   being active.
8. **The input that opened a popup is named, never guessed.** A pointer press, a touch down and a key carry an
   `InputStamp` the host mints (the serial and seat on Wayland, the server time on X11, nothing elsewhere). The runtime
   records the stamp of the input whose dispatch pushed the route, and `open_popup` takes it. Wayland grabs with that
   serial and never with the seat's latest, which a later press would have replaced; a stamp older than the
   compositor accepts is answered by `popup_done`, so the route pops instead of standing without the keyboard.
9. **What each host does:** Wayland, an `xdg_popup` with `set_reactive` from xdg-shell 3; Win32, an owned `WS_POPUP`
   with `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`, shown `SW_SHOWNOACTIVATE`, `WM_MOUSEACTIVATE` answered `MA_NOACTIVATE`;
   AppKit, a borderless non-activating `NSPanel` that cannot become key, a child window at `NSPopUpMenuWindowLevel`,
   shown once its first frame is drawn; X11, an override-redirect window with its window type, `WM_TRANSIENT_FOR`, and
   a pointer and keyboard grab for a menu; headless, the shared solver against the screen its `WindowSpec` names, so a
   scenario reads where a menu went.

### Consequences

- Good, because a menu, a dropdown and a context menu leave the window on Windows, macOS, X11 and Wayland with no
  change to the code that opens them.
- Good, because placement has one meaning: the overlay, the hosts that solve it and the compositor read the same
  value, and a test of the solver holds the overlay and three hosts at once.
- Good, because nothing is copied: the page reads the theme, the focus and the semantics of the tree it is in, and a
  screen reader finds the menu in the window that opened it.
- Good, because the defects cited above have no place to live: no second dismissal rule per host decides for the
  route, a submenu's parent being inactive closes nothing, and a parent's popups go before it.
- Bad, because the renderer draws one frame onto several surfaces, each with its own swap chain, scale and damage,
  which no frame does today.
- Bad, because the solver on Wayland is the compositor's: it may resize where FLUI would have overlapped, and it keeps
  no memory of the last side (`FLIP_BACK_SLACK`), so a popup there can flip as its anchor moves past the threshold.
- Bad, because a popup on a monitor of another scale is laid out in the parent's logical pixels and drawn at its own
  scale, so a page's hairline may land between device pixels there.
- Neutral, because a modal window that blocks its owner (`xdg-dialog-v1`, `EnableWindow`, `_NET_WM_STATE_MODAL`) is a
  window of its own (ADR-0446) and its own record.

### Confirmation

- The compiler: `PopupPlacement` is the only placement type, and `open_popup` takes a `PopupOptions` that has no
  constructor without a placement and an anchor.
- `flui-platform`: `the_solver_takes_the_first_side_with_room`, `a_fallback_side_is_a_flip_on_its_axis`,
  `a_popup_with_room_on_no_side_overlaps_or_shrinks_by_its_placement`,
  `the_area_is_the_monitor_under_the_anchor_centre`, and `a_placement_maps_to_the_positioner_it_means` over every
  side and alignment, against the xdg-shell constraint order.
- `flui-widgets`, through a scenario over the headless host: `a_menu_at_the_window_edge_opens_past_it`,
  `a_menu_falls_back_into_the_overlay_where_no_surface_is_offered`, `a_dismissal_by_the_system_pops_the_route_once`,
  `a_press_on_the_popup_hits_the_page_at_its_answered_place`, `a_submenu_closes_with_its_parent_topmost_first`,
  `the_popup_page_reads_the_theme_and_focus_of_its_window`.
- `flui-native`: `a_wayland_menu_grabs_with_the_serial_of_the_press_that_opened_it`,
  `popup_done_reaches_the_route_as_a_dismissal`, `a_parent_closes_its_popups_before_itself` over the scripted
  compositor, and `the_wayland_popup_conforms` under a headless Weston; the X11 popup under Xvfb.
- `flui-engine`: `a_popup_layer_is_drawn_on_its_surface_and_left_out_of_the_parent`.
- Owed on devices: Win32 and AppKit popups past the edge, across two monitors of different scales, and the outside
  press on each; Wayland under mutter and KWin.

## Pros and cons of the options

### 1. A window of its own, with a tree of its own

- Good, because ADR-0446 already opens such windows, and a popup could be one more.
- Bad, because the page leaves the tree that holds its theme, its focus and the state that opened it: each has to be
  copied across and kept in step, the defect AGENTS.md lists second.
- Bad, because keys reach the parent on Win32 and AppKit, where the popup never becomes key, and must be sent on to the
  second tree.
- Bad, because the route and the window have two lifetimes, and each host's dismissal decides for the window, not the
  route.

### 2. The same tree on a window placed in window coordinates

- Good, because the tree stays whole.
- Bad, because a placement solved against the window keeps the menu inside it, which is what the change is for
  (Compose's own result).
- Bad, because Wayland cannot take a position in window coordinates for a popup that leaves the window.

### 3. The same tree on a surface the host places

- Good, because the tree stays whole and the place is solved against the screen on every host.
- Good, because Wayland's positioner is the shared value, so the host that has no choice and the hosts that have one
  mean the same thing.
- Bad, because a frame can present to several surfaces, which the renderer gains.
- Bad, because input from a popup's surface is translated into its parent's, a rule each host writes once.

## More information

- xdg-shell's positioner and popup: <https://gitlab.freedesktop.org/wayland/wayland-protocols/-/blob/1.50/stable/xdg-shell/xdg-shell.xml>.
- Flutter 3.50.4 windowing, `flutter/flutter@fd84ba6d`: `packages/flutter/lib/src/widgets/_window.dart`, `_window_positioner.dart`,
  `engine/src/flutter/shell/platform/windows/host_window_popup.cc`.
- GTK 4.24's `GdkPopupLayout`, a positioner solved by Wayland and by GTK elsewhere: <https://gitlab.gnome.org/GNOME/gtk/-/blob/4.24.2/gdk/gdkpopuplayout.c>.
- winit's popups and positioner: <https://github.com/rust-windowing/winit/pull/4543>.
- `WS_EX_NOACTIVATE` and `MA_NOACTIVATE`: <https://learn.microsoft.com/windows/win32/winmsg/extended-window-styles>.

Revisit if a phone or the web gains a surface a canvas application can put a page on outside its window, or if a
compositor in wide use refuses `xdg_popup` grabs.

# ADR-0536: A popup is a subtree of its window, drawn on a surface of its own past the window's edge

- **Status:** Accepted (2026-12-25)
- **Date:** 2026-12-25
- **Related:** [ADR-0207](ADR-0207-host-input-boundary-and-timeline.md) §5 (input surfaces, of which a popup
  is); [ADR-0254](ADR-0254-window-contract.md) (a change to a window is a command, a report is a
  handler method); [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) §2 (a menu
  and a context menu are a `PopupRoute`);
  [ADR-0424](ADR-0424-a-tap-is-classified-against-the-regions-on-the-path-of-its-down-by-the-binding.md) §5 (a
  route dismissed outside, still open);
  [ADR-0446](ADR-0446-a-window-is-opened-through-a-context-capability-and-closes-with-its-owner.md) (a window
  of its own, with a tree of its own);
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) and
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md) (the retained scene, to whose §8 this
  record adds two rules; one executor for every surface), and
  [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md) (its gap entry);
  [ADR-0534](ADR-0534-a-native-menu-is-a-value-and-a-status-icon-is-a-menu-with-a-picture.md) (a menu the
  system draws)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4), `JetBrains/compose-multiplatform-core@f39822e6`
  (v1.13.0-rc01), `zed-industries/gpui@cdd4e3f8`, `rust-windowing/winit@36731014`,
  `slint-ui/slint@1c70a2ec`

## Context and problem statement

A menu (`MenuAnchor`) and a context menu (`ContextMenuArea`) are pages of a `PopupRoute` in
their window's overlay, placed by `flui_widgets::overlay::AnchoredLayout` over `PopupPlacement` against
the overlay less the keyboard and the safe area (`PlacementArea::of`). A menu opened near the window's
edge is moved inside it, shrunk or laid over its anchor, where every desktop toolkit shows it past the
edge.

Each desktop has a surface for this, and each differs in who places it, how it is dismissed and where its
keys go:

- Wayland gives a client no global coordinates. A popup is an `xdg_popup` the compositor places from an
  `xdg_positioner`: an anchor rectangle on the parent, an anchor edge, a gravity, and which of flip (to
  the opposite side of the same axis), slide and resize it may do on each axis. A popup that takes the
  keyboard (`xdg_popup.grab`) needs the serial of a press or a key, nests only under another grabbing
  popup, and is dismissed by the compositor at any time with `popup_done`.
- Win32 has an owned `WS_POPUP` with `WS_EX_NOACTIVATE`, whose owner stays active (`WM_MOUSEACTIVATE`
  answered `MA_NOACTIVATE`), placed by the application against a monitor's work area. It does not follow
  its owner when the owner moves.
- AppKit has a non-activating `NSPanel` added as a child window at `NSPopUpMenuWindowLevel`; the parent
  stays key, so keys and the input method go to the parent.
- X11 has an override-redirect window of type `_NET_WM_WINDOW_TYPE_POPUP_MENU` or `_TOOLTIP`, placed by
  the application against a RandR monitor, which hears an outside press only through a pointer grab and
  does not follow its parent.
- The web, Android and iOS have nothing a canvas application can put a page on outside its window.

What others ship fails on each of those lines. Flutter 3.50.4's popup windows (`PopupWindowController`,
experimental behind `windowing`) are windows of their own, placed by a solver in Dart on Win32 and macOS
and by GTK on Linux, two placements with two meanings; on Win32 every `WM_ACTIVATE` destroys a popup whose
parent is not the foreground window
(`flutter/flutter@fd84ba6d packages/flutter/lib/src/widgets/_window_win32.dart:1155`), and closing a modal
window with one open leaves its parent disabled
([flutter#195949](https://github.com/flutter/flutter/issues/195949)). Compose Multiplatform's
`compose.layers.type=WINDOW` gives a popup a window of its own and places it against the window, clamped
into it unless `clippingEnabled` is turned off
(`JetBrains/compose-multiplatform-core@f39822e6 compose/ui/ui/src/skikoMain/kotlin/androidx/compose/ui/window/Popup.skiko.kt:570`),
with no area to clamp to past it; its tracker records content past the parent taking no mouse events on
macOS (CMP-10891). winit's unreleased master takes an xdg-style positioner on Wayland, Win32 and macOS
and has no X11 popup; GPUI takes one on Wayland alone, and a parent it drops does not close its popups
first, a protocol error ([gpui#830](https://github.com/zed-industries/gpui/issues/830)). Slint opens a
native child window where its backend offers one and an embedded one otherwise
(`slint-ui/slint@1c70a2ec internal/core/window.rs:541`), the fallback this record keeps.

What does an application author write once, so that a menu leaves its window where the system can show
it and stays inside it where it cannot, with one meaning of where it goes?

## Decision drivers

- A popup near the edge shows whole where the screen has room for it.
- The author writes `MenuAnchor` and `ContextMenuArea` as today, on every host.
- One placement policy: the overlay and every desktop host mean the same sides, alignment, reading
  direction and remembered side, and where Wayland cannot say one of them, the record names it.
- The page keeps its context: the theme and media query above it, its focus in the window's focus tree,
  its semantics in the window's tree. No second tree copies state from the first.
- Every dismissal a system makes pops the route once; no route stays open over a surface that is gone,
  and no surface outlives its route or its parent.
- A popup is drawn in the frame that opens it where FLUI places it; on Wayland one compositor round trip
  later.
- A change to a window is a command and a report is a handler method, delivered outside the call that
  caused it (ADR-0254).

## Considered options

1. **A window of its own, with a tree of its own** (Flutter's `PopupWindow`, ADR-0446's
   `Windows::open`): the menu is the root of a second presentation.
2. **The same tree on a window placed in window coordinates** (Compose's window layers).
3. **The same tree on a surface whose place every host solves from a positioner value** (GTK 4's
   `GdkPopupLayout`, winit, GPUI): the compositor on Wayland, a solver in each host elsewhere.
4. **The same tree on a surface FLUI places itself against the work areas the host reports, and a
   positioner on Wayland alone**: one solver, in the frame, wherever the host can say where the screen
   is; the compositor where it cannot.

## Decision

Chosen option: 4, because the page stays in its tree, placement is solved in the frame against the
screen by the same code as the overlay, and only Wayland, which cannot report where the screen is,
hands placement to the system.

1. **The placement values are `flui-platform`'s, in `flui_platform::popup`:** `PopupPlacement`,
   `PlacementSide`, `PlacementAlignment`, `NoFit` and `PlacedPopup`, with `PopupPlacement::limit` and
   `PopupPlacement::place` taking the anchor, the area, the reading direction and, for `place`, the side
   the popup is on. `flui-widgets` holds `AnchoredLayout`, `PlacementMemory` and `PlacementArea` over
   them and re-exports them. `PopupId` is minted by an `IdMint` in `flui-foundation`, so `flui-layer`
   can name it, and is never reused.
2. **A window reports where a popup may go, in its snapshot.** `WindowState::popup_area` is a
   `PopupArea`: `Screen(areas)`, the work areas of the monitors, each taken in physical pixels and
   divided by the window's scale into the window's logical content coordinates, refreshed with every
   move, resize, change of scale and change of a display, on Win32, AppKit, X11 and headless;
   `Compositor { output }`, the logical size of the output the window is on, on Wayland; or `Inside`
   where no surface is offered (the web, Android, iOS, a host whose `WindowCapabilities::popups` is
   absent). Headless reports `Screen` when the test names the monitors and the window's place on them
   (`WindowSpec::screen`), and `Inside` otherwise.
3. **The frame places the popup.** A `PopupRoute` whose page is anchored lays the page out as
   `AnchoredLayout` does today, with the area of item 2 that the frame's snapshot holds: under `Screen`,
   the work area holding the anchor's centre; under `Compositor`, the output's size around the anchor;
   under `Inside`, the overlay. Under `Screen` it places the page with `PopupPlacement::place`, side
   memory and direction included, in the same layout. After layout, the runtime turns each anchored
   popup that is new, or whose anchor, requested size or placement changed, into a
   `WindowCommand::Popup(PopupCommand::Show(PopupShow))` for its window, before paint: the `PopupId`, a
   generation the popup counts up, the page's size, its corner where the frame placed it (none under
   `Compositor`), the anchor, the placement, the reading direction
   and the press of item 8. A host answers nothing that the frame waits for; the frame paints the page
   at its place. The page is drawn at the window's scale on every monitor, so its size in device pixels
   is what the area said it may be.
4. **On Wayland the compositor places it.** The host maps the placement to an `xdg_positioner`, the
   reading direction applied first: the first side is the anchor edge with the gravity away from it
   (the frame lists the side the popup is on first, so the remembered side is kept), the alignment is
   the anchor's corner along that edge with a slide, a fallback on the opposite side of the same axis is
   a flip, the gap is held by the anchor rectangle on both sides (a flip leaves the offset as it was, so
   the offset holds only what the edge of the window cuts off it), `NoFit::Shrink` is a resize, and `NoFit::Overlap` a slide on both axes. A fallback on the other
   axis, the choice of the roomiest side for a page that fits on none, the margin and the slack before
   flipping back (`FLIP_BACK_SLACK`) have no positioner field: the host drops them, and the parity row
   says so. The size requested is the one the page takes in its layout under the output's limit, so a page
   whose content changes asks again, and until the answer stands at its own size where it was placed. A page
   the compositor cut keeps asking for what it asked while it takes the size it took in the first frame after
   the answer, and for its new size once it takes another. It is no second, dry layout that says what the
   page would take: a page that builds in its layout, or holds a shrink-wrapped list, has none, or one that
   is too small. The popup is `set_reactive`:
   every `configure` reaches the window's handler as
   `WindowHandler::popup(PopupId, PopupEvent::Placed { generation, rect, side })`, on the next turn, the
   generation being the newest `Show` the compositor answered (`repositioned` names its token); an answer
   to an older generation is dropped. The page is not painted or hit before its first `PlacedPopup`, and is
   laid out inside the rectangle last placed on an axis where that is less than was asked for, so the user
   sees, presses and hears what the surface has room for. A page that empties and comes back is shown where
   it stood until it is placed again. The
   host sets the surface's window geometry (`xdg_surface.set_window_geometry`) to the page, so the
   compositor places the page and not its shadow.
5. **The popup is a scene node with a surface of its own.** The route puts a `RenderPopup` boundary around
   its page and the page's transition, so the menu's fade and scale are drawn on the
   popup's surface. Its paint is a `Layer::Popup(PopupLayer)` naming the `PopupId`, in the presentation's
   one retained scene: one `SceneWriter` per frame and one patch applied all or nothing, as ADR-0304 §8
   has it. This record adds two rules to that section: a popup boundary's paint anchor is the origin, its
   record's `parent` chain ending at it, so no ancestor's offset reaches its content; and a version's
   damage is split by surface, the nodes under a `PopupLayer` counting toward that popup's surface and
   the rest toward the window's. The executor draws the window from the root with every `PopupLayer` left
   out, and each popup from its node into a slot of its own (ADR-0305), in the same frame. The ancestors
   of the boundary clip, fade and transform nothing on the popup's surface. The host hands the popup's
   surface to the renderer as it hands a window's, and destroys the native surface only after the slot
   released it, or at once on `popup_done`, which the protocol asks for, the slot then losing its surface
   as a window's does. The surface is transparent and larger than the page by the shadow it casts; its
   input region is the page, but for Win32, which lets a press through to windows of the application
   alone, and AppKit, which lets none through: elsewhere the room for the shadow takes it, as a press
   outside. This pipeline cannot show a popup without these rules, which is why this
   record touches it while ADR-0304, ADR-0305 and ADR-0306 have gap entries.

   What follows a pointer from the window onto a menu, the feedback of a drag, is one subtree on several
   surfaces. `RenderOverPopups` paints it under a `Layer::OverPopups`: the window draws it where it
   stands, and the executor records it again on the surface of each popup whose page it crosses, over
   the page and cut to it, at the place it has in the window. The clips, fades and filters above it
   govern it in the window alone, a track above it places it on a page where it comes to rest, and the
   page is drawn again when the subtree comes to it, moves on it, changes there or leaves it. Inside a
   page or another such layer it is drawn with what holds it, and one that holds the popup itself lies
   under its page. Several are drawn in the order the window paints them. It takes no request of a host and no surface.
6. **A popup is an input surface of its window, named by its `PopupId`: `InputSurface::Popup` (ADR-0207
   §5).** It shows the page's subtree from the frame that commits the page to the one that commits a tree
   without it: the runtime follows each committed tree, and refuses pointer input on a popup it holds no
   page of. The popup's own id is its surface, not one minted by `UiRuntime::embed_surface`: a recorded
   press names the popup, so a replay delivers it there whatever the replaying host embedded, and an
   embedder can neither release nor rebind it. The host delivers a press, a move, a wheel turn and a key
   on the popup's surface through `UiRuntime::handle_input_on`, at the point in the page's coordinates
   (the host takes the shadow's
   inset off). So the hit test walks from the boundary (`PipelineOwner::hit_test_from`), a point past the
   window's edge is hit, the ancestors do not govern it, and hover, capture and latch are the popup
   surface's own, as §5 keys them. A drag is the window's: its host reports it at a point of the window's content,
   and the newest page shown over that point hides what is under it (`PipelineOwner::hit_test_with_popups`). The keyboard moving to a
   grabbing popup on Wayland, or to a grabbed X11 popup, is not the window losing focus: keys go to the
   window's focus tree, where the page's focus is. Semantics: `RenderPopup` is a semantics boundary whose
   nodes no ancestor's bounds cull, in the window's tree, with bounds past the window where the page is;
   the popup's `HWND` answers `WM_GETOBJECT`, and its `NSPanel` its accessibility hit test, with the
   parent's AccessKit adapter, so a screen reader exploring by point finds the menu.
7. **A popup is a menu: it takes the pointer, and the keyboard where a system grabs** (Wayland, X11),
   with the press of item 8. A Wayland text input follows the keyboard, and what it was composing is
   dropped as it goes, so the composition is committed first: by the runtime at the press
   (ADR-0142), before the callback that opens the menu runs. The text input that enters the popup is its
   window's, as the keys are, and is told the caret from the popup's corner. A tooltip and a list of
   suggestions, which take no keyboard, come with the widgets that need them, in a later record.
8. **The input that opened a menu is the press that began its gesture.** The host's contact registry
   names each press with a `PressId`, and a recognizer's details carry the press they were recognized
   from: a tap's up, a secondary tap's up and a long press's timer all name it. The gesture's callback
   runs under `WriterSource::write_for_press`; a route pushed in it takes the press from
   `WriterSource::answered_press`, and its popup carries it as `PopupShow::opened_by`. The host keeps
   what its window system knows a press by (the serial and seat on Wayland, the server time and device on X11) for
   the newest presses, past their end, since a menu opens as a click ends; nothing above the host
   sees a serial. Wayland grabs with that serial, never the seat's latest, and a serial the compositor
   refuses is answered by `popup_done`, which pops the route (item 9). One menu of the
   application grabs at a time, whatever window it is of: Wayland ends the connection for a second grab
   that is not of the first one's popup. A popup shown again after its page had no area names no press,
   since the compositor answered that one. A menu opened by no press (a timer, a screen reader's
   action) does not grab. A tap, a double tap, a long press, the contact, the start and the end of a drag, a tap
   of several fingers (its first contact), what a `TapRegion` hears and a pointer event name their press;
   a movement of a drag, a scale and a force press name none, so a menu opened by one does not grab. A
   key is a press too: the host names it as it goes down (`KeyEvent::press`), and its repeats and its
   release name the same one, since a menu opens at either end; the runtime holds it as the press
   answered while the focus is told of the key. The window system knows it by the key-down, and by its
   release from then on, since Weston gives the seat for the newest event of a keyboard alone. A press
   ends as its key goes up or the focus leaves it, and a key let go after that is of none. A key an
   input method made up is of no press; one it kept whole and makes up later, with no button pressed
   between, is taken for the key it kept. On Wayland a menu opened while the one before it
   still leaves does not grab; on X11, where a client may take over a grab of its own, the newer menu
   takes it, and the older has it back as that one goes. A menu whose grab the X server refuses is
   dismissed (item 9), since nothing would tell it
   of a press outside.
9. **The route owns the surface, from its push to its page's disposal.** The surface closes when the
   route's page is disposed, whichever way the route left (a pop, `remove_route`, the navigator's
   teardown), after its reverse transition. A dismissal the system made pops the route with no reverse
   transition, since the surface is gone. Each of these reaches the route as
   `PopupEvent::Dismissed(PopupDismissal)` and pops it once, as a press on its barrier does
   (ADR-0330 §2): the route holds the `PopupId` and takes it out as it pops, so a second report finds
   nothing:
   - a press outside every window of the application: the grab on Wayland and X11, the parent's
     `WM_ACTIVATEAPP` on Win32; on AppKit the parent no longer key,
     `NSApplicationDidResignActiveNotification` and, as a press may leave the application as it is, a
     monitor of the presses other applications get, which no permission is needed for;
   - a press in another window of the application (ADR-0446), which the owner of the UI runtimes, seeing every window's
     input whatever runtime holds it, turns into a dismissal of every popup then open in the others, on every
     host;
   - a press on the system's frame of the parent (`WM_NCLBUTTONDOWN`, on AppKit one whose `hitTest:` finds
     no part of the content, read in the window's `sendEvent:`), or that opens a menu of the system, which
     reaches no barrier;
   - `popup_done`; on X11 and AppKit, a press on a title bar the application draws; on X11, an OS drag
     begun under the menu, and the compositing manager gone or come, or the shadow at another scale, as an X
     window keeps the room for a shadow and the visual it was made with;
   - the parent moved, resized, hidden, minimized or closed, held by the runtime on every host by
     comparing the parent's snapshot with the one the placement read: a change of the display a
     position is measured on, with the window standing where it stood, is no move. An owned Win32 popup
     and an X11 override-redirect window do not follow their parent, so the rule is the same on all. A
     host reports each popup it takes away as its window leaves the screen, so a window back before its
     snapshot is read leaves no route open over a popup that is gone;
   - the monitor under the popup removed.

   A press inside the parent window lands on the route's barrier in the parent's overlay, as today; this
   record does not answer ADR-0424 §5's open form, a route dismissed outside. A page with no area closes its
   popup and keeps its route, whose next page with one opens it again. A host closes a window's
   popups, topmost first, before the window's own surface goes.
10. **A popup goes on a surface where the window reports `Screen` or `Compositor`, and into the overlay
    otherwise**, with the same placement against the overlay's area. `PopupRoute::inside_window` keeps
    a page in the overlay for an application that wants that. The selection toolbar is an overlay entry
    and no route, and stays inside its window.
11. **What each host shows:** Wayland, an `xdg_popup` with `set_reactive` from xdg-shell 3; Win32, an
    owned `WS_POPUP` with `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`, shown `SW_SHOWNOACTIVATE`,
    `WM_MOUSEACTIVATE` answered `MA_NOACTIVATE`; AppKit, a borderless `NSPanel` that cannot become key,
    a child window at `NSPopUpMenuWindowLevel`; X11, an override-redirect window of type
    `_NET_WM_WINDOW_TYPE_POPUP_MENU`, `WM_TRANSIENT_FOR`, and a pointer and keyboard grab at the press's
    time, with room for a shadow, which its input region leaves out, only while a compositing manager
    runs; headless, a surface at the rectangle the frame placed, which a scenario reads. The popup of a
    submenu names the popup of its menu as its parent (ADR-0557 §14).

### Consequences

- Good, because a menu and a context menu leave the window on Windows, macOS, X11 and Wayland with no
  change to the code that opens them.
- Good, because the overlay, Win32, AppKit, X11 and headless place with one function, direction and side
  memory included, in the frame that opens the popup, so a test of the solver holds them all.
- Good, because nothing is copied: the page reads the theme, the focus and the semantics of the tree it
  is in, and a screen reader finds the menu in the window that opened it.
- Good, because the defects cited above have no place to live: no host decides a dismissal for the route,
  and a window's popups go before it.
- Bad, because Wayland's compositor places with less than the policy says: no fallback on the other
  axis, no margin and no slack before flipping back, so a popup there can flip as its anchor moves
  across the threshold.
- Bad, because a frame draws one scene onto several surfaces, with damage split by surface and a slot
  per popup, which no frame does today.
- Bad, because a page on a monitor of another scale is drawn at its window's scale, so it looks larger or
  smaller than that monitor's own menus.
- Bad, because a moved or resized parent closes its menus where Wayland and AppKit could have moved them.
- Neutral, because a modal window that blocks its owner (`xdg-dialog-v1`, `EnableWindow`,
  `_NET_WM_STATE_MODAL`) is a window of its own (ADR-0446) and its own record.

### Confirmation

- `flui-platform`: `a_placement_takes_its_preferred_side_when_it_fits`, `a_placement_falls_back_in_order`,
  `a_placement_that_shrinks_fits_on_its_roomiest_side`,
  `a_placement_that_overlaps_reports_that_it_covers_its_anchor` and
  `a_placement_maps_to_the_positioner_it_means` over every side, alignment and direction,
  `a_flipped_popup_keeps_its_gap`, and
  `a_positioner_says_what_may_change_and_drops_the_rest`, naming each
  field a positioner drops.
- `flui-widgets`, through scenarios over the headless host with a named screen:
  `a_menu_at_the_window_edge_opens_past_it` (the page on a surface, past the edge, in the opening
  frame, where a press hits it), `a_scenario_taps_an_item_past_the_window_edge` and
  `a_scenario_pointer_is_on_the_surface_under_it` (the pointer of an agent goes to the surface under it, as a
  system's does), `a_menu_falls_back_into_the_overlay_where_no_surface_is_offered` (no screen named),
  `the_popup_page_reads_the_theme_and_focus_of_its_window`
  (on a surface, with a field focused in it), `two_dismissals_pop_the_route_once` (a dismissal then the
  parent hidden, one result, the page under the route kept), `a_press_in_another_window_dismisses_the_menu`,
  `a_resized_window_dismisses_its_menus`, `a_popup_opened_while_minimized_is_shown_on_return`,
  `a_popup_follows_the_monitors_around_its_window`, `a_window_minimized_and_back_dismisses_its_popups`,
  `a_page_kept_inside_its_window_opens_no_popup`,
  `a_menu_names_the_press_that_opened_it`, `a_menu_names_the_key_that_opened_it`,
  `a_menu_names_the_gesture_that_opened_it`, `a_grown_page_asks_for_its_new_size` and
  `a_removed_route_closes_its_surface_after_its_transition`. The headless host gets a verb that
  dismisses a popup as a system would.
- `flui-widgets`, over a headless host that places as a compositor does:
  `a_menu_the_compositor_places_waits_for_its_place`,
  `a_page_fills_the_rectangle_the_compositor_gives_it`,
  `a_page_that_builds_in_layout_keeps_its_size_once_placed`,
  `a_cut_page_that_shrinks_asks_for_its_new_size`, `a_cut_page_of_whole_rows_asks_once`,
  `a_page_asks_for_no_more_than_its_output`,
  `a_placed_page_of_an_inset_navigator_stands_where_it_was_put` and
  `a_page_the_compositor_flipped_asks_to_stay_on_its_side`; `flui-objects`:
  `a_popup_that_is_not_shown_is_laid_out_alone`, `harness_over_popups_are_painted_past_the_window`;
  `flui-widgets`, in its contracts: `the_feedback_shows_over_a_popup`.
- `flui-view`: `a_placed_answer_of_an_older_generation_is_dropped`, `a_laid_out_popup_is_asked_for_as_it_changes`,
  `a_laid_out_popup_the_window_refuses_is_dismissed`, `a_popup_dropped_by_what_hears_of_another_stays_closed`,
  `a_failed_request_is_made_again_and_costs_no_other_popup`,
  `a_popup_shown_again_names_no_press` and
  `a_window_that_changed_under_its_popup_takes_it_away`, a row for each change of item 9 and for a
  position measured on another display, which dismisses nothing.
- `flui-runtime`: `a_queued_page_takes_input_once_its_frame_settles`,
  `an_os_drag_over_a_popup_finds_the_target_on_its_page`, `a_drag_begun_on_a_popup_drops_where_the_pointer_is` and
  `a_press_outside_the_field_commits_the_composition_before_its_handlers`.
- `flui-app`: `a_press_in_a_window_dismisses_the_popups_of_the_others`,
  `a_press_elsewhere_closes_a_popup_before_the_input_that_follows`,
  `a_press_on_a_popup_chooses_the_item_under_it`,
  `a_menu_is_drawn_on_the_surface_of_its_popup`, `a_page_is_drawn_for_its_own_changes_and_for_its_surface`,
  `a_page_that_was_not_shown_is_drawn_again_at_its_deadline`,
  `a_page_is_drawn_again_on_a_new_device`, `a_new_image_on_a_page_draws_it_again`,
  `a_page_that_panicked_is_drawn_with_its_next_image`, `a_popup_follows_its_window`,
  `a_released_surface_is_let_go_of_before_the_windows` and `a_release_waits_for_the_raster_thread`.
- `flui-testing`: `a_released_popup_surface_takes_no_input`, `a_press_on_a_popup_replays_to_its_page`,
  `a_press_elsewhere_survives_a_popup_that_fails_to_hear`.
- `flui-layer`: `a_version_finds_the_page_of_a_popup`, `damage_under_a_popup_counts_toward_its_surface`,
  `a_popup_shown_by_another_node_has_another_page`, `a_page_follows_what_moves_it_from_the_window`,
  `a_popup_on_the_page_of_another_is_no_part_of_it`, `a_follower_on_a_page_is_found_past_one_that_arrives`,
  `a_page_changes_as_a_recording_leaves_its_effect`, `a_texture_draws_the_page_it_is_on`,
  `what_is_over_the_popups_is_on_the_pages_it_meets`, `what_moves_over_a_popup_moves_its_page`,
  `what_is_over_a_popup_is_in_the_order_of_the_window`, `a_page_under_a_scale_is_whole_for_what_is_over_it`.
- `flui-engine`: `a_popup_layer_is_left_out_of_the_window`, `the_surface_of_a_popup_shows_its_page_alone`,
  `a_popup_boundary_paints_at_the_origin`, `damage_under_a_popup_counts_toward_its_surface`,
  `a_slot_draws_the_textures_of_another`, `what_is_over_a_popup_is_drawn_on_its_page`,
  `what_is_over_a_popup_keeps_to_a_page_in_from_the_corner`.
- `flui-native`: `a_popup_reports_its_input_while_it_is_shown`,
  `a_popup_has_a_surface_for_as_long_as_it_is_shown`, `a_wayland_menu_grabs_with_the_serial_of_its_press`, `a_wayland_menu_a_key_opened_grabs_with_its_serial`, `popup_done_reaches_the_route`,
  `the_keys_of_a_menu_that_grabs_are_its_windows`, `one_menu_of_the_application_grabs`, `an_input_method_writes_on_a_popup`,
  `a_press_keeps_the_serial_it_was_reported_by`, `a_field_on_a_popup_keeps_its_input_method`,
  `a_popup_that_went_has_no_place`, `a_hidden_window_keeps_no_popup_asked_for_meanwhile`,
  `a_reactive_configure_moves_the_page`,
  `a_window_closes_its_popups_before_itself`, `a_press_on_the_surface_of_a_popup_is_its_input`,
  `a_drag_over_a_popup_is_its_windows`,
  `a_popup_is_drawn_at_the_scale_of_its_window`, `a_press_on_a_popup_outlives_it`,
  `a_popup_that_panics_keeps_the_request_to_close` and `an_old_shell_keeps_popups_in_the_window` over the
  scripted compositor; `the_wayland_popup_conforms` under a headless Weston, sway, mutter and KWin (the
  nightly Wayland legs); `a_menu_a_key_opened_stays` over Weston; `the_x11_menu_grabs_and_is_dismissed_outside`, `an_x11_menu_a_key_opened_grabs`,
  `an_x11_popup_no_press_opened_grabs_nothing`, `an_x11_popup_stands_by_its_window`,
  `an_x11_menu_refused_its_grab_is_dismissed`, `a_newer_x11_menu_takes_the_grab_over`,
  `an_x11_window_closes_its_popups_before_itself`, `a_press_under_an_x11_menu_ends_where_it_began`,
  `an_x11_menu_opens_by_a_press_a_window_manager_held_back`,
  `an_x11_menu_refused_the_keyboard_keeps_no_pointer`, `an_older_x11_menu_has_the_grab_back`,
  `the_focus_that_leaves_under_an_x11_menu_ends_the_keys`,
  `a_press_on_the_title_bar_takes_an_x11_menu_away`,
  `the_press_that_closed_an_x11_menu_opens_the_next`, `the_hover_follows_a_press_across_an_x11_menu`,
  `a_drag_begun_under_an_x11_menu_drops`, `an_os_drag_over_an_x11_popup_is_its_windows` and
  `a_press_on_the_shadow_of_an_x11_popup_falls_through` under Xvfb and openbox.
- `win32_popups` and the row `a_drag_over_a_popup_is_its_windows` of
  `ole_drag_and_drop_on_real_windows` on Windows and the `popups::` cases of `appkit_window` on macOS (nightly), type-checked
  elsewhere.
- Owed on devices: Win32 and AppKit popups past the edge, across two monitors of different scales, the
  outside press, Narrator and VoiceOver exploring a menu by point.

## Pros and cons of the options

### 1. A window of its own, with a tree of its own

- Good, because ADR-0446 already opens such windows.
- Bad, because the page leaves the tree that holds its theme, its focus and the state that opened it:
  each is copied across and kept in step.
- Bad, because keys reach the parent on Win32 and AppKit, where the popup never becomes key, and must be
  sent on to the second tree.
- Bad, because the route and the window have two lifetimes, and each host's dismissal decides for the
  window, not the route.

### 2. The same tree on a window placed in window coordinates

- Good, because the tree stays whole.
- Bad, because with no area past the window the placement either clamps into it or guesses: the
  framework does not know where the screen ends.
- Bad, because Wayland takes no position for a popup that leaves the window.

### 3. The same tree on a surface every host places from a positioner

- Good, because Wayland's value is the shared one, native there.
- Bad, because the answer comes after the frame on every host, so every popup shows a frame late, or a
  host answers inside the call that asked, against ADR-0254.
- Bad, because a positioner cannot say the reading direction's sides, a fallback on the other axis, a
  margin or a remembered side: each host would drop them, or carry a solver that means more than the
  value it was given.

### 4. FLUI places against reported work areas, Wayland's compositor otherwise

- Good, because one function places in the overlay and on four hosts, in the frame.
- Good, because Wayland gets the only value it takes.
- Bad, because Wayland places with less, which the parity row states.
- Bad, because each host reports work areas in the window's coordinates and keeps them current, one more
  field of its snapshot.

## More information

- xdg-shell's positioner and popup:
  <https://gitlab.freedesktop.org/wayland/wayland-protocols/-/blob/1.50/stable/xdg-shell/xdg-shell.xml>.
- GTK 4.24's `GdkPopupLayout`:
  <https://gitlab.gnome.org/GNOME/gtk/-/blob/4.24.2/gdk/gdkpopuplayout.c>.
- winit's popups and positioner: <https://github.com/rust-windowing/winit/pull/4543>.
- `WS_EX_NOACTIVATE` and `MA_NOACTIVATE`:
  <https://learn.microsoft.com/windows/win32/winmsg/extended-window-styles>.

Revisit if a phone or the web gains a surface a canvas application can put a page on outside its window,
or if Wayland gains a way to report where the screen is.

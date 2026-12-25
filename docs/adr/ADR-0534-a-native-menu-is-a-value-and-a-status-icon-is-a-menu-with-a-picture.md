# ADR-0534: A native menu is a value over the application's own commands, and a status icon is a menu with a picture

- **Status:** Accepted (2026-12-25)
- **Date:** 2026-12-25
- **Related:** [ADR-0151](ADR-0151-platform-layer-boundary-and-names.md) §4 and
  [ADR-0154](ADR-0154-capability-crates.md) §4 (the menu model is core, the tray enters `flui-system`
  with it); [ADR-0507](ADR-0507-a-runtime-without-frames-is-served-by-the-owners-turn.md) (what runs behind a
  hidden window); [ADR-0532](ADR-0532-a-press-on-a-notification-is-a-link-of-the-application.md) (the
  other thing of the application a desktop shows)

## Context and problem statement

FLUI has no native menu. A macOS application of it has no Quit and no Edit menu, no Dock menu and no
native context menu, and on no desktop can an application stay as an icon beside the clock, which a
messenger, a synchroniser or a recorder is built around. ADR-0151 and ADR-0154 say where each belongs;
neither says what a menu is.

The menus of a system run outside the application's control: they are drawn by the system, or by another
process, stay open for as long as the user looks at them, and answer later. The trackers of the libraries
others use are mostly that: a menu replaced while it is open stays on the screen, crashes or answers for
the new one (`tauri-apps/muda` 128, 129, 173, 328), an event names an item by a string nobody has any more
(173), a menu's own loop stops the application (310; `tauri-apps/tray-icon` 358, 400).

What does an application write, once, that is right on each system while its menu is open and changes?

## Decision drivers

- A choice means what the menu said when it was made.
- An application matches its commands with the compiler's help, not by string.
- The menu follows the application's state, also while its window is hidden.
- What a system cannot do is said to the application before it relies on it.

## Considered options

1. Objects of the system: an item is made, kept and changed through its handle, and a process-wide
   receiver tells of a choice by the item's string (`muda`, `tray-icon`, Electron).
2. A tree with a closure in each item (AppKit's block items, Flutter's `PlatformMenuItem.onSelected`).
3. A value: `Menu<C>` holds the application's own command `C` in each item, and a choice is a `C`.

## Decision

Chosen option: 3, because the only thing that crosses to the system is a picture of the menu, and
what comes back is a value of the application's own type.

1. **`flui_platform::menu::Menu<C>` is a value.** Its entries are commands, separators and submenus. A
   command has a label, a `C: Clone + Eq`, whether it is enabled, and a mark (a check or a radio dot; radio
   entries beside each other are a group). It is compared, cloned and tested as data. `Menu::try_new` refuses one
   that is not well formed before a system sees it: an empty label, more than `Menu::MAX_ENTRIES` entries, deeper
   than `Menu::MAX_DEPTH`. A label is the text the user reads: each host escapes what its system would read as an
   access key (`&`, `_`).
2. **A host gets a `MenuPicture`** and no `C`: labels, marks and an id for each entry. It answers with the id
   (`com.canonical.dbusmenu` tells nothing else of a choice). An id of a separator, a submenu or of nothing becomes
   no event, since any program on the session bus can send one; nor does that of a command that is disabled both
   now and in the picture the user chose from.
3. **An id belongs to a command, not to a place in a picture.** The handle mints an id for a command it has not
   shown, keeps it while an equal command is in the menu (the same command twice has two), and never uses it for
   another. A submenu is told from its siblings by its label, inside its parent, so an open one does not fold as its
   entries change. Ids count up over the whole process, from 1 within an `i32`, so a choice that arrives late for an
   icon taken away finds nothing in the next one; a process that has used them all is refused with an error.
   The id becomes a `C` as the application waits for the next event, and before each change of the menu, so no change
   comes between a choice and what it means. The commands no longer in the menu are remembered up to
   `Menu::MAX_ENTRIES`, the oldest forgotten first. Where an open menu takes no change (Windows, macOS), those it
   shows stay known, and a choice is judged by the picture that was open as it was made. A choice of a forgotten
   command is counted in `Missed`; one that was disabled as it left stays refused.
4. **A choice means the command, not the label.** A command says what it does (`Pause` and `Resume`), so that a menu
   still showing "Pause" pauses; a command `Toggle` relabelled under an open menu would do the opposite of what was
   read. The documentation of `Menu` says so with this example.
5. **A menu that is open is not edited** where the system offers no such change (Windows): the picture given
   meanwhile is shown the next time it opens. Pictures not yet taken coalesce to the newest. On the bus a change of
   entries raises the revision and emits `LayoutUpdated`, a change of a label, a mark or of what is enabled emits
   `ItemsPropertiesUpdated` alone, and `AboutToShow` answers that nothing is pending. Nothing is let go of on the
   event `closed`, which several shells send before `clicked`.
6. **A menu has at most one default command**, which Windows writes in bold. A press on what the menu belongs to
   performs it, where the system tells of a press; without one the press opens the menu. It is an entry of the menu,
   so a user of a system that opens the menu instead finds it there. On Windows the keyboard does both:
   Enter is a press (`NIN_KEYSELECT`), Shift-F10 opens the menu (`WM_CONTEXTMENU`).
7. **`flui-system`'s `StatusIcons::show(StatusIcon<C>)` answers a `StatusItem<C>`**, which keeps the icon while it
   is held: dropping it takes the icon away, and what was chosen and not yet heard with it. An icon has a name of its
   own among the application's (a second one shown under it is refused), a picture, the text that says what it is, to
   the pointer and to a screen reader, and a menu. A picture is drawn as it is, or is a stencil the desktop's
   colour fills (a template image on macOS, the taskbar's theme on Windows, the colour scheme on Linux).
   `StatusItem::update` replaces picture, text and menu together, and does nothing where they are equal to what is
   shown.
8. **`StatusItem::next_event(&mut self)` waits for what happens to it.** It is a future of its own and no `Completion`,
   which takes its event as it is made: here an event leaves the queue in the poll that answers with it, so a future
   dropped in a `select!` loses none. The `eq`, `clone` and `drop` of a `C` run outside every lock.
   - `StatusEvent::Presence(Presence)`: `Shown` once an icon is on a status area that somebody shows (on Linux a
     watcher with a host registered, `IsStatusNotifierHostRegistered`), or `Absent` where nobody does, as in GNOME
     without its extension and headless. The first event is always one. Only the newest waits, and it goes before
     the choices. macOS does not tell an application that the user forbade its icon, so there it is `Unconfirmed`.
   - `StatusEvent::Chosen(C)`: a command of the menu, or its default one by a press, in the order they were made.
     The queue holds `StatusFeed::MAX_WAITING`; past that the choice is refused, and
     `StatusEvent::Missed(count)` follows those that wait.
   - `StatusEvent::Ended(StatusError)`: after all others, where the system took the icon away for good. Each later
     call answers it again.
9. **The host knows whether the application can be reached without a window.** A shown icon holds a
   `Reachable` lease of the host (`ProviderContext::way_back`), and lets it go as it becomes `Absent`, ends or is
   dropped, a panic of the task that held it included. An application closes to its icon by hiding its window. While
   it runs with a hidden window, none shown and no lease for three seconds, the host shows the window that was
   hidden last. The rule looks at the state at each change of either side, so the order of the two does not matter,
   and the grace lets a panel start again, or an application started hidden find its watcher, with no window coming
   up. It holds once the application offered an icon in this run: one that never does may wait hidden for a
   shortcut. An application with no window at all is a background one, whose life ADR-0350 rules. On macOS the rule
   does not hold: the Dock and a second launch ask an application there to reopen, and the windows of one its user hid
   as a whole read as hidden.
10. **The menu is always there.** An icon has no form without one: macOS 27 tells an application of a press only
    within a session of its own and of a secondary press not at all, so an icon that lives by its presses is dead
    there. `statusItem.menu` works on each version.
11. **The system's thread never waits for the application.** On Windows the icons and their menus have a thread with a
    loop of its own, so an open menu stops nothing of the application's. On Linux the bus's executor answers from the
    last picture. AppKit runs a menu on the main thread, in its event-tracking mode, where the host's turns and
    frames go on as they do in a live resize.
12. **A choice carries the right to come forward, and no window comes forward by itself.** The host keeps one
    `ForwardToken` in the same `WayBack`, which the next `Activate` or `Show` of any window spends and a
    newer choice replaces; it is worth nothing ten seconds after the choice, by the host's clock. It holds the token
    of `ProvideXdgActivationToken` on Wayland and the timestamp of the bus's `Event` on X11. A second launch differs:
    its token raises the last active window at once. On Windows the foreground belongs to the process: the
    icon thread's own hidden window takes it before the menu opens, which also closes the menu as the user presses
    elsewhere, and before a default command is told.
    On macOS an application activates itself.
13. **Quit is a command like another**, whose application asks to quit as anywhere (ADR-0350). The entries a system
    carries out itself (Edit, Services, Quit in the macOS menu bar) come with that bar, as roles an entry may have,
    and so do the shortcuts an entry shows.

### Consequences

- Good, because the defects above have no place to live: nothing of the system's is held by the
  application, and nothing of the application's by the system.
- Good, because the macOS menu bar, the Dock menu and a native context menu take the same value; each lands
  with its host and its consumer.
- Good, because a test shows an icon to a scripted system, picks a command by its label and awaits it.
- Bad, because a menu that changes often is rebuilt as a whole. It is a value of tens of entries, compared
  before it is sent.
- Bad, because a widget does not describe the icon in its `build`: a hidden window builds nothing
  (ADR-0507), and that is when the icon matters. The application's task tells the icon of a change.
- Neutral, because no entry of a menu has a picture. macOS and Windows draw them so rarely that they
  wait for a request.

### Confirmation

- The compiler: a `StatusIcon` has no constructor without a menu, and a choice is a `C`.
- `flui-platform`: `a_malformed_menu_is_refused`, `an_id_names_one_command_for_good`,
  `an_open_submenu_keeps_its_id_as_its_entries_change`, `the_oldest_command_is_forgotten_first`,
  `an_open_menu_keeps_what_it_shows`.
- `flui-system`, through the public handle over a scripted status area: `a_dropped_next_loses_no_choice`,
  `an_open_menu_answers_for_what_it_shows_after_any_number_of_changes`, `the_newest_presence_goes_first`,
  `the_end_comes_last_and_is_answered_again`, `a_late_choice_of_an_icon_taken_away_reaches_no_other`; over a private
  bus: `a_panel_shows_the_icon_and_its_choices_reach_the_application`, `a_change_is_told_as_what_it_is`,
  `the_application_hears_whether_a_panel_shows_the_icon`.
- `flui-app`: `a_hidden_window_is_shown_once_nothing_else_reaches_the_application`, in either order of the hiding and
  the loss.
- `flui-native`: `a_window_shown_for_a_choice_comes_forward_with_the_token_of_it` on Wayland, over a scripted
  compositor, and `a_window_activated_for_a_choice_comes_forward_at_its_time` on X11.
- The Windows thread by its model under Wine, and the AppKit half by its delegate in the macOS lane.
- Owed on real desktops: KDE Plasma, GNOME with the AppIndicator extension, Windows 10 and 11 with a menu beside each
  edge and Explorer started again, macOS 13 to 27 with frames going on under an open menu.

## Pros and cons of the options

### 1. Objects of the system

- Good, because a single item changes without the rest.
- Bad, because the application holds what the system runs, and each defect cited above follows from it.
- Bad, because an item is known by a string, so a choice after a change finds nothing or the wrong thing.

### 2. A closure in each item

- Good, because an item and what it does are written together.
- Bad, because closures do not compare: each update replaces the menu, whether it changed or not.
- Bad, because the closures of a menu still open must outlive it, or a choice calls a widget that is gone.

### 3. A value

- Good, because it compares, crosses threads as a picture and is matched exhaustively.
- Bad, because the application writes an enum of its commands, some ten lines, beside the menu.

## More information

- StatusNotifierItem: <https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/>.
- `Shell_NotifyIcon` and `NOTIFYICON_VERSION_4`:
  <https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-shell_notifyicona>.
- Status items on macOS 27: <https://developer.apple.com/forums/thread/832823>,
  <https://developer.apple.com/forums/thread/836113>; the setting nobody can read:
  <https://developer.apple.com/forums/thread/788101>.

Revisit for a picture in an item, or when AppKit tells an application of presses again.

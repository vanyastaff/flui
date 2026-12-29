# ADR-0557: An application's menus are one widget, and an entry is the command its key performs

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-28
- **Revised:** 2026-12-29: the system's bar is a command of the window and two methods of its handler, not an object with a client (§3, §8), and AppKit looks for a key the user gave an entry itself (§7); §11 keeps the bar with the last key window
- **Supersedes:** [ADR-0216](ADR-0216-gesture-alternatives.md) for the keys the entries of a menu bar may have (§6 below)
- **Superseded-by:** [ADR-0550](ADR-0550-a-localized-string-is-a-message-of-a-typed-catalog-compiled-from-messageformat-2-sources.md)
  for the last sentence of §10 only: the words of these entries, and the titles of the standard
  menus, are messages of `WidgetsMessages`.
- **Related:** [ADR-0023](ADR-0023-actions-shortcuts-seam.md) (intents, actions, shortcuts),
  [ADR-0350](ADR-0350-a-quit-the-user-asks-for-asks-every-window-and-a-phone-holds-its-background-for-the-writes-in-flight.md)
  (what Quit asks),
  [ADR-0534](ADR-0534-a-native-menu-is-a-value-and-a-status-icon-is-a-menu-with-a-picture.md) (a native menu is a value),
  [ADR-0535](ADR-0535-a-macos-application-has-the-standard-menus-and-its-content-hears-a-key-before-them.md) (the standard
  menus of macOS),
  [ADR-0536](ADR-0536-a-popup-is-a-subtree-of-its-window-drawn-on-a-surface-past-its-edge.md) (a menu past its window's edge)
- **Sources:** `flutter/flutter@3.50.3`

## Context and problem statement

An application writes its commands three times today: a key in `Shortcuts`, an item in `MenuAnchor` or `ContextMenuArea`,
and nothing at all for the menu bar, which macOS expects of each application and which a large Windows or Linux one has
inside its window. The popup menus have neither submenus nor separators, show no keys, and show an entry whose action is
disabled like any other.

Others keep the bar apart from the commands. Flutter's `PlatformMenuBar` is for macOS alone, allows one instance in an
application and sends the whole tree through a channel on each rebuild. An entry of it has a callback, and is on where the
callback is not null, or an intent performed at the focus, and is then always on
(`packages/flutter/lib/src/widgets/platform_menu_bar.dart:359`, `:400`, `:429`, `:532`, `:745`, `:776`). In SwiftUI a menu
learns of the focused view through values the view must publish for it
([focused values](https://developer.apple.com/forums/thread/693580)). GPUI sets menus of actions once, and an application sets
them again after its key bindings change
([Zed](https://git.secluded.site/zed/commit/fef73ae92168144e5af434b1c54c0011af15205d)).

FLUI has the command already: `GestureCommand` is a label, an intent and its keys, and its action tells whether it can run.
How does an application say its menus once, and who decides what an entry does and whether it is enabled?

## Decision drivers

- One description for each desktop; the bar is where the user of that desktop looks for it.
- An entry, its key and a button perform the same intent, at the same place.
- A closed menu costs no frame anything.
- An entry that looks enabled and does nothing, or the reverse, is a defect of the framework, not of the application.

## Considered options

1. A value the application gives the host at its start and again at each change (Electron, `muda`, GPUI).
2. A widget whose tree is copied to the system at each change, with a callback in each entry (Flutter).
3. A widget of commands; the system gets their picture and asks what is enabled as a menu opens.
4. No description: the menus are collected from the `Shortcuts` and `Actions` of the tree.

## Decision

Chosen option: 3, because the intent and the action chain already hold the two answers a menu needs, what an entry does and
whether it can, and hold them where the user works.

1. **An entry is a `MenuEntry`: a `GestureCommand`, a separator or a submenu.** `MenuAnchor`, `ContextMenuArea` and the bar
   take the same entries, so a context menu gains separators, submenus, marks and keys, and no second kind of item appears.
   A mark is the command's (`GestureCommand::checked`), as new as the build that gave it. A separator at either end of a
   menu, or after another, is not shown. An empty label is refused. Two entries of one menu may have the same label and the
   same type of intent (two recent files called `main.rs`): as the menu is built again they are told apart by their order
   among their likes.
2. **`MenuBar` is a widget around the content of a window, above its navigator** (`WidgetsApp::builder`). It has a place for
   what each desktop expects somewhere of its own (`settings`, `file`, `edit`, `view`, `window`, `help`) and
   `menu(title, entries)` for the application's own menus, which stand between View and Window. An application names the
   places, never the arrangement: Settings is in the application's menu on macOS and at the end of Edit elsewhere; Quit is
   in the application's menu, or last in File.
3. **Where the system has a bar the entries go there, and elsewhere a strip stands above the content.**
   A window whose capabilities have `menu_bar` (macOS) takes `WindowCommand::MenuBar`, the picture of its menus, and the
   widget then adds nothing to the window. The strip's look is a design package's (`MenuBarStyle`). Its menus are popup routes like any other,
   of a navigator the bar has for them: it stands around the content, whose own navigator stays the nearest one to
   everything in it, and it brings the surface, the barrier, the focus scope and the single dismissal of ADR-0536 §9.
   `PageHandle::of` in the content gives the page the bar is on, or none, so a dialog and a pop go where they went without
   the bar, and a router in the content of a window's bar owns the window's address. The
   strip stands above that navigator, so its titles hear the pointer while a menu is open.
4. **An entry of the bar acts where the user works; an entry of an anchored menu acts where that menu is mounted.** A
   context menu on a row deletes that row, whatever has the focus. The bar's entry is resolved from the node that had
   the primary focus before the bar took it, then upwards, and the nearest binding of the intent counts, a disabled one too
   (ADR-0023). Where that chain binds the intent nowhere, the page's mark is asked (§5), and then the bar's own place. That
   the focus is somewhere says nothing by itself: a page without a field leaves it on its route's scope, above its actions, so from a scope a mark inside it comes first.
   A node that went away while the menu was open performs nothing, which is traced: the entry was enabled for that node,
   and another would be a guess.
5. **A page says which of its actions are the page's** (`Actions::of_page`), so Save works in a window nobody has clicked into.
   A key of the bar and an entry of it find the same ones. A mark belongs to the route it is mounted in, and counts while
   that route is its navigator's current one and is not hidden, the innermost navigator first: a page under a dialog and
   the hidden page of another tab do not count, and what is bound above the navigator goes on. Of two marks for one intent
   on one page the one that had the focus last counts, the inner one where one is in the other, and before either had it
   neither does, which is traced. A mark that went away while the menu was open performs nothing, as a node does (§4).
6. **A key belongs to the widget, not to the system.** `MenuBar` binds the keys of its entries at its own place, on each
   platform, and claims the keys nobody has the focus for (`FocusManager::claim_unfocused_keys`). So the focused field, then
   the widgets above it, hear a key before the menu. An entry may have keys a row's command may not: closing a window or a
   tab, quitting, and the editing chords. An editing chord has a meaning of its own, bound above the bar
   (`DefaultFocusTraversal`), so the bar first offers that intent at the focused node and performs its entry only where
   nothing there is bound to it: Ctrl+Z undoes the text while the user types, and the stroke otherwise. A field with nothing
   left to undo keeps the chord. Tab, Enter, Space, Escape and a key that types stay reserved. An entry shows the first of
   its keys that is free on the platform.
7. **The system's bar acts on a key only where the content did not hear it, or where the user chose it.** The content heard a
   key the bar binds before AppKit's menus are asked at all (ADR-0535 §3): one it acted on goes no further, and one it
   left it left on purpose (a field keeps Ctrl+Z with nothing to undo, §6). So while the bar is offered a key the content
   heard, or hears next (a key held with Fn), an entry of the application is off unless the user gave it a key in System
   Settings, which AppKit then looks for and of which FLUI knows nothing. Quit without a key shows macOS's and acts on
   it, as no content binds that one. Where a panel of the system has the keyboard no content heard the key, and the entry acts on its own. The keys are not answered by a delegate (`menuHasKeyEquivalent:forEvent:target:action:`): AppKit asks it once for a
   whole menu and then does not search the entries, so it would have to find the user's keys too. That a key of the
   user's is what AppKit matches in place of the entry's own, and that `userKeyEquivalent` is empty without one, is to be
   confirmed on a Mac.
8. **Enabled is asked, not told.** A menu asks each entry as it opens; no rebuild and no message goes to the system because an
   action changed. An open menu inside the window follows the action's own signal, and asks an action that gives none again
   as its item, off until then, is chosen: the answer from before the menu took the focus stands, because a text field asked
   while the focus is in the menu answers for a field without it. The strip asks for every menu before it takes the focus,
   because the next title opens with the focus in the strip. The system asks inside its call, through
   `WindowHandler::is_menu_entry_enabled`; while the application runs a handler the answer is off, which AppKit asks again
   at the next opening. It is off too under a sheet of the window and while a modal dialog holds the application. An intent
   no action performs is off in both bars. The action is asked once more as the entry is performed, and that answer counts.
9. **A choice is delivered like input.** It goes into the window's queue (`WindowHandler::menu_bar`), bound to the window whose bar was on the screen, and
   a window that closed meanwhile drops it, with a trace. It performs the operation of the picture the user saw: the pictures
   a menu was opened from are kept until the next menu opens. A menu inside the window gives the focus back before the
   intent is performed, so an entry that opens a dialog or moves the focus has the last word.
10. **The standard menus stay, and the application's entries join them.** On macOS they stand in their place in the menus of
    ADR-0535, separated from AppKit's, and where an entry has the key of a standard one, the standard one shows none. In the
    strip, Edit has the intents of the text fields, and File has `CloseWindowIntent` and `QuitIntent`, both of ADR-0350's
    request. The words of these entries are in `WidgetsLocalizations`.
11. **The bar on the screen is of the window that became the key one last**, until it closes: a panel of the system that takes
    the keyboard leaves it there. Each window has a `MenuBar` of its own or none. A window without one shows the standard
    menus alone, and so does an application with no window.
12. **The picture goes to the system once it differs.** The widget publishes after the frame that built it, and an equal
    picture is not sent. The host draws it when no menu is open, and makes anew only the menus that differ, so nothing
    changes under the pointer. Ids are those of ADR-0534 §3; `MenuCommand` there gains the key it shows.
13. **The strip is worked without a pointer.** F10 puts the focus on the first title. On Windows Alt pressed and released
    alone does too: `FocusManager::is_tap` tells it from Alt held for a chord, a press, a wheel or another window, from the
    input every host delivers, so it is checked headless and a recording replays it. The host goes on swallowing
    `SC_KEYMENU`, which says less: Alt held while the wheel turns is an Alt alone to Windows. Everywhere but on Apple's
    systems, where Option types, Alt with a letter opens the title that begins with it, by the key's place where the layout
    has no Latin letters. The arrows go through titles and
    entries, by the reading direction, and through a submenu and back; a letter goes to the next entry that begins with it;
    Escape closes one level and at last gives the focus back. From one title to the next the strip keeps one popup and
    shows it again with another page and anchor, so the grab of the press that opened the first stands for all of them.
    A menu, whoever opened it, closes as its window is no longer the active one, and the strip gives the focus back. The roles are
    menu bar, menu and menu item, a title says whether it is open, an entry its key, its mark and whether it is enabled.
14. **A submenu is a page of the menu it belongs to, on a popup whose parent is that menu's popup.**
    `PopupShow::parent` names it, and the anchor counts from the parent's page, not from the window. A host shows no child
    before its parent has a place, asks for the child again as the parent moves, and closes the child first; one dismissal
    takes the whole chain. A submenu opens on a press, on the arrow of the reading direction, and under a pointer that
    rests on its entry. While the pointer moves towards an open submenu, the entries it crosses do not take its place.

### Consequences

- Good, because one description gives the bar, the keys and the enabled state on each desktop.
- Good, because a second window needs no agreement with the first.
- Good, because a change of what is enabled costs nothing until somebody looks.
- Good, because a context menu and the bar are one code, and an entry that cannot run looks so in both.
- Bad, because a page must mark its actions for the bar to find them with nothing focused.
- Bad, because with no window open on macOS an application offers no "New Window" in the bar; the Dock's reopening makes one.
- Bad, because a label or a mark is as new as the last build of the bar; only what is enabled is asked at the time.
- Bad, because a menu of macOS opened while a handler runs a loop of its own shows the application's entries off, and a key
  of the user's that waited behind one chooses nothing.
- Bad, because a strip in the window takes its height from the content on Windows and Linux.
- Neutral, because an entry whose key the user changed in System Settings acts on both keys: the content hears the first.
- Neutral, because KDE's global menu could take the picture over the bus the status icon has
  ([protocol](https://wayland.app/protocols/kde-appmenu)). It waits, and so do native context menus and the bar of iPadOS.
  The Dock menu holds links in place of commands
  ([ADR-0563](ADR-0563-a-quick-action-is-a-link-of-the-application-on-its-icon.md)).

### Confirmation

- Through the public API, headless: an entry, its key and a button perform the intent once, at the focused widget; with
  nothing focused, at the page's mark, and not at the mark of a page under a dialog or of a hidden tab; an editing chord with a field
  focused is the field's; an entry is off where the action at the
  focus is; focus is back before the intent runs; an entry of a context menu acts on its own row; a page that rebuilds under the
  bar publishes nothing.
- The system's side is a type without AppKit: which menus are shown for which key window, how entries join the standard ones,
  which key a standard entry loses, a choice after its window closed.
- On a Mac: `appkit_window` reads the bar for two windows in turn, chooses an entry, and presses its key, which runs once.

## Pros and cons of the options

### 1. A value given to the host

- Good, because it needs no window.
- Bad, because the application tells the host of each change of what is enabled, for the widget that has the focus now.
- Bad, because there is one bar for all windows, and nothing for a bar inside the window.

### 2. A widget copied to the system

- Good, because it is written like the rest of the interface.
- Bad, because a callback knows nothing of the focus, an intent there is never dimmed, and each rebuild sends the tree.

### 3. A widget of commands

- Good, because the menu needs no state of its own.
- Bad, because the system's question is answered inside its call, on the thread of the interface.

### 4. Menus collected from the tree

- Good, because nothing is written.
- Bad, because the order, the groups and the words of a menu are design, and what is not mounted would come and go in the bar.

## More information

- Apple on the order and the names of the menus:
  [HIG, the menu bar](https://developer.apple.com/design/human-interface-guidelines/the-menu-bar).
- On macOS 26.5 a key without modifiers stops working for good once its entry was refused in validation
  ([report](https://developer.apple.com/forums/thread/832800)); under §7 the content heard such a key before AppKit.
- `SC_KEYMENU`: <https://learn.microsoft.com/windows/win32/menurc/wm-syscommand>.

Revisit §11 when an application without windows needs entries of its own.

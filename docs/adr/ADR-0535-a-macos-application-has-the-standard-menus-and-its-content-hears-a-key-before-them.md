# ADR-0535: A macOS application has the standard menus without a line of code, and its content hears a key before them

- **Status:** Accepted (2026-12-25)
- **Date:** 2026-12-25
- **Supersedes:** [ADR-0207](ADR-0207-host-input-boundary-and-timeline.md) §7 only (AppKit's key equivalents: the default of
  a key that waits for the running callback waits with it)
- **Related:** [ADR-0154](ADR-0154-capability-crates.md) §4 (the application's menu is core),
  [ADR-0350](ADR-0350-a-quit-the-user-asks-for-asks-every-window-and-a-phone-holds-its-background-for-the-writes-in-flight.md) (what Quit asks),
  [ADR-0534](ADR-0534-a-native-menu-is-a-value-and-a-status-icon-is-a-menu-with-a-picture.md) (a menu of the application's own)

## Context and problem statement

A FLUI application on macOS shows no menus: no Quit, no Hide, no Edit, so Cmd-Q, Cmd-H, Cmd-M and Ctrl-Cmd-F do
nothing, and a user of Full Keyboard Access or a screen reader finds no commands. Apple asks each application for the
standard menus, always with the same items, dimmed where they do nothing now
([HIG, the menu bar](https://developer.apple.com/design/human-interface-guidelines/the-menu-bar)).

A menu bar takes keys. AppKit sends a key equivalent to the key window's views (`performKeyEquivalent:`), then to the
menu bar, then to the first responder as `keyDown:`
([Handling Key Events](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/EventOverview/HandlingKeyEvents/HandlingKeyEvents.html)).
FLUI's view hears `keyDown:` alone, so the first Edit menu would take Cmd-C from the content that copies today, and
Cmd-V from an input method in the middle of a word.

Where do the standard menus come from, what does an entry of Edit do, and who hears a key first?

## Decision drivers

- An application that never heard of menus is right on macOS.
- The input method, then the content, then the menu: each key is acted on once.
- An entry does what its key does, an application's own binding included.

## Considered options

1. The application installs the bar with a call, standard menus included (`muda`, GPUI's `set_menus`, Electron).
2. The host installs it, and Edit's entries reach the window as commands with an answer of their own.
3. The host installs it, and an entry of Edit is its key, pressed.

## Decision

Chosen option: 3, because the content already answers these keys, for a field, a selection area and an application's
own `Shortcuts` alike, and a second route for the same commands would have to be kept in step with it.

1. **The host installs the bar as its loop starts:** the application's menu (About, Services, Hide, Hide Others, Show
   All, Quit), File (Close), Edit (Undo, Redo, Cut, Copy, Paste, Select All), View (Enter Full Screen), Window
   (Minimize, Zoom, Bring All to Front) and Help. Services, Window and Help are named to AppKit, which fills them, and
   it adds dictation and emoji to Edit. A process that has a main menu keeps it. The bar goes as the loop ends.
2. **Quit, Close, Minimize, Zoom and Enter Full Screen are AppKit's own actions**, so Quit is the request of ADR-0350 and
   Close asks the window as its button does. About is AppKit's panel, which reads name and version from the bundle.
3. **The content view runs the whole chain of a key.** `performKeyEquivalent:` of the key window's first responder
   takes the route `keyDown:` takes: the input method while a field has the focus, then the handler. What the handler
   takes is done, and so is a key the input method used: it changed the text, or a composition was open. What the
   handler leaves, or the input method passes over in silence, is offered to the menu bar by the view
   (`NSMenu.performKeyEquivalent:`). What the bar leaves too is answered with no, so what AppKit itself does with a key
   last (Cmd-backquote) goes on, and the `keyDown:` that brings the same event again is dropped. Three kinds of key differ:
   - The repeats of a key the content took are the content's, also where it leaves them: a binding that does not repeat
     would otherwise quit the application for a key held a moment too long.
   - The second key AppKit makes of one press the content left (Escape after Cmd-period, Cmd-plus after Cmd-equals) is
     not the content's: it is answered with no at once. It is known by the application's current event, which is still
     the first.
   - A key held with Fn is offered to the bar first, as an input method types its letter (Fn-E, the emoji of the Edit
     menu). The arrows and the function keys, which carry the same flag with no Fn held, are not among them.
4. **A key whose answer comes late waits for it.** Where the handler is running already the key is queued, and the view
   answers yes: the bar does not act for it. The view offers it to the bar once the content was asked and left it. Late or
   not, a key is offered only while its window is still the key one: a handler that closed the window for Cmd-W and says
   that it left the key would otherwise have Close close the next one. A key that the closing of its window drops is
   dropped.
5. **Cut, Copy, Paste, Select All, Undo and Redo press their key.** The view implements `copy:` and the others: each gives
   the handler the press and the release of Cmd with that key (Cmd and Shift with Z for Redo), and nothing it leaves goes
   to the bar again. An entry the bar runs for a key the view offers it presses nothing where the handler has just left
   the very key it would press; an entry the user gave another key presses its own. A view whose window is not the key
   one presses nothing and dims these entries: AppKit asks the main window after the key one, and Cmd-X over a colour
   panel is not for the text behind it.
6. **Cut, Copy, Paste and Select All are dimmed where the focused field says so.** `validateMenuItem:` asks the field's
   `TextStore::edit_command_enabled`, which the iOS edit menu asks already. With no field in focus the entry stays
   enabled, since only the content knows what it binds. Undo and Redo, which that question has no word for, stay
   enabled.
7. **The labels are a table in the host**, in the language macOS chose for the application among those it declares
   (`[app] languages`): AppKit has no public name for them.
8. **An application's own menus and entries with keys are a decision of their own**, over `Menu<C>`; the Dock menu holds
   links ([ADR-0563](ADR-0563-a-quick-action-is-a-link-of-the-application-on-its-icon.md)). The menus come
   between View and Window, and the order of a key in this record holds for them.

### Consequences

- Good, because each FLUI application has Cmd-Q, Cmd-H, Cmd-M, Cmd-W and Ctrl-Cmd-F with no change to it.
- Good, because Edit > Undo runs what the application bound to Cmd-Z.
- Good, because no public contract changes.
- Bad, because an application that takes Cmd-Q in its `Shortcuts` keeps the key from Quit. The entry still quits.
- Bad, because Copy is not dimmed over a selection area with nothing selected, nor Undo with nothing to undo.
- Bad, because an application that binds Cmd-C around a focused field finds Copy dimmed where the field has nothing
  selected, though the key works.
- Bad, because the table of labels is ours to keep.

### Confirmation

- Without a Mac: the order of input method, handler, bar and the dropped `keyDown:` is a type without AppKit, tested
  with every answer, a late one, a repeat, AppKit's second key and an entry with another key among them (`key_route`).
- `appkit_window` on a Mac: the bar's entries, and Quit asks the application
  (`the_standard_menus_are_there_while_the_loop_runs`); a key the content takes runs no entry, a late one runs it late, a
  Copy with a key of the user's own presses Cmd-C (`the_content_hears_a_key_before_the_menu_bar`).
- By hand on a Mac, owed: Cmd-V in the middle of a composition, Cmd-Q while an input method composes, Edit > Copy over a
  field and over a selection area, Fn-E.

## Pros and cons of the options

### 1. The application installs the bar

- Good, because an application decides about each entry.
- Bad, because one that does not has no Quit, and each that does writes the same menus.

### 2. Edit's entries are commands with an answer

- Good, because each entry could be dimmed exactly.
- Bad, because the answer is owed at once, also while the handler runs, and the intents live above the runtime that
  would have to answer.
- Bad, because an application's own Cmd-Z is not the command Undo, so its entry would stay dimmed.

### 3. An entry of Edit is its key

- Good, because there is one route.
- Bad, because an entry says less about whether it does something.

## More information

- Chromium offers the key to the page first and sends it round again where the page left it:
  <https://www.chromium.org/developers/design-documents/command-dispatch-mac/>.
- The second key of Cmd-period and Cmd-equals:
  [OpenJFX](https://github.com/openjdk/jfx/blob/master/modules/javafx.graphics/src/main/native-glass/mac/GlassView3D.m).
  Fn-E and the input method:
  [Chromium](https://github.com/chromium/chromium/blob/main/content/app_shim_remote_cocoa/render_widget_host_view_cocoa.mm).
- What AppKit adds to an Edit menu: <https://developer.apple.com/forums/thread/768960>.

Revisit when an application needs a bar without the standard menus (a kiosk, a game).

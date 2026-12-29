# ADR-0563: A quick action is a link of the application on its icon

- **Status:** Accepted (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0532](ADR-0532-a-press-on-a-notification-is-a-link-of-the-application.md) (a press is
  a link); [ADR-0339](ADR-0339-an-opened-url-has-one-destination-decided-at-the-runner.md) (where an opened
  link goes); [ADR-0534](ADR-0534-a-native-menu-is-a-value-and-a-status-icon-is-a-menu-with-a-picture.md)
  (native menus); [ADR-0154](ADR-0154-capability-crates.md) (the crate the service is in)

## Context and problem statement

A user starts something from an application's icon without opening it first: "New note" in the menu of the
taskbar button, in the Dock menu, or after a long press on a phone. Four systems have this under four names
and four ways to hear the choice. Windows starts a program with a command line, macOS sends a selector to an
object of the running application, iOS hands an item to a scene, Android sends an `Intent`. FLUI had the first
alone, as a jump list whose tasks passed arguments that each application had to read. The question: what does
an application write once, and what happens on a choice made while it does not run?

## Decision drivers

- A choice after the process ended works as one before it.
- One list in the application, and no `cfg` in it.
- An entry the user pinned to the home screen stays what it was.

## Considered options

1. A service for each system: a jump list, a Dock menu, shortcuts of a phone.
2. One list of entries that carry a value of the application's, delivered to a handler.
3. One list of entries that each open a link of the application.
4. The commands of the menu bar ([ADR-0557](ADR-0557-an-applications-menus-are-one-widget-and-an-entry-is-the-command-a-key-performs.md)),
   chosen from the icon.

## Decision

Chosen option: 3. It is the decision of ADR-0532 for another place outside the window, and the application's
`Router` already has the way in.

1. **`QuickAction::new(title, link)`**, set as a whole list through `QuickActions::set`. A list is refused
   whole, before the system is asked, where a text cannot be shown, a link is not the application's own, two
   actions open one link, or there are more than twelve. A system with less room leaves out the last ones.
   A link goes to the system with its scheme and host in lower case (`AppLinks::admit`, for notifications
   too), since Android compares both as they are written.
2. **An action is known by its link.** Android keeps an entry the user pinned under the identifier it was
   given. An index would turn a pinned "Shopping" into whatever stands third today.
3. **The Dock's menu is asked for, not set.** AppKit asks the delegate of the running application each time
   the user opens the menu, and that delegate is the host's. So the service leaves the list in a `DockMenu`
   that the composition root hands to the host once, and the host builds the menu as it is asked. Each entry
   holds its own link, so a choice opens what the user read.
4. **The changes of one UI runtime are made in the order they came**, one at a time, on Windows and Android,
   where a change blocks. Each used to have a thread of its own on Windows, and the first of two lists could
   be the one that stayed.
5. **A Linux desktop and a browser refuse the service.** Both read such entries from what is installed, the
   desktop entry and the manifest, and offer no call to change them.
6. `JumpList` is gone, and with it a task's arguments. A link is an argument of the program, which the host
   reads as it does the link of a registered scheme.

### Consequences

- Good, because "New note" is one line for four systems, and a choice on a closed application is a cold launch
  with a link, which deep links are tested on.
- Good, because a test chooses an action (`ScriptedQuickActions::choose`) and sees the link arrive.
- Bad, because an application has to declare a URL scheme, and a link is a public door: another program may
  open it too, so its route checks what it is asked.
- Bad, because on macOS the entries are there only while the application runs. An entry in the Dock menu of
  a closed one needs a plug-in bundle that the Dock loads (`NSDockTilePlugIn`).
- Neutral, because actions fixed when the application is built (a desktop entry's actions, `shortcuts` of a web
  manifest, `UIApplicationShortcutItems`) could come from `flui.toml` by the same two fields. They are in
  [gaps](../gaps.md#no-native-menus).

### Confirmation

- `a_choice_opens_the_link_of_the_action`, `a_malformed_list_leaves_the_one_there_is` and
  `an_application_without_links_has_no_quick_actions` (`flui-system`'s `system_it`).
- `a_link_reaches_the_system_with_its_scheme_and_host_in_lower_case` (`system_it`) and
  `the_host_reads_the_dock_entries_a_service_set_last` (`platform_api_it`).
- `the_list_set_last_is_the_one_that_stays` (`flui-system`): two handles of one runtime, a slow system.
- `a_shell_link_opens_the_link_under_the_title` (`flui-system`, Windows): the shell's own link object.
- The macOS, iOS and Android calls are type-checked; a run on each is owed. The one on macOS also holds that
  the runner hands the `DockMenu` to the host (`install_owner_platform`), which no headless test sees.

## Pros and cons of the options

### 1. A service for each system

- Good, because each could show all its system has: groups in a jump list, submenus in the Dock.
- Bad, because the application writes its list four times. Electron has it so: `app.setUserTasks`,
  `app.dock.setMenu`, and nothing for phones.

### 2. A value and a handler

- Good, because an action without a screen is natural.
- Bad, because a cold launch asks for the value by a second path, as ADR-0532 found for notifications.

### 3. A link

- Good, because one path serves the running and the closed application.
- Bad, because of the declared scheme, above.

### 4. The commands of the menu bar

- Good, because the Dock menu would take a command that exists.
- Bad, because a command is resolved from the widgets of a window, and a closed application has none.

## More information

- Quick actions on iOS, at launch and while running:
  <https://developer.apple.com/documentation/uikit/add-home-screen-quick-actions>.
- Apple names them as the Dock menu's counterpart:
  <https://developer.apple.com/design/human-interface-guidelines/dock-menus>.
- Pinned shortcuts, identifiers and the limit on changes from the background on Android:
  <https://developer.android.com/guide/topics/ui/shortcuts/managing-shortcuts>.

Revisit for a picture beside an entry, and for groups in a jump list with the recent documents.

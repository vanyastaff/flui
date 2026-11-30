### Added

- `WidgetsLocalizations::modal_barrier_dismiss_label` ("Dismiss") and
  `WidgetsLocalizations::menu_dismiss_label` ("Dismiss menu"); an implementation of
  `WidgetsLocalizations` states both.

### Fixed

- A dismissible popup's barrier, a dialog's or a menu's included, is one button for assistive
  technology under the Android, iOS and macOS conventions: named by the localized "Dismiss"
  ("Dismiss menu" for a menu), read after the popup, and its action pops the route with no
  value, as a tap on the barrier does. A screen-reader user there can now dismiss a dialog or a
  menu.
- A dismissible barrier whose route has popped and is still leaving offers no action, and a tap
  or a click on it no longer pops the route under it.
- A dismissible barrier pops only its own route: a tap or a click on a popup's barrier while a
  page pushed over the popup is still entering no longer pops that page.

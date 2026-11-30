### Added

- `PopupRoute::barrier_label` names a dismissible popup's barrier for assistive technology, in
  place of the localized "Dismiss".
- `WidgetsLocalizations::modal_barrier_dismiss_label` ("Dismiss") and
  `WidgetsLocalizations::menu_dismiss_label` ("Dismiss menu"); an implementation of
  `WidgetsLocalizations` states both.

### Fixed

- A dismissible popup's barrier, a dialog's or a menu's included, is one button for assistive
  technology under the Android, iOS and macOS conventions: named by the route's barrier label or
  the localized "Dismiss" ("Dismiss menu" for a menu), read after the popup, and its action pops
  the route with no value, as a tap on the barrier does. A screen-reader user there can now
  dismiss a dialog or a menu.
- A dismissible barrier whose route has popped and is still leaving offers no action, and a tap
  or a click on it no longer pops the route under it.

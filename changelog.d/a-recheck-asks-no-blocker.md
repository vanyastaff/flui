### Fixed

- `RouterHandle::recheck` asks no `NavigationBlocker` when it goes where the guard redirects a page it
  took off: a page with unsaved work under the refused one kept the Router from the page to sign in on.
- `PageHandle::dismiss` and a back swipe of a last page, which take nothing, no longer ask the page's
  `NavigationBlocker`; the dismissal ran its `on_blocked`.

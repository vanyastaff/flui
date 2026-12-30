### Fixed

- `RouterHandle::recheck` asks no `NavigationBlocker` on its way to where the guard redirects a page
  it took off, as its documentation said: a page with unsaved work under the refused one kept the
  Router from the page to sign in on.
- `PageHandle::dismiss` on the last page of a `Router` answers `Ok(false)` without asking the page's
  `NavigationBlocker`, whose `on_blocked` ran for an edit that takes nothing.

### Fixed

- A navigator whose old element, kept by a global key, is disposed after its new element mounted over the same handle (a `WidgetsApp` builder that drops a keyed layout around the home page) no longer clears the new element's pages, observers and Back place; the overlay the new element mounts takes the handle over and builds the pages in the next frame instead of staying empty.

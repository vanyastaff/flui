### Fixed

- Dialogs under one whose code panics as a `Router` edit dismisses it no longer stay on the page: `go`, `push` and `replace` dismiss them too, then hand the first panic to the caller.

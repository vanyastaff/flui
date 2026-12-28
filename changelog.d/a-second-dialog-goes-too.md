### Fixed

- A dialog whose code panics as a `Router` edit dismisses it no longer keeps the dialogs under it on the page: `go`, `push` and `replace` dismiss each of them, then hand the first panic to the caller.

### Fixed

- `PageHandle::dismiss_with` on a page of a `Router` hands its value to whoever awaits the page's result, which completed with none.

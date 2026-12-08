### Fixed

- **flui-view**: a `GlobalKey` kept while the view under it changes concrete type now names the new element. A parent's rebuild that swaps the keyed child's type no longer panics as a duplicate in debug builds, and finalizing the replaced element no longer drops the new element's registration.

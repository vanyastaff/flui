### Added

- `RenderContainer::with_decoration` in `flui-objects` takes a decoration held elsewhere in an `Arc`, and keeps that instead of a copy of it.

### Changed

- A mounted `Container` holds its `BoxDecoration` once: the view and its `RenderContainer` share it, and `RenderContainer` boxes its transform, so a `RenderContainer` is 288 bytes instead of 944 and a `Container` view 360 instead of 888. An order row of the dashboard keeps about 3 kB less, at one allocation more per decorated `Container` built.

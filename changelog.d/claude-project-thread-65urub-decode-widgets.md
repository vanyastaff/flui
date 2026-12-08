### Added

- **`flui-widgets`**: `Image` decodes a keyed source at the size its layout can show: after its
  first layout it asks for the rectangle its fit draws at the device pixel ratio, rounded up to a
  step of `2^(-1/4)` of the source, and asks again only when the box grows past that step or the
  ratio changes. `BoxFit::None`, a nine-slice and the new `Image::full_resolution()` decode the
  whole source. A smaller answer never replaces larger pixels, and a failed upgrade keeps the
  pixels shown and is not asked again until the source changes (ADR-0422).
- **`flui-objects`**: `DisplayDemand`, a record an owner hands `RenderImage::set_display_demand`
  to read the folded constraints its layout received and be woken when they change, and
  `RenderImage::box_size`, the box a layout takes for a source size under folded constraints.

### Changed

- **`flui-widgets`**: `ImageProvider::resolve_async`, `cached` and `decode_job` take the
  `ImageRequest` to decode for and answer a `DecodedImage` (the pixels and the source's size);
  `ImageServices::load` takes the request and answers the `DecodedImage`.
- **`flui-objects`**: `RenderImage::new` takes the source's size, which layout and intrinsics
  read, apart from the pixels it draws over that extent; `set_source_size` marks layout and
  `set_image` now marks paint alone.
- **`flui-painting`**: `ImageRequest` moves from `flui-assets` to `flui_painting::paint`, and
  `ImageRequest`, `DecodedImage` and `decode_step` no longer need the `decode` feature.

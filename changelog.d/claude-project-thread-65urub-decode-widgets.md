### Added

- **`flui-widgets`**: `Image` decodes a keyed source at the size its layout can show: after its
  first layout it asks for the rectangle its fit draws at the device pixel ratio, rounded up to a
  step of `2^(-1/4)` of the source, and asks again only when the box grows past that step or the
  ratio changes. `BoxFit::None`, a nine-slice and the new `Image::full_resolution()` decode the
  whole source. A smaller answer never replaces larger pixels. A load that fails, or whose
  provider panics, leaves the pixels shown: a first load, before anything of the source shows,
  stops every later request for that source; an upgrade refuses the size it asked, so a size
  that one covers is not asked again and a larger one still is (past four refused sizes that do
  not cover each other, their per-axis maximum is refused). Both hold until the source changes or
  the image mounts again. Where the context has no post-frame queue, the whole source loads as
  the image mounts (ADR-0422).
- **`flui-objects`**: `DisplayDemand`, a record an owner hands `RenderImage::set_display_demand`
  to read the folded constraints its layout received and be woken when they change, and
  `RenderImage::box_size`, the box a layout takes for a source size under folded constraints.
- **`flui-painting`**: `ImageRequest` (`flui_painting::paint`) says what size of a source a
  decode keeps: `full()` keeps the source, and `new(size_for)` keeps the size a `Send + Sync`
  function answers for the source's size; `decode_size` returns it, each axis in `1..=source`.
  `ImageRequest`, `DecodedImage` and `decode_step` build without the `decode` feature.

### Changed

- **`flui-widgets`**: `ImageProvider::resolve_async`, `cached` and `decode_job` take the
  `ImageRequest` to decode for and answer a `DecodedImage` (the pixels and the source's size).
  `Image::center_slice` takes its centre in the source's pixels, and pixels decoded below the
  source draw it scaled by their share of the source.
- **`flui-objects`**: `RenderImage::new` takes the source's size, which layout and intrinsics
  read, apart from the pixels it draws over that extent; `source_size` reads it, `set_source_size`
  marks layout and `set_image` now marks paint alone. A nine-slice's centre is in source pixels.

### Removed

- **`flui-objects`**: `RenderImage::set_intrinsic_size`; `set_source_size` sets the size layout
  reads.
- **`flui-objects`**: the `intrinsic_size` field of `RenderImage`'s `Inspect` output, now
  `source_size`.

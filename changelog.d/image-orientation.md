### Fixed

- **`flui-painting`**: a photo whose Exif names an orientation, as a phone writes, is shown upright:
  `Image::decode` and `decode_at` turn its pixels and its gain map, and lay it out at the size it is
  shown at. A JPEG's Exif and a PNG's `eXIf` chunk before its pixels are read
  ([ADR-0422](/docs/adr/ADR-0422-an-image-decodes-at-the-size-its-layout-can-show.md)).

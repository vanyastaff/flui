### Changed

- `TextStyle::font_features` and `font_variations` are `SharedSlice` lists, as `font_family_fallback` is, and
  `TextStyle::shadows` and `IconThemeData::shadows` are an `Option<Arc<[Shadow]>>`: copying a style or an icon's
  style shares them instead of allocating a copy. `FontFamilyFallback` is now
  `SharedSlice<FontFamilyName>`.

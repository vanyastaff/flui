### Added

- `Gradient`, `LinearGradient`, `RadialGradient`, `SweepGradient` and `DecorationImage` in `flui-painting` take the type of their anchors as a parameter, `Alignment` by default. One of `AlignmentDirectional` or `AlignmentGeometry` follows the text direction and is made physical by `resolve`; `LinearGradient::along_text` runs from the start of a line of text to its end (ADR-0579).

### Changed

- `DecorationImage::with_alignment` takes an anchor of any of these types, its result has that type, and it is no longer `const`.
  `Gradient::from` needs its type named where nothing else fixes it.

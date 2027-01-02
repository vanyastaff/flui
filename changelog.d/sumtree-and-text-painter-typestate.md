### Added

- **`flui-painting`**: added `LaidOutText<'a>` (`TextPainter::as_laid_out`, `TextPainter::layout_checked` and `TextMeasurement::layout_checked`), a zero-panic compile-time witness over committed text geometry that prevents layout-invalidating mutations while live.

### Fixed

- **`flui-rendering`**: split `sumtree`'s `Node` into `LeafNode`, `InternalNode` and homogeneous `Children` slices, shrinking height-2 leaf child storage from `56 B` to `24 B` per leaf and eliminating 16 runtime node- and mutation-kind `unreachable!` checks at compile time.

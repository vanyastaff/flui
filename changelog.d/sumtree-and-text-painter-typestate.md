### Added

- **`flui-painting`**: added `LaidOutText<'a>` (`TextPainter::as_laid_out`, `TextPainter::layout_checked` and `TextMeasurement::layout_checked`), a compile-time witness over committed text geometry that answers metric, cursor, placeholder and paint queries without unlaid-out state panics and prevents layout-invalidating mutations while live.

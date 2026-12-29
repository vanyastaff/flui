### Added

- **`flui-widgets`**: `Text` and `RichText` take `overflow(TextOverflow)` and `wrap(TextWrap)`. What a box
  cannot show is painted past it (`Visible`, as before), clipped at its edge (`Clip`), or left out with
  an ellipsis at the end, the start or the middle of the line (`Ellipsis`, `StartEllipsis`,
  `MiddleEllipsis`). An ellipsis keeps as many lines as the box is high for, with no line limit named.
  Assistive technology reads the whole text, a selection copies it, and a link that is not shown takes
  no focus ([ADR-0503](/docs/adr/ADR-0503-a-text-that-does-not-fit-hides-a-range-of-its-line-and-an-ellipsis-stands-in-its-place.md)).
- **`flui-painting`**: `TextPainter::hidden_text` tells the ranges an ellipsis stands for, and
  `TextPainter::overflows` whether some of the text is laid out past a box.

### Changed

- **`flui-painting`**: `TextOverflow` is `Visible`, `Clip`, `Ellipsis`, `StartEllipsis` or
  `MiddleEllipsis`; `Fade`, which nothing drew, is gone and `Visible` is the default. The painter takes
  an overflow (`with_overflow`) and no longer a string for the ellipsis, which is `…` in the style of
  the whole text. `layout`, `dry_size` and `dry_baseline` of `TextMeasurement` take a
  `TextConstraints`, which holds the greatest height too, and `ParagraphSpec` has `wrap`, `overflow` and
  `max_height` in place of `ellipsis`.
- **`flui-objects`**: `RenderParagraph::with_overflow` and `with_wrap` replace `with_ellipsis` and
  `without_soft_wrap`, and `link_bounds` takes the size of the paragraph. `shown_bounds`, `shown_caret` and
  `shown_position` answer for what a paragraph of a size shows of its text.

### Fixed

- **`flui-painting`**: a line cut by an ellipsis keeps the letters the whole line gives it, in scripts
  that join and in text of two directions; a cut word fills its line up to the ellipsis; and a label
  that stays cut is no longer shaped again at each width of a drag.

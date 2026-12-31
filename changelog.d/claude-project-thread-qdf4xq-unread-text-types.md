### Removed

- **Breaking:** `flui::painting::typography::{TextWidthBasis, StrutStyle, TextHeightBehavior,
  TextLeadingDistribution, TextDecorationConfig, TextAlignVertical}`: nothing read them. A text is as
  wide as its widest line, or as the box its parent makes it fill; the height of its lines is
  `TextStyle::with_height`; and a decoration's lines, style, colour and thickness are the fields of
  `TextDecoration`.

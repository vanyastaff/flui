# Flui Typography Values

`flui_painting::typography` holds the text-style vocabulary that widgets, render objects and
the text painter share. It is plain data: shaping and layout live in
[`text_layout`](../text_layout.rs) and [`text_painter`](../text_painter.rs), and embedded
font faces in [`fonts`](../fonts.rs).

## Modules

| Module | Types |
|--------|-------|
| `text_style` | `TextStyle`, `StrutStyle`, `FontWeight`, `FontStyle` |
| `font_settings` | `FontFeature`, `FontVariation`, `OpenTypeTag` |
| `text_spans` | `InlineSpan`, `TextSpan`, `TextLink`, `PlaceholderSpan` (a box among the words: its `PlaceholderSize`, stated or measured, its `PlaceholderAlignment` and the baseline it is read at), `PlaceholderDimensions` (the width, height and baseline offset measured for one, in logical pixels), `PlaceholderOrdinal` (which measured placeholder of the text) |
| `text_alignment` | `TextAlign`, `TextAlignVertical`, `TextAffinity` |
| `text_baseline` | `TextBaseline` |
| `text_decoration` | `TextDecoration`, `TextDecorationLines`, `TextDecorationStyle`, `TextDecorationSkipInk`, `DecorationThickness`, `TextOverflow`, `Hyphens`, `TextWidthBasis`, `TextHeightBehavior`, `TextLeadingDistribution` |
| `text_wrap` | `TextWrap` (where lines end) |
| `text_indent` | `TextIndent` (which lines stand in, and how far) |
| `baseline_shift` | `BaselineShift` |
| `text_metrics` | `TextPosition`, `TextRange`, `TextBox`, `LineMetrics` |

The files are private: every item has the one path `flui_painting::typography::<Item>`. Text
direction is `flui_foundation::TextDirection`.

## Styling text

Lengths are logical pixels as `f64`:

```rust
use flui_painting::styling::Color;
use flui_painting::typography::{FontStyle, FontWeight, TextSpan, TextStyle};

let style = TextStyle::new()
    .with_font_family("Roboto")
    .with_font_size(24.0)
    .with_font_weight(FontWeight::BOLD)
    .with_font_style(FontStyle::Italic)
    .with_color(Color::rgb(0x21, 0x21, 0x21));

let span = TextSpan::new("Hello, World!").with_style(style);
```

`TextStyle::merge` combines two styles, the argument taking precedence; `layout_affecting_eq`
compares only the fields that change glyph geometry. FLUI's `TextPainter` keeps its layout when
only the others differ: a colour, of the root or of any span, a background, a shadow, a decoration.

## Font weights

`FontWeight` is any CSS weight from 1 to 1000 (`FontWeight::try_new`), with `FontWeight::W100`
through `FontWeight::W900`, `NORMAL` (`W400`) and `BOLD` (`W700`) naming the standard steps. A
static font answers with its nearest face; a variable font draws the weight itself, so an
animated weight passes through every weight between its ends.

## OpenType settings

`FontFeature` switches a feature and `FontVariation` places a variable-font axis, each named by
an `OpenTypeTag`: four printable ASCII bytes, checked when the tag is built
(`OpenTypeTag::new(*b"smcp")`, or `OpenTypeTag::try_new` for text), so a setting the shaper
would refuse never reaches it.

## Registering fonts

An app registers a font as bytes through `flui::app::register_font`, which loads the face into the
app's `FontCollection`. Measurement, paint and carets all read the layout shaped on that
collection, so the face is visible to all three from the next shape onward, and every UI runtime lays
its text out again on its next frame:

```rust
let bytes = std::fs::read("assets/fonts/MyFont.ttf")?;
flui::app::register_font(bytes)?; // FontRegistrationError if no face parses
```

Below the app, `FontCollection::register_font` is the same door for a collection a caller built
itself.

`flui_painting::fonts` exposes the faces the build embeds, each under its feature: `ROBOTO_REGULAR`
with the default `bundled-fonts`, so a host with no usable system fonts still measures and paints
text, and `MATERIAL_ICONS_REGULAR` and `CUPERTINO_ICONS` with `material-icons` and `cupertino-icons`,
which the Material package turns on for the glyphs it draws; an application that draws
`"CupertinoIcons"` names `cupertino-icons` itself (ADR-0397). A host never supplies either icon
family.

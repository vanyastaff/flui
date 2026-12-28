### Added

- `DrawOp::Border` and `BorderBand` in `flui-painting`: the band of a border whose sides differ in width or colour, drawn by `flui-engine` as one instance in which two colours meet along the line from the corner of the box to the corner inside it (ADR-0559).

### Fixed

- `BoxDecoration` and `TableBorder` round the corners of a border whose sides have different colours; the radius was ignored. The corner of two sides of different colours is split along its diagonal, where the top and the bottom side took all of it.
- A border of different side colours on a `BoxShape::Circle` is painted; it was left out with a warning.
- The text contrast audit judges a text inside a border: the middle a ring or a band leaves open no longer counts as painted, and such a text was reported as not checked.
- The rows of a `SliverTable` keep the round corners of a border of several colours.
- `BorderSide::lerp` keeps the alignment of the side that is drawn when the other one has the style `None`, whatever its width, and a `stroke_align` that is infinite no longer turns to an inside border on the way.
- An image in a `BoxDecoration` whose radii are all zero is drawn without a clip.
- The text contrast audit counts the blur of a `MaskFilter` and the scale of a stroke in how far a shape reaches: a text beside a blurred shape was judged against the colour under the blur.

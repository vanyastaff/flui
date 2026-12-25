### Changed

- `flui-painting`: a text on one line, in one style, left to right and at most 256 bytes long, is kept as
  its glyphs in place of Parley's whole layout: a label of nine letters takes 448 bytes beside its
  painter where it took about 1.6 kB. The first box too narrow for it shapes it once more, into a layout that answers from then on
  (ADR-0533).

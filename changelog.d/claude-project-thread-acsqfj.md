### Changed

- `flui_painting::glyphs::Synthesis` carries `embolden_weight`, the weight synthetic bold adds to the face's own, in place of the `embolden` flag; `Synthesis::embolden_weight_for`, `BOLD_THRESHOLD`, `FULL_EMBOLDEN_WEIGHT`, `MAX_EMBOLDEN_WEIGHT`, `embolden_scale` and `embolden_width` state the rule.
- With `bundled-fonts`, a host's own SemiBold and heavier upright Roboto faces join the bundled Roboto, so SemiBold and heavier text in the default family paints in the host's Roboto Bold where one is installed instead of synthetic bold; lighter text, upright and italic, still measures in the bundled Regular on every host, and a family the app registers takes no host face (ADR-0451).

### Fixed

- Text asking for `FontWeight::W600` on a face with no SemiBold or heavier weight, the bundled Roboto Regular included, paints synthetically emboldened instead of Regular; the outline grows by the weight the face lacks, so 600, 700 and 900 paint apart.
- Synthetically bold text drawn transformed below 36 px in `flui-engine` (the distance-field route) weighs as much as on the pixel grid instead of up to a quarter lighter.
- Synthetically bold text advances each character by the width its outline grows at the text's logical size, each span by its own weight, so heavy synthetic weights no longer crowd their glyphs together; line breaking and carets measure the wider run, and optional ligatures stay formed.

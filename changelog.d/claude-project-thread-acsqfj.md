### Changed

- `flui_painting::glyphs::Synthesis` carries `embolden_weight`, the weight synthetic bold adds to the face's own, in place of the `embolden` flag; `Synthesis::embolden_weight_for`, `BOLD_THRESHOLD`, `FULL_EMBOLDEN_WEIGHT`, `MAX_EMBOLDEN_WEIGHT` and `embolden_scale` state the rule.

### Fixed

- Text asking for `FontWeight::W600` on a face with no SemiBold or heavier weight, the bundled Roboto Regular included, paints synthetically emboldened instead of Regular; the outline grows by the weight the face lacks, so 600, 700 and 900 paint apart.

### Fixed

- Fallback fonts: Arabic, Hebrew, Greek, Georgian, Canadian syllabics and eighteen other scripts are asked about with
  their letters. They were asked about with the first characters of their Unicode block, signs and archaic letters many
  of their fonts lack, so on Linux Arabic fell back to FreeSerif where fontconfig itself chooses the installed DejaVu
  Sans.
- Linux: a second weight of a family no longer takes the place of another family in a script's fallback list, and
  neither does a file the font scan does not read (Type 1, bitmap, WOFF).

### Changed

- Linux: fontconfig ranks for each script only the fonts that draw it, in a third of the time (57 ms instead of 183
  with 228 fonts installed, on a busy machine).

### Changed

- **`flui-painting`, `flui-app`**: a font an application registers draws the characters no other face has in every
  text, not only where a style names it: a Chinese, Thai or emoji font registered once serves the whole
  application, on the web too. The faces of the system come before it. A private character, as the icons of an icon
  font are, is still drawn only for a text that names the font
  ([ADR-0505](/docs/adr/ADR-0505-a-glyph-is-looked-for-in-every-family-its-style-lists.md)).

### Fixed

- **`flui-protocol`**: a key a chord or a key action names is one character as its reader counts them, so
  a letter with a vowel sign (`कि`), a point (`שׁ`) or a tanwin, and a Hangul syllable in its parts, are
  one key each, which were refused as two; a control character (`"\n"`, `"\r\n"`) is none, nor is
  one of more than 128 bytes
  ([#4281](https://github.com/vanyastaff/flui/issues/4281)).

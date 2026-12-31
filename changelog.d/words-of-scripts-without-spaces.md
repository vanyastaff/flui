### Added

- **`flui-painting`**, **`flui`**: the `southeast-asian-words` feature brings the dictionaries of Thai, Lao, Khmer and
  Burmese, by which their lines end between words, and `chinese-japanese-words` the one by which a double tap selects
  a word of Chinese and Japanese; both off by default
  ([ADR-0627](/docs/adr/ADR-0627-the-words-of-a-script-without-spaces-are-told-by-dictionaries-a-feature-brings.md)).

### Fixed

- **`flui-painting`**: without a dictionary a double tap on Chinese, Japanese or Thai selects a character, and no
  longer all of the characters in a row.

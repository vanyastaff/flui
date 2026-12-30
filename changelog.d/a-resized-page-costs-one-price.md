### Changed

- **`flui-painting`**: Chinese, Japanese and hyphenated paragraphs, and paragraphs with a link or a
  highlight, follow a window being resized with next to no allocation while they are out of view, as plain English does.
  Parley broke or placed their lines at each width; now it is asked once per text where they may end
  ([ADR-0491](/docs/adr/ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)).

### Fixed

- **`flui-painting`**: a text with letters set close, a soft hyphen and an indent wider than its box no
  longer panics in layout.

### Added

- `flui_painting::text_boundaries::is_line_break` says at which characters painted text ends its line.

### Changed

- A paragraph laid out at a new width no longer has its lines broken by Parley while nothing reads where they stand: they are added up from the advances its shaping holds, so a page of text out of view follows a window's edge without a line being placed. Parley still breaks at each width that moves the lines of justified text, text with spans of several sizes, text whose line ends after a hyphen or between ideographs, and Thai, Lao, Khmer and Burmese; and places those of hidden text with a background or a decoration ([ADR-0491](/docs/adr/ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)).

### Fixed

- A caret and a cut line no longer treat a vertical tab or a form feed as the end of a line: the text goes on past either, as it is painted. Select in the platform's edit menu takes the word before one of them, or before U+0085, which ends no line either.

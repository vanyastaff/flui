### Added

- **`flui-semantics`**: `SemanticsConfiguration::set_words_language` says the language of a node's own
  words apart from the one its author sets for all of it (`set_language`), and
  `SemanticsRegions::label_parts` gives the parts a label is read in where its object has a node of its
  own.

### Changed

- **`flui-widgets`**: `Localizations` puts its subtree under a semantics node that states its locale, so
  the published tree of every `WidgetsApp` has one node more, above the application's own.
  It is a box now: it goes around a scroll view and not among slivers, and not around an `Expanded` or a
  `Positioned`.
- **`flui-semantics`**: a node merged of several has a language only where all its words are in it. It took
  the first one stated.
- **`flui-widgets`**: a `Semantics` whose `language` is over nodes formed beneath it is a node too, so they
  are spoken in it, and one with no role keeps a text in another language beneath it in a node of its own.

### Fixed

- A screen reader is told the language of the application and of a phrase that names its own
  (`TextStyle::with_language`), so neither is spoken by the voice of the system's language. A text in
  several languages is read in parts, one for each stretch, and stays one name inside a button.

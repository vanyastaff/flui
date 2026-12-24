### Changed

- A `TextContext` keeps the paragraphs it lays out a second time, and a later layout shares what is kept instead of shaping the text again, as Flutter's text does through Skia's `ParagraphCache`. A text seen once costs its hash; a font registration or `TextContext::reclaim` empties the cache.

### Changed

- `TextContext` in `flui-painting` keeps the span texts a `TextPainter` measurement resolved and copies the next measurement's span texts into their room, so laying out, sizing or measuring a paragraph again asks the heap for no copy of its text (up to 4 KiB of span text is kept per context, and `TextContext::reclaim` drops it).

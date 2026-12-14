### Changed

- A `TextPainter` laid out again at another width now breaks the text it already shaped into new lines instead of shaping it again, whenever nothing else about the text changed and no ellipsis cut it. Resizing the dashboard benchmark shapes 70–78% fewer paragraphs and allocates 20–25% less; the layout is identical to a fresh shaping.

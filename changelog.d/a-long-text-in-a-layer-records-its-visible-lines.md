### Changed

- **`flui-engine`**: a long text in a translucent layer, or under a blur, a dilation, an erosion, a transform or a colour filter, is recorded over the lines that can show, as one outside of a layer is, where every glyph of it was recorded ([ADR-0562](/docs/adr/ADR-0562-a-recording-of-a-long-text-holds-the-lines-in-a-window-around-the-target.md)).
- **`flui-painting`**: the first question about a caret in a laid-out text places its lines in three blocks of memory, however many lines it wraps to, where each line had buffers of its own, and describing the lines by their characters allocates only what it answers.

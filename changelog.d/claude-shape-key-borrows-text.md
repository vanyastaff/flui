### Changed

- The shape cache in `flui-painting` keys a kept paragraph by its spans' lengths and styles and reads their text from the kept shaping, instead of copying every span's text into the key, so keeping a paragraph asks the heap for no copy of its text and the text is held once (a paragraph cut at an ellipsis still keeps its own text in the key).

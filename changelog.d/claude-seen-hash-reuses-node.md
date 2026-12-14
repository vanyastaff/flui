### Changed

- The shape cache in `flui-painting` remembers the hashes of paragraphs laid out once in a table whose capacity is its bound, so once the table is full a new hash takes the node of the hash it forgets instead of freeing it and asking the heap for another; a long-running app that keeps meeting new text (resizing, scrolling, typing) no longer allocates per new paragraph for it. A fresh context still reserves no room up front.

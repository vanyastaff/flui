### Fixed

- **A key let go under Command in a browser on macOS or iOS no longer stays held.** The browser tells
  the page nothing of that release, so the key now goes up with Command, and what it held ends there:
  a scroll by an arrow key went on being under way until the next key. A key still held then is let
  go too, until it is pressed again.

### Added
- Android: the clipboard carries markup, pictures, lists of URIs and any other media type beside its
  text, both ways. A copied picture is served by a content provider `flui build` declares, so it can
  be pasted after the application was closed.

### Fixed
- Android: reading the clipboard no longer holds the thread that draws frames.
- Android: a picture among several dropped files is found by its type, whichever of them it is, not
  read from the first one alone.

### Security
- Android: a drop that names one of the application's own private files or unexported providers is no
  longer opened.

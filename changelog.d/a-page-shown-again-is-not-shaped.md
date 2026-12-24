### Changed

- **`flui-painting`**: the shape cache of a text context counts against its 32 MiB only the texts no
  painter holds. Two pages of a few thousand rows shown in turn share every shaping of their last visit,
  where each used to push the other out, and two larger than the bound each come back with as many as fit.
  It keeps 65 536 laid-out paragraphs in place of 16 384, at most 16 of one text. A text comes back from
  any box it is kept in whose lines fit the new one.

### Added

- **`flui-painting`**: `TextContext::trim` lets go of the texts nothing shows past that bound. A
  `PipelineOwner` calls it after the layout of each frame, after one that fails, and when it goes.

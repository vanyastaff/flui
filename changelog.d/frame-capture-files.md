### Added

- `FrameCapture::write` and `FrameCapture::try_read` (off `wasm32`): a capture as a directory
  of a `header.txt` and one `<seam>.txt` a seam it holds, so two captures written under two
  roots compare with `diff -r`. `write` replaces the capture a directory holds and refuses a
  directory that holds anything else (`CaptureWriteError::Foreign`), and `try_read` refuses an entry the header does not list
  (`CaptureReadError::Unlisted`) or a header in another form (`CaptureReadError::Header`).

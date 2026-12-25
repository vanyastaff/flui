### Added

- **`flui-cli`**: `flui drive window screenshot -o shot.png` writes what the window presents to a
  PNG, and `--json` names the file in its `drive.answer`.
- **`flui-driver`**: `Window::capture` and the baseline checks take `CaptureSource::Presented` from
  the app itself, without an OS lane. A call of `window.screenshot` returns its pixels, which
  `pixels::Image::of_screenshot` reads and `pixels::encode_png` writes. `Driver::call_with_payload`
  calls any method by name and gives the bytes that follow its answer.
- **`flui-protocol`**: `endpoint::PollPace` says when a side that polls a stream polls it again at
  once and when it waits.
- **`flui-protocol`**: `framing::Frame` and `FrameReader` read a conversation's lines and payloads.
  The `page` feature spells a frame as the string a web page's script takes. `Screenshot::pixels`
  holds the rows of a capture.
- **`flui-testing`**: `HeadlessWindow::with_snapshot` gives a headless window the pixels its
  `window.screenshot` answers with.

### Fixed

- **`flui-runtime`**: the agent's answer to `window.screenshot` announced its pixels and never sent
  them. They now follow the answer on a pipe, a socket and a web page alike, as rows of RGBA
  (`image/x-rgba8`): the app writes no image format, so no app carries an encoder.
- **`flui-runtime`**: `window.screenshot` of a region that reaches past the window names the part it
  captured, and one with no part in the window is refused as `invalid_argument`.
- **`flui-app`**: on Windows an app wrote at most 512 bytes to its driver each millisecond. It now
  writes while the driver reads.

### Changed

- **`flui-protocol`**: a payload's header opens with a zero byte, which no line begins with, so
  `BlobHeader::SIZE` is 17. No released app sent a payload. `Screenshot::new` takes the pixels in
  place of a blob and is no longer `const`.
- **`flui-runtime`**, **`flui-testing`**: `Session::transmit` and `HeadlessConversation::transmit`
  give a `Frame` in place of a line's bytes; a transport writes its `Frame::into_runs`.
- **`flui-driver`**: a trace records a capture the app answered as `pixels.capture`; a capture of an
  OS lane stays `os.screenshot`.

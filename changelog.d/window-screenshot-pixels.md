### Added

- **`flui-cli`**: `flui drive window screenshot -o shot.png` writes what the window presents to a
  PNG, and `--json` names the file in its `drive.answer`.
- **`flui-driver`**: `Window::capture` and the baseline checks take `CaptureSource::Presented` from
  the app itself, without an OS lane. `Driver::call_with_payload` calls any method by name and gives
  the bytes that follow its answer, which `pixels::Image::of_screenshot` reads and
  `pixels::encode_png` writes.
- **`flui-protocol`**: `framing::Frame` and `FrameReader` read a conversation's lines and payloads.
  The `page` feature spells a frame as the string a web page's script takes. `Screenshot::pixels`
  holds the pixels where the answer did not cross a wire.

### Fixed

- **`flui-runtime`**: the agent's answer to `window.screenshot` announced its pixels and never sent
  them. They now follow the answer on a pipe, a socket and a web page alike, as rows of RGBA
  (`image/x-rgba8`): the app writes no image format, so no app carries an encoder.

### Changed

- **`flui-protocol`**: a payload's header opens with a zero byte, which no line begins with, so
  `BlobHeader::SIZE` is 17. No released app sent a payload.
- **`flui-runtime`**, **`flui-testing`**: `Session::transmit` and `HeadlessConversation::transmit`
  give a `Frame` in place of a line's bytes; `Frame::into_bytes` is what a transport writes.

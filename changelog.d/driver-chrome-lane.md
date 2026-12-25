### Added

- `flui-driver`'s Chrome lane (feature `chrome`): `Driver::launch` of an `Artifact::WasmBundle` serves the web build on the loopback (for its own `Host` alone), starts the Chrome of the host headless at `Launch::viewport` and reaches the page's agent through its export. It needs Chrome alone, draws by the processor where the host has no GPU, listens on no port but the page's, and reaches no network: the driver speaks the DevTools protocol over two pipes nobody else holds. The mouse, touch and pen pointers, the wheel, keys and an input method's composition arrive in the page as trusted events; `Window::capture(CaptureSource::Os)` captures the canvas, decoded by the driver's one PNG decoder.
- `lane::Lane::waited`: a lane hears of each pause of a sequence, which only the driver waits out; the Chrome lane counts a double click by it.
- `flui_driver::browser`: the command that starts a Chromium on two pipes on Unix (`on_pipes`), and the reader of its messages (`parse`).
- `testing::ScriptedBrowser`, a stand-in for Chrome behind a pair of pipes, playing a page whose agent a script answers, and `testing::chrome`: the page's server, and a page in a real Chrome with the lane on it.

### Changed

- An input-method composition in an OS-path sequence becomes `OsEvent::Composition` steps, which only a lane whose `LaneCapabilities::compositions` is set takes; it is refused before the desktop is locked, at `lane::send_guarded`, and by every other lane's `send`, where `steps::os_events` refused it before.
- `Error::ReleaseFailed` carries the failure that stopped the input before the release (`first`), and `Error::effect`, `Error::may_have_run`, `Error::is_cannot_verify` and `Error::missing_capability` answer from it: `lane::send_guarded` keeps an interrupted run cannot-verify and an unanswered act `may_have_run` when the release after it fails.

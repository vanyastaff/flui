### Changed

- **`flui-native`**: the clipboards of Windows, macOS and iOS queue their requests in one
  bounded queue with one set of answers. On macOS and iOS a request past the forty seconds it may
  wait for its turn is now refused `Timeout`, and a write whose work panics is answered
  `Unavailable` instead of being abandoned.
- **`flui-native`**: a rich clipboard write that Windows or macOS cannot place whole is refused
  `Unavailable`; on Windows the clipboard then keeps what it held. Before, the representation
  was dropped and the write answered `Ok`.
- **`flui-native`**: macOS, iOS, Android and the Web leave the keyboard layout position empty. The
  Web no longer names every layout `en-US`.

### Fixed

- **`flui-native`**: on the Web a write with a media type the browser does not take
  (`ClipboardItem.supports`) goes without that type. Before, the browser refused the whole write,
  its text included.
- **`flui-native`**: HTML dragged from a Windows application that writes `HTML Format` without its
  header is read, as a paste of it already was.
- **`flui-native`**: `text/html` written or asked for as a media type crosses the Windows clipboard in
  `HTML Format`. It was written without the format's header, which other applications refuse, and
  read with the header left in.

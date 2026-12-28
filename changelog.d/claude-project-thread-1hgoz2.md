### Fixed

- **`flui-native`**: on the web, the address the page opened with reaches the application with its
  fragment again, unless the page routes by hash.
- **`flui-driver`**: a trace keeps the recording of an app that animates through a long command. It
  lost the oldest events past 1024, about seventeen seconds of frames.

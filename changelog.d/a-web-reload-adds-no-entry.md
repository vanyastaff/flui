### Fixed

- **`flui-native`**: on the web, a reload of a page that handles Back (an open dialog, a `PopScope` on the root page) adds no entry to the browser's history, with a `Router` and without one.

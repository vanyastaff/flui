### Fixed

- **`flui-native`**: on the Web, a page reloaded while its root handles Back (an open dialog, a
  `PopScope`) keeps to the two history entries it had. Each reload added one, and each took a press
  of Back that changed nothing before the site was left.

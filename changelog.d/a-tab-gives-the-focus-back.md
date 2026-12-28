### Fixed

- **`flui-widgets`**, **`flui-cupertino`**: a tab of `Branches` or `CupertinoTabScaffold` that had
  the focus as it was left takes it back as it is shown, unless the focus is elsewhere, on the tab
  bar for one. The controls of a scaffold's tab out of sight no longer take the focus.
- **`flui-widgets`**: Tab goes on from the last control of a page to what is around its navigator,
  such as the tab bar of a shell. It went around inside the page. A dialog or a menu still keeps it.

### Fixed

- **`flui-widgets`**: `Branches` moves the focus with the branch: a tab that comes back has the
  focus it had, when the focus was inside the tab it takes the place of. A focus on the tab bar
  stays there.
- **`flui-widgets`**: Tab goes on from the last control of a page to what is around its navigator,
  such as the tab bar of a shell. It went around inside the page. A dialog or a menu still keeps it.

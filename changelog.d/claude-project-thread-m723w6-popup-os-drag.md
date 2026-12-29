### Fixed

- **`flui-native`**: files, text and whatever else another application drags reach a menu that goes past its
  window's edge on X11, Wayland and Windows: the drag is told to the window, at the point of its content the
  menu is over, and leaves it as the menu goes (ADR-0536 §6). The menu's surface took no drag before.
- **`flui-native`**: a drag let go over an X11 window that went since the pointer last moved ends as cancelled at
  once, and a FLUI window or menu that went answers the source of another application. The source waited five
  seconds for an answer before.

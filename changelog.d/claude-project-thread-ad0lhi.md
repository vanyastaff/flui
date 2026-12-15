### Fixed

- **`flui-runtime`**: a window shown again after it was unseen (a Wayland surface entering its
  output, a toplevel no longer suspended, a window restored from a covering) no longer relays out,
  repaints and presents its whole tree when nothing changed meanwhile; an idle application draws
  no frame on such a return, and work gathered while the window was unseen is still drawn at once.

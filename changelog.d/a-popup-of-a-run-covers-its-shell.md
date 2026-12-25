### Changed

- A popup a page inside an `Outlet` opens (`PageHandle::push_popup`, so `show_dialog` and `OpenContainer`) is held by the Router's outer navigator, above the shell: its barrier covers the bars the shell draws, as Flutter's `showDialog` does by default. It is built there, so a `Theme` or another value the shell provides to its pages does not reach it: read the value in the page and capture it. Popup and context menus stay on the nearest navigator (ADR-0443 §2).

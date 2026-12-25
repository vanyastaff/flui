### Changed

- A popup a page inside an `Outlet` opens (`PageHandle::push_popup`, so `show_dialog` and `OpenContainer`) is held by the Router's outer navigator, above the shell: its barrier covers the bars the shell draws, as Flutter's `showDialog` does by default. It is built there, so what the shell provides to its pages (a `Theme`, the run's handle from `Router::<C>::of`) does not reach it: read the value in the page and move it into the popup. Popup and context menus stay on the nearest navigator (ADR-0443 §2).

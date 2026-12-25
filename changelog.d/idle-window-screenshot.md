### Fixed

- `window.screenshot` of a window with nothing new to draw is answered. The window drew no frame for
  a screenshot it held no image for, so the request timed out, and after four of them every later one
  was refused as busy until the window closed. The window now draws its scene once for it, and a
  screenshot whose window draws no frame within two seconds is refused as having no image.

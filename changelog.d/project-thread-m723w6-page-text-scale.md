### Changed

- **The page `flui build` writes for the Web** asks the browser for the system's text scale
  (`<meta name="text-scale" content="scale">`). In a browser that knows the tag the scale reaches
  `MediaQuery` as on the other platforms, and Chromium on Windows no longer zooms the whole page for it. A
  page of your own (`[web] page`) needs the tag for the same.

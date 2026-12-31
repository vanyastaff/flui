### Fixed

- **`flui-rendering`**: an animation the raster side runs (`AnimatedOpacity`, `AnimatedSlide` and the like) that ended
  while its widget was out of view leaves the scene once the widget is shown again. Until another animation ended, a
  scroll repainted the whole way of its motion.

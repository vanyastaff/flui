### Fixed

- **`flui-material`**: an `AppBar` or `SliverAppBar` with actions and no title keeps the actions at the
  end edge. They stood at the start edge, beside the leading slot.
- **`flui-material`**: the label of a `Chip` or `FilterChip` is one line in the room the chip has, cut
  with an ellipsis. A long label ran out of the chip and carried the delete button with it, where no
  tap reached it.
- **`flui-material`**: an indeterminate `LinearProgressIndicator` or `LinearWavyProgressIndicator` keeps
  the 4 dp gap around both of its bars. The track ran through the second one.
- **`flui-widgets`**: a `CarouselController` handed to a mounted `Carousel` on a rebuild knows the active
  item at once. `index()` answered `None` until the carousel scrolled.

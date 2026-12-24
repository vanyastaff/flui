### Fixed

- **`flui-driver`**: a press on a busy machine is no longer refused as "something holds the pointer elsewhere" when
  the lane's own thread was held while it waited for its move to show.

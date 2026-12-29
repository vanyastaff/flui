### Changed

- A repainted parent of more than four children allocates nothing for the order it painted them in, nor for the list of the repaint boundaries among them, once the frames before it have grown the room. A `ListWheelScrollView` that turns within an item asks nothing of the heap.

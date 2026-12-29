### Changed

- A repainted parent of more than four children allocates nothing for the order it painted them in, nor for the list of the repaint boundaries among them, once two frames have done it. A `ListWheelScrollView` that turns within an item asks nothing of the heap.

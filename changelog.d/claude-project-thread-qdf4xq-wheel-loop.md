### Added

- `ListWheelScrollView::looping`: the first item follows the last one and the wheel turns round and round. A move to an item goes to its nearest copy, and Home and End stay on the turn the wheel is in (ADR-0544).
- `ListWheelScrollView` tells a platform its position as an item among the others, and turns until an item that takes focus, or that assistive technology asks to see, is in its middle (ADR-0544).

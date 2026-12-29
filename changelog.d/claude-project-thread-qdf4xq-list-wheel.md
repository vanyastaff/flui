### Added

- `ListWheelScrollView`: a list whose items stand round a cylinder and whose centre item is selected, as in a picker. Every scroll rests on an item, and the wheel stays on its item when the count, the item extent or, with `find_index_by_key`, the order changes. `ListWheelController` reads and moves the selected item, and `on_selected_item_changed` hears each change once (ADR-0544).
- `flui::rendering::objects` names what a wheel is shaped by: `WheelShape`, `WheelOpacity` and the types of their values.
- `ScrollOffsetWriter::restate`: says the same content by another offset, without a scroll.

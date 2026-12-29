### Changed

- Android: a click of a mouse wheel arrives with `ScrollPrecision::Notched`, so it eases a scroll view over 150 ms, as on a Mac, and turns a `ListWheelScrollView` by one item. A packet below one click on the axis, as a high-resolution wheel turned slowly sends, stays `Unknown` (ADR-0544).

### Fixed

- `flui-objects`: `RenderSliverList` tracks anchor corrections through `AnswerSettlement` instead of a flat `pending_correction`, so a walk that fails partway through returns its correction only to a subsequent layout whose offset still names the row that walk showed.

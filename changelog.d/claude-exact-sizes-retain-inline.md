### Changed

- A `TextMeasurement` under `TextSizing::exact` in `flui-painting` keeps the answers it finds for a paragraph inline instead of collecting them in a heap list, so measuring a warm paragraph asks the heap for no more than under `TextSizing::fixed` (one allocation instead of two for a one-span paragraph).

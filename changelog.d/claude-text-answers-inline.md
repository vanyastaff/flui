### Changed

- **`flui-painting`**: a `TextPainter` layout resolves its text sizes inline and keeps only those that hold an exact answer, so a layout at a fixed or linear text scale makes one allocation fewer and its painter holds no list of sizes (`dashboard_startup_3000`: 632 094 to 617 047 allocations, 148 940 069 to 147 856 685 live bytes).

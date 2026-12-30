### Changed

- **`flui-engine`**: a 3D scene on whole pixels is shown in the page's own render pass. A page of six still scenes is one pass, was 13.
- **`flui-engine`**: cards that hold groups with groups in them share render passes. 24 cards with two such groups each are 4 passes, were 50.

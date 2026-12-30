### Changed

- **`flui-engine`**: groups, blurs, shadows and 3D scenes cut by a path or by several shapes are drawn in the page's own render pass. 24 fading cards cut by one path are 3 passes, were 73, and 24 blurs or shadows under it are 5, were 121.
- **`flui-engine`**: groups under a mode that reads what is under them share one copy of it whatever cuts them.

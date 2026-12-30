### Changed

- **`flui-engine`**: panes of glass cut by a path or by several shapes are drawn in the page's own render pass: 24 frosted cards under a path take 5 passes, were 29. A colour filter that ends a backdrop filter ("blur, then saturate") costs no pass.

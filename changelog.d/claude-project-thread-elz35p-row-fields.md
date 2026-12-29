### Changed

- **`flui-painting`**: `BoxDecoration::gradient` and `BoxDecoration::image` are boxed, so a decoration of a colour and a border is 304 bytes and not 528. Its constructors and `set_gradient` take the values as before.
- **`flui-painting`**: `TextSpan::semantics_label`, `mouse_cursor` and `link` are methods and no longer fields; `with_semantics_label`, `with_mouse_cursor` and `with_link` set them. The serialized form of a span is unchanged.
- **`flui-rendering`**: the layout generation of `RenderState` and `RenderNode` (`layout_generation`, `was_placed_by`) is a `u32`.
- **`flui-view`**: an element keeps the number of the build pass it last built in, and a frame no longer grows a table of what it built, which held about 16 bytes for each element of the largest page an application had shown.
- A row of a long table that builds every row keeps an eighth less heap: 21.9 kB in the dashboard of 3 000 orders, where it kept 25.1.

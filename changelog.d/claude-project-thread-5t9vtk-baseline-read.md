### Fixed

- **`flui-rendering`**: a parent that aligns a child on its baseline lays out again when the child moves its baseline at an unchanged size, also when the child is a relayout boundary or sits under boxes that forward its baseline. Before, a row over an `OverflowBar` whose direction reversed, or over a first-that-fits layout that showed another alternative, kept the child where the old baseline put it until something else laid the row out.

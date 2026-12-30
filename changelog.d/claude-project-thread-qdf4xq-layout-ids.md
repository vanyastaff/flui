### Changed

- **`flui-widgets`**, **`flui-rendering`**: `LayoutId::new` and `MultiChildLayoutParentData` take the
  id as a `Cow<'static, str>`, so a constant id is not copied. Pass a `String` where the id is built
  at run time and a `&'static str` where it is not; `MultiChildLayoutParentData::id` holds the same.
- **`flui-objects`**: `RenderCustomMultiChildLayoutBox`, which lays out a `Scaffold` and a navigation
  bar, keeps the ids of its children between layouts and allocates nothing for them.

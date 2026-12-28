### Added

- `RawTextField::read_only` and `RawTextFormField::read_only` in
  `flui-widgets` pass the mode on to their `EditableText`, so a field built
  from them can be focused, selected and copied from but not edited.

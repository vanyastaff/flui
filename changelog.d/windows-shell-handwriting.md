### Added

- **`flui-native`**: Windows 11 builds (22H2 / build 22621+) now enable Shell Handwriting
  (`ITfHandwriting::SetHandwritingState(TF_HANDWRITING_ENABLED)`) on the TSF thread manager via
  `QueryInterface`, allowing stylus handwriting directly into focused FLUI text fields with zero
  static PE imports above build `10240`.

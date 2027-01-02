### Added

- **`flui-native`**: Windows 11 builds (22000+) dynamically resolve `DCompositionBoostCompositorClock`
  from `dcomp.dll` to boost Dynamic Refresh Rate panels during sustained animation frames and live
  resize, returning to the base cadence when idle with zero background timers or static PE imports
  above build `10240`.
- **`flui-native`**: Windows display colour sampling now recognizes linear `scRGB`
  (`DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709`) and Windows 11 24H2 Auto Color Management (`WCG` via
  `DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2`) separately from full HDR.

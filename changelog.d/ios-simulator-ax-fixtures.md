### Added

- **`flui-driver`**: `testing::SimulatorRecording`, `RecordedElement`, `RecordedDevice` and `RecordedWindows`, the Simulator's windows as a Mac's accessibility API served them, kept as JSON and served again to the iOS Simulator lane's screen search and walk; on macOS `testing::record_simulator_windows` records them through the lane's own reader, and the example `ios_simulator_record` writes one recording of a device.
- **`flui-driver`**: `ios_simulator::roles::served_role`, `container_type`, `ContainerType`, `is_text_input`, `SECURE_SUBROLE` and `SEARCH_SUBROLE`, and `ios_simulator::tree::window_facts`.

### Fixed

- **`flui-driver`**: the iOS Simulator lane reads DeviceHub's window (Xcode 27.1): a subrole the window's own toolbar buttons fail to answer no longer fails the read, the screen of a turned device is found though DeviceHub keeps its group upright, and the role table names what DeviceHub serves: a text field for an editable text input (of the subrole `AXSecureTextField` for a password), a group for a list, a landmark or a group, and a grid for a data table.

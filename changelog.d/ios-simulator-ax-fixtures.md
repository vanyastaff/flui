### Added

- **`flui-driver`**: `testing::SimulatorRecording`, `RecordedElement`, `RecordedDevice` and `RecordedWindows`, the Simulator's windows as a Mac's accessibility API served them, kept as JSON and served again to the iOS Simulator lane's screen search and walk with the failures and cut lists the reader met; on macOS `testing::record_simulator_windows` records them through the lane's own reader, within `testing::RECORD_MAX_NODES` and `RECORD_MAX_DEPTH`, and the example `ios_simulator_record` writes one recording of a device. `testing::wait_for_committed_window` waits for an app's first window and semantics tree.
- **`flui-driver`**: `ios_simulator::roles::served_role`, `container_type`, `ContainerType`, `is_text_input`, `SECURE_SUBROLE` and `SEARCH_SUBROLE`, and `ios_simulator::tree::window_facts` and `SCREEN_ROLE`.

### Fixed

- **`flui-driver`**: the iOS Simulator lane reads DeviceHub's window (Xcode 27.1): a subrole the window's own toolbar buttons fail to answer no longer fails the read (a group's still does), the screen of a turned device is found though DeviceHub keeps its group upright, and the role table names what DeviceHub serves: a text field for an editable text input (of the subrole `AXSecureTextField` for a password), a group for a list, a landmark or a group, and a grid for a data table.

### Added

- **`flui-native`**: Windows OLE drag-and-drop now reads `TYMED_ISTREAM` payloads (enforcing
  `TransferLimits` before and during chunked reads) alongside `TYMED_HGLOBAL`.
- **`flui-native`**: Windows drop targets now drive `IDropTargetHelper` (`CLSID_DragDropHelper`) so
  native Shell drag thumbnails and effect badges remain visible while dragging over FLUI windows.

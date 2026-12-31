### Fixed

- **`flui-widgets`**: `Focus`, `FocusScope`, and `EditableText` now validate and commit focus-tree attachment or replacement before applying flags or installing registrations, and settle focus listeners while holding the live `FocusAttachment` so a refused external node leaves its live owner intact and a listener or destructor panic does not leak the node attached.
- **`flui-widgets`**: focusable lists (`ListView::focusable`, `GridView::focusable`, `FocusableSliver`) now preserve the remembered row's identity across keyed index shifts instead of cascading the remembered index across shifted rows.
- **`flui-widgets`**: `FormHandle::submit` now visits focusable list rows in ascending logical row order instead of raw focus-tree attachment order when focusing the first failing field.

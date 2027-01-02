### Added

- **`flui-widgets`**, **`flui-native`**: in a browser, a password manager finds, fills and offers to save the fields of
  a window that name an `Autofill`, grouped by their `Form`. `FormHandle::save` tells it that the form was sent
  ([ADR-0647](/docs/adr/ADR-0647-a-window-tells-its-host-of-every-field-a-password-manager-may-fill-and-a-page-holds-a-real-input-for-each.md)).
- **`flui-platform`**: `TextStoreHost::autofill` and the contract behind it, `AutofillHost` and `AutofillTarget`.

### Added

- `flui-native`: deactivate the Windows UI Automation accessibility bridge on `WM_SETTINGCHANGE` when both `SPI_GETSCREENREADER` and `UiaClientsAreListening` report no active screen reader or UIA client.
- `flui-native`: read the text scale a browser gives the page into `SystemPreferences::text_scale`: the font size chosen in the browser and the scale of the system.

### Fixed

- `flui-objects`: move `RenderToolbarItems` overflow clipping onto `OverflowClip` and implement `describe_approximate_paint_clip` so semantics and input-region walks clip overflowing toolbar commands.
- `flui-widgets`: place `InteractiveViewer`'s zoom semantics above `Focus` so an enclosing `Semantics::label` merges onto the viewer's numeric-range node even when content pans out of the viewport.

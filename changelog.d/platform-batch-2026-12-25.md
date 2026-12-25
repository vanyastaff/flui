### Fixed

- `Locale::is_rtl` reads the script of the tag, and without one the script its language is usually written in where its region is, from CLDR 49: `ug`, `ckb`, `dv`, `sd` and `pa-PK` run right to left, `ur-Latn` and `sd-IN` left to right. `GlobalWidgetsLocalizations` lays a locale out the same way.
- An application on a Windows machine with Modern Standby hears `SystemNotice::Sleep` and `SystemNotice::Wake` for a sleep, and not for hibernation alone.
- A window on X11 whose driver presents without the server's Present extension, as Mesa's software Vulkan driver does, starts about as many frames as its display shows; one that animated drew as fast as the processor allowed.

### Removed

- `flui_widgets::RTL_LANGUAGES` and `GlobalWidgetsLocalizations::is_rtl_language`: ask `Locale::is_rtl`.

### Added

- `NewSwapChain::mode`, given by `NewSwapChain::presented_in`: a window's host knows the mode its renderer presents in.

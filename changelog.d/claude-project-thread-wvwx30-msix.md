### Added

- `flui build windows --msix` makes an MSIX package: its identity from `flui.toml` (`[app] id` and `version`, `[signing.windows] publisher`, an unsigned test package without one), the URL schemes and file types the linked crates declare as `uap:Protocol` and `uap:FileTypeAssociation`, the project's logos or FLUI's, packed with `makeappx` on Windows or `makemsix` elsewhere and signed with `signtool` and `[signing.windows] certificate` on Windows; `flui doctor` warns a Windows project that names no publisher (`project.windows-identity`).

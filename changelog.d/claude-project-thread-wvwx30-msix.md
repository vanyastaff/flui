### Added

- `flui build windows --msix` makes an MSIX package: its identity from the `flui.toml` of the directory the build runs in (`[app] id`, `version` with `build` as the Revision, `[signing.windows] publisher`, an unsigned test package without one), the URL schemes and file types the linked crates declare as `uap:Protocol` and `uap:FileTypeAssociation`, the project's logos or FLUI's, packed with `makeappx` on Windows or `makemsix` elsewhere and signed on Windows with `signtool` and `[signing.windows] certificate` or `thumbprint`, time-stamped with `timestamp_url`. What the project or the host decides is refused before the compile, `<output>/msix` is replaced only when an earlier build made it, and a failed tool keeps the earlier package. The `--json` result's `signing` says whether the package is `signed`, `unsigned` or a `test-package`. `flui doctor` checks the identity and signing key of a Windows project as the build resolves them, reports each refusal in the build's text, and warns one that names no publisher, whose password is unset, or that names a key on a host other than Windows (`project.windows-identity`).
- New projects ignore `*.pfx` signing keys in their `.gitignore`.

### Changed

- `[app] display_name` of white space alone is refused when `flui.toml` loads.

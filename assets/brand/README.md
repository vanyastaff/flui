# FLUI's icon

The four plates are FLUI's trees, bottom to top: `View` (a dashed outline, since a view only
describes), `Element`, `RenderObject` and `Layer`, which carries the finished interface.

| File | Use |
|------|-----|
| `flui-icon.svg` | The icon at 64 px and larger |
| `flui-icon-small.svg` | The icon below 64 px: three plates and one shape, which stay legible at 16 px |
| `flui-icon-square.svg` | Stores that round the corners themselves (App Store, Google Play) |
| `flui-mark-mono.svg` | One colour, no background |
| `flui.ico` | Windows executables, and the windows of the examples on every desktop: 16 to 256 px |
| `flui.icns` | macOS bundles: 16 to 1024 px |

Colours: `#12343B` background, `#FFF4E6`, `#F2A541` and `#23787A` plates, `#5FA8A5` outline,
`#FF6B3D` accent.

Copies rendered from these files: the default logos of a Windows package
(`crates/flui-cli/src/templates/windows/`), the book's favicon (`book/theme/`) and the gallery's
`examples/gallery/assets/flui-icon.png`. A change to the icon renders them again; a package logo is
a 64-colour PNG under 4 KB, since every package without its own logos carries it.

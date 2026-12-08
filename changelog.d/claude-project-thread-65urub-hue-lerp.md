### Added

- `HslColor` and `HsvColor` implement `Lerp` (and `Clone`, `Copy`, `PartialEq`), so a `Tween` animates them. The hue takes the shorter arc of the colour wheel, and a grey, black or white end takes the other end's hue instead of passing through red.

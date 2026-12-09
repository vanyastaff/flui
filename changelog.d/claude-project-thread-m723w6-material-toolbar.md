### Changed

- flui-material: a `MaterialApp` on Android shows Material's toolbar over a touch selection in place of the plain strip: a card 44 px tall with a round end at each side, raised one level, white with black labels (`0xFF424242` with white labels in the dark, the theme's surface and on-surface once a theme sets its own), buttons padded 14.5 px toward the ends and 9.5 px between, labels at the start of their rows, and `more_vert` in the scheme's on-surface-variant for the commands it has no room for. Other platforms keep the plain toolbar, as Flutter shows this look on Android only.

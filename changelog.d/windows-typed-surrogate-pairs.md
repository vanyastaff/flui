### Fixed

- **`flui-native`**: on Windows an emoji, or any other character outside the BMP, that an on-screen keyboard, a macro tool or `flui drive` types as Unicode packets reaches the text field. Each half of its surrogate pair arrived as an unidentified key and the character was lost.

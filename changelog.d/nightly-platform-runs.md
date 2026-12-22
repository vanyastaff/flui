### Fixed

- `flui build android` and `flui run` on an Android device pass `zipalign` its alignment operand: without it every APK build failed at the align step with `zipalign`'s usage text.

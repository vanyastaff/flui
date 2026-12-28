### Security

- Require zbus 6.9 or later and lock it at 6.9.0, resolving RUSTSEC-2026-0724 (a message with
  an unknown header field stops zbus reading the connection) for flui-native's own D-Bus code.
  zbus 5, still reached through atspi by `accesskit_unix` and flui-driver's Linux lanes, has
  no patched release; the advisory is ignored for it, with its reason, until those crates move
  to zbus 6.

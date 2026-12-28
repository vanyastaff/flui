### Security

- zbus is locked at 6.9.0 for flui-native's own D-Bus code, which requires 6.9 or later, and at
  5.19.1 for what reaches it through atspi (`accesskit_unix` and flui-driver's Linux lanes). Both
  resolve RUSTSEC-2026-0724: a message with an unknown header field stopped zbus reading the
  connection.

### Security

- zbus is locked at 6.10.0 for flui-native's own D-Bus code, which requires 6.10 or later, and at
  5.19.2, with zvariant 5.15.2, for what reaches it through atspi (`accesskit_unix` and
  flui-driver's Linux lanes). They resolve RUSTSEC-2026-0724, RUSTSEC-2026-0740 and
  RUSTSEC-2026-0741: one message from another program could end the connection to the bus or use up
  the memory.

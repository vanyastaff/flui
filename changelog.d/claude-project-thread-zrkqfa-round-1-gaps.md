### Fixed

- **`flui-interaction`**: a long press released from the wake its own deadline publishes is announced before its end, and one still waiting for its contact is announced when it wins.
- **`flui-interaction`**: a double tap that a preferred gesture holds back is announced once both of its contacts are won, and a loss, a cancel or a drop of the recognizer leaves both contests. The first contact used to stay behind as a member that nobody answered for.
- **`flui-interaction`**: a contact that a callback of the same Down pressed for its pointer ends with a `Cancel` to its targets, as any superseded contact does.

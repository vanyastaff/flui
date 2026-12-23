### Added

- **`flui-cli`**: `flui drive <group> <member>` makes one call of an app started with
  `flui run --agent` and exits: `flui drive window snapshot`, `element tap --name Save`,
  `wait until --appears "role=label,name^=Saved"`, `app reload`. Every method of the agent protocol
  is a command, its flags are the method's parameters, and `flui drive call <method> --params`
  takes them as JSON. A refused call or a check that does not hold exits 1, and `--json` gives
  `drive.answer` and `drive.error` events (ADR-0421 §7).
- **`flui-driver`**: `Driver::observe` reads an app that is already running beside the client that
  drives it, as `Driver::attach` drives one.

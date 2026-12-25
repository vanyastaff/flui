### Fixed

- On Windows a secret whose file is damaged at its start answers `SecretError::Unreadable`, not `Failed`: Windows calls such bytes an invalid parameter.

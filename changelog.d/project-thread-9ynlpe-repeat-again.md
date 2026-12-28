### Fixed

- **`flui-animation`**: a finite `RepeatMode::Restart` repeat begun at the upper endpoint plays every
  iteration it was asked for, so a finished repeat can be played again. It played one too few, and
  `Iterations::Finite(1)` jumped to the lower endpoint and back within a frame.

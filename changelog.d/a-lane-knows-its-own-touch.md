### Changed

- **`flui-driver`**: `lane::windows::activity::Observed::Digitizer` names who sent the input
  (`sender: Sender`) in place of `from_device`.

### Fixed

- **`flui-driver`**: the Windows lane takes its own touch and pen for its own. On Windows Server 2025
  raw input comes from the synthetic device the lane injects through too, and the first touch or pen
  press ended the run as interrupted by the person. The lane notes the device it made, and sends
  nothing through one that Windows does not list. Input from any other device still ends the run, and
  the reason names it where Windows does.

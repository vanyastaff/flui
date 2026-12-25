### Added

- **`flui-driver`**: `lane::aim`, the one rule of where a press and a turn of the wheel act on a
  desktop with one pointer: `Desktop`, `aim_move`, `admitted`, `aim_press`, `aim_release`,
  `arrives`, `unmoved` and `WindowFrame`.

### Changed

- **`flui-driver`**: `steps::OsEvent::PointerDown` and `PointerUp` carry `at`, the point the
  pointer acts at, and a sequence that presses a pointer before moving it is refused as an invalid
  argument by every lane, where each lane refused it by a rule of its own. With the point in the
  event, `lane::windows::contacts::Contacts::down`, `lane::macos::pointer::Step::Down` and
  `Step::Up` take it.
- **`flui-driver`**: the X11, Windows and macOS lanes answer `busy` for a press or a turn of the
  wheel once the app's window has moved or changed its size since the lane located it, as the
  Android lane does.
- **`flui-driver`**: a person who moves the mouse, the window or the focus while an event is sent
  ends the run as theirs (`interrupted_by_user`) on every lane, where the check their input broke
  could answer in its place, as a failure of the app.
- **`flui-driver`**: a move on X11 that does not bring the pointer to its point is refused as
  `outside_target`, as it is on Windows.

### Fixed

- **`flui-driver`**: a press, a release and a turn of the wheel act at the point their event names.
  The X11 and Windows lanes read the system's pointer back and move it to that point first (a
  scroll elsewhere in the sequence, or an app that warps the pointer, had moved it), and answer
  `outside_target` where it does not stay for a press or a turn; the Wayland lane moves it there
  again.
- **`flui-driver`**: the X11 lane reads what is under the point again before each button press and
  each click of the wheel, so a window that opened after the move takes neither.
- **`flui-driver`**: a button the lane pressed is released wherever the pointer is, whatever covers
  it and whatever has the keyboard. The desktop lanes refused the release after a press that opened
  a window which took the focus, Windows and macOS under another window too, and Wayland where the
  move before it failed, which left the app with the button down until the run ended.

### Removed

- **`flui-driver`**: `lane::x11::held::HeldButtons::scroll`, for `lane::x11::held::turn_clicks`: the
  lane turns each click itself between its checks. `lane::android::held::MAX_POINTERS`,
  `lane::windows::contacts::Contacts::position` and `lane::macos::pointer::Pointer::position` are
  gone with the positions they were for.

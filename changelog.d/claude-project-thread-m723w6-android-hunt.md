### Fixed

- **Android**: a click of a mouse's Back button goes back once. The system sends a Back key beside the
  button, and FLUI acted on both; a mouse's Back and Forward buttons are now their keys alone.
- **Android**: a locked pointer's motion, clicks and wheel reach the view it was over. The system ends
  the hover as it gives the capture, and they reached nothing. A button held as the lock ends is cancelled.
- **Android**: a touchpad moves a locked pointer; its fingers were delivered as touches in the window.
- **Android**: a gamepad's stick, a rotary encoder and a trackball are no pointer at the window's corner.
- **Android**: the numeric pad's Enter and a remote's OK button are `NamedKey::Enter`, and Print Screen,
  Pause, Help, Clear, Cut, Copy, Paste and the bookmark key are named, so an application's shortcut on one
  fires.
- **Android**: the soft keyboard opens on capitals where the field's `TextCapitalization` asks for them.

### Fixed

- Android, Linux, macOS and iOS: a field that is composing as its window closes keeps the word as text. It kept a
  composition that no input method could end. On Android the same goes for a field that loses the focus.
- Android, Linux and Web: a completion the field accepted before its window closed is carried out.
- Android: a focus change that waited when application code panicked runs before the next one asked for. It ran after
  it, and gave the input method to the wrong field.
- Android: a composition whose commit the field's frame held back no longer writes that field's text over the field
  that has the focus by then (#4354). Neither does a late editor action or a late update of the text.
- Android and Web: a focus change that a field's listener asks for while the focus is moving waits until the first move
  is whole.
- Linux: a word whose field refused, or held back, the request to end its composition is no longer written twice
  (#4355), and what is typed right after it is kept.
- Linux: a field the application clears or rewrites while a word is composed in it no longer gets that word written
  into the new text.
- Wayland, on GNOME and KDE: a word that its field ended no longer comes back with the compositor's next answer. Nor
  does an input method that commits its preedit as it is reset, as a Korean one does, write the word again, in that
  field or in the one that takes the focus.
- Wayland, on KDE: a window that gets the keyboard back no longer shows a word it was composing before, and that word
  is not written into another window that gets it.
- X11: a field that takes the focus while IBus or Fcitx5 is behind still says what it holds, a password included.
- Wayland, on GNOME and KDE: a focused field and the compositor no longer answer each other without end.
- Web: a caret that moves no longer copies the field's whole text.

### Added

- `TextStore`: `read_now` and `edit_now` run a body under a synchronous lock and answer what it returned.
- `Utf16Range::clamped_to` cuts a range at the end of a text.

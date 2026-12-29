### Added
- X11: the clipboard carries markup, pictures, lists of files and any other media type beside its
  text, both ways, and leaves them to the clipboard manager as the application exits.

### Fixed
- X11: pasting text while a program such as `xclip` held a picture waited five seconds and failed;
  it now answers at once that there is no text.
- X11 and Wayland: markup another program offers in UTF-16 is read, not refused as malformed.

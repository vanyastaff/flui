//! The properties of the native hosts' parsers of bytes another process sends, which the fuzz
//! targets under `fuzz/` hold (docs/testing.md, "Fuzzing"). The parsers are the crate's own and
//! a target is an example, which sees only the public API, so each property is reached here;
//! the parser's property test draws its bytes at random and calls the same property. Each
//! function panics where its property fails.

/// Bytes an X server sends the input method client decode as a message of the X Input Method
/// protocol or are refused with a typed error, and read as COMPOUND_TEXT or as no text, without
/// a panic.
#[cfg(x11_host)]
pub fn xim_server_bytes_decode_or_are_refused(bytes: &[u8]) {
    crate::text::linux::x11::server_bytes_decode_or_are_refused(bytes);
}

/// Bytes a selection's owner sends decode in every text form to exactly the length the reader
/// measured before decoding them, the figure it refuses an oversized text by.
#[cfg(any(wayland_host, x11_host))]
pub fn clipboard_owner_bytes_decode_to_their_measured_length(bytes: &[u8]) {
    crate::clipboard::text::owner_bytes_decode_to_their_measured_length(bytes);
}

/// Bytes an X11 or Wayland drag source sends make a payload of exactly the length measured
/// before making it, in every kind a drag's types offer: text, HTML, a URI list and a media
/// type's own bytes.
#[cfg(any(wayland_host, x11_host))]
pub fn drag_source_bytes_make_their_measured_length(bytes: &[u8]) {
    crate::drag::offers::source_bytes_make_their_measured_length(bytes);
}

/// Bytes another process put in a clipboard format an OLE drag carries decode to a payload no
/// larger than those bytes make, or fail with `TransferError::Decode`. The parser is the Windows
/// host's, built on every target with this feature.
pub fn ole_foreign_bytes_decode_within_their_size_or_fail_typed(bytes: &[u8]) {
    crate::drag::windows::foreign_bytes_decode_within_their_size_or_fail_typed(bytes);
}

/// A Wayland compositor's configure states array and capabilities announcement read as the
/// whole values they hold, without a panic.
#[cfg(wayland_host)]
pub fn wayland_arrays_read_as_their_whole_values(raw: &[u8]) {
    crate::window::linux::wayland::configure::compositor_arrays_read_as_their_whole_values(raw);
}

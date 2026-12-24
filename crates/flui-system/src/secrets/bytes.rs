//! A secret in the process's memory.

use std::fmt;
use std::mem::MaybeUninit;
use std::sync::atomic::{Ordering, compiler_fence};

/// A secret's bytes, overwritten in memory when the value drops and never
/// printed.
///
/// What was copied out of it, and what the value was made from before
/// (a `String` that grew, a text field), is the application's to care for.
#[derive(Clone)]
pub struct SecretBytes(Vec<u8>);

impl SecretBytes {
    /// The longest secret the system is asked to keep, in bytes. A larger
    /// thing is a file, which the application encrypts under a key it keeps
    /// here.
    pub const MAX_LEN: usize = 64 * 1024;

    /// The bytes themselves.
    #[must_use]
    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    /// The secret as text, `None` when it is not UTF-8.
    #[must_use]
    pub fn expose_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }
}

impl From<Vec<u8>> for SecretBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl From<String> for SecretBytes {
    fn from(text: String) -> Self {
        Self::from(text.into_bytes())
    }
}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretBytes(..)")
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        overwrite(&mut self.0);
    }
}

/// Empty `bytes` and write zeros over its whole allocation, what a longer
/// value left past the end included.
#[expect(
    unsafe_code,
    reason = "a write the compiler may not drop, though nothing reads the memory again"
)]
fn overwrite(bytes: &mut Vec<u8>) {
    bytes.clear();
    for byte in bytes.spare_capacity_mut() {
        // SAFETY: `byte` is an exclusive reference into the vector's own
        // allocation, and any bytes are valid for a `MaybeUninit<u8>`.
        unsafe { std::ptr::write_volatile(byte, MaybeUninit::new(0)) };
    }
    // The writes stay before the memory is given back.
    compiler_fence(Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::{SecretBytes, overwrite};

    #[test]
    #[expect(unsafe_code, reason = "reads what an emptied vector still holds")]
    fn nothing_of_a_secret_is_left_in_its_memory() {
        let mut bytes = b"a longer value".to_vec();
        bytes.truncate(5);
        let whole = bytes.capacity();
        overwrite(&mut bytes);
        assert_eq!(bytes, b"");
        // SAFETY: `overwrite` initialized the whole allocation.
        unsafe { bytes.set_len(whole) };
        assert_eq!(bytes, vec![0; whole]);
    }

    #[test]
    fn a_secret_is_never_printed() {
        let secret = SecretBytes::from("token".to_owned());
        assert_eq!(format!("{secret:?}"), "SecretBytes(..)");
        assert_eq!(secret.expose_str(), Some("token"));
        assert_eq!(SecretBytes::from(vec![0xff]).expose_str(), None);
    }
}

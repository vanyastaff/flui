//! The user's secrets on Android: files in the application's folder that no
//! backup takes (`getNoBackupFilesDir`), sealed with AES-GCM by a key of the
//! Android Keystore, which never leaves it.
//!
//! The key is made with the first secret and is gone with the application's
//! data, or after a restore on another device: what it sealed is then
//! `Unreadable`, never silently deleted.
//!
//! A sealed secret is one byte of format, the 12 bytes the Keystore drew for
//! this one sealing, and the ciphertext with its tag. The tag covers the
//! secret's name too, so a file put in another's place does not open.

use crate::secrets::SecretError;

/// The sealed form written here.
const FORMAT: u8 = 1;
/// The initialisation vector of AES-GCM in the Android Keystore.
const VECTOR_LEN: usize = 12;
/// The authentication tag, in bits.
pub(super) const TAG_BITS: usize = 128;

/// The bytes of a sealed secret's file.
pub(super) fn joined(vector: &[u8], ciphertext: &[u8]) -> Option<Vec<u8>> {
    (vector.len() == VECTOR_LEN).then(|| [&[FORMAT], vector, ciphertext].concat())
}

/// The vector and the ciphertext of a sealed secret's file.
///
/// # Errors
///
/// [`SecretError::Unreadable`] for bytes [`joined`] did not make.
pub(super) fn parted(sealed: &[u8]) -> Result<(&[u8], &[u8]), SecretError> {
    match sealed {
        [FORMAT, rest @ ..] if rest.len() >= VECTOR_LEN + TAG_BITS / 8 => {
            Ok(rest.split_at(VECTOR_LEN))
        }
        _ => Err(SecretError::Unreadable),
    }
}

#[cfg(test)]
mod tests {
    use super::{TAG_BITS, VECTOR_LEN, joined, parted};
    use crate::secrets::SecretError;

    #[test]
    fn a_sealed_file_is_taken_apart_as_it_was_put_together() {
        let vector = [3; VECTOR_LEN];
        let ciphertext = [7; TAG_BITS / 8];
        let sealed = joined(&vector, &ciphertext).expect("a vector of its length");
        assert_eq!(parted(&sealed), Ok((&vector[..], &ciphertext[..])));
        assert_eq!(joined(&vector[1..], &ciphertext), None);

        let mut newer = sealed.clone();
        newer[0] = 2;
        for damaged in [&newer[..], &sealed[..sealed.len() - 1], &[]] {
            assert_eq!(parted(damaged), Err(SecretError::Unreadable));
        }
    }
}

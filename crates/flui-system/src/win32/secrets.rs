//! The user's secrets under Windows' data protection (`CryptProtectData`):
//! each a file in the application's own local folder, which only this user on
//! this machine opens.
//!
//! The Credential Manager is not used: it holds 2560 bytes a secret, which a
//! token with claims outgrows.

use std::path::PathBuf;

use flui_platform::{AppDataDir, SystemFailure};
use windows::Win32::Foundation::{
    ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER, HLOCAL, LocalFree, NTE_BAD_DATA, NTE_BAD_KEY_STATE,
};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::Win32::UI::Shell::FOLDERID_LocalAppData;
use windows::core::w;

use super::user_dirs::known_folder;
use super::{failure, os_code};
use crate::secrets::sealed::{Seal, SealedFiles};
use crate::secrets::{SecretBytes, SecretError, SecretName};

/// The secrets of `app`, in its folder beside its other local data. Asks the
/// system for the folder: off the owner thread only.
pub(super) fn store(app: &AppDataDir) -> SealedFiles<DataProtection> {
    SealedFiles::new(
        folder(known_folder(FOLDERID_LocalAppData), app),
        DataProtection {
            app: app.as_str().to_owned(),
        },
    )
}

fn folder(local: Result<PathBuf, i32>, app: &AppDataDir) -> Result<PathBuf, SecretError> {
    let local = local.map_err(|code| SecretError::Failed(SystemFailure::Os(code)))?;
    Ok(local.join(app.as_str()).join("secrets"))
}

/// The key Windows derives from the user's credentials.
pub(super) struct DataProtection {
    app: String,
}

impl DataProtection {
    /// What a sealed secret is bound to beside the user's key: the application
    /// and the secret's name, so that a file put in another's place does not
    /// open.
    fn purpose(&self, name: &SecretName) -> Vec<u8> {
        format!("dev.flui.secret\0{}\0{}", self.app, name.as_str()).into_bytes()
    }
}

/// Bytes a call wrote and left to its caller, freed as this drops.
struct CalleeBuffer(CRYPT_INTEGER_BLOB);

impl CalleeBuffer {
    fn bytes(&self) -> &[u8] {
        if self.0.pbData.is_null() {
            return &[];
        }
        // SAFETY: the call that succeeded wrote `cbData` bytes at `pbData`,
        // which stay until `drop` frees them.
        unsafe { std::slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) }
    }
}

impl Drop for CalleeBuffer {
    fn drop(&mut self) {
        if self.0.pbData.is_null() {
            return;
        }
        for index in 0..self.0.cbData as usize {
            // SAFETY: `pbData` holds `cbData` bytes that are this value's
            // alone; none is read again.
            unsafe { self.0.pbData.add(index).write_volatile(0) };
        }
        // SAFETY: the memory is the call's `LocalAlloc`, the caller's to free
        // once.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0.pbData.cast()))) };
    }
}

/// `bytes` as a call reads them.
fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).expect("BUG: a secret's length is bounded"),
        pbData: bytes.as_ptr().cast_mut(),
    }
}

/// Whether the code says that the bytes are not this user's to open, or are
/// damaged, rather than that the service failed now. Windows calls bytes without
/// the head of a seal, or none, an invalid parameter; the other parameters are
/// the same in each call.
fn unreadable(code: i32) -> bool {
    [
        os_code(ERROR_INVALID_DATA.to_hresult()),
        os_code(ERROR_INVALID_PARAMETER.to_hresult()),
        NTE_BAD_DATA.0,
        NTE_BAD_KEY_STATE.0,
    ]
    .contains(&code)
}

impl Seal for DataProtection {
    fn seal(&self, name: &SecretName, secret: &SecretBytes) -> Result<Vec<u8>, SecretError> {
        let purpose = self.purpose(name);
        let (plain, purpose) = (blob(secret.expose()), blob(&purpose));
        let mut sealed = CalleeBuffer(CRYPT_INTEGER_BLOB::default());
        // SAFETY: the blobs name slices that outlive the call, which only
        // reads them; the description is a literal; `sealed` takes the memory
        // the call allocates.
        unsafe {
            CryptProtectData(
                &raw const plain,
                w!("FLUI secret"),
                Some(&raw const purpose),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut sealed.0,
            )
        }
        .map_err(|error| SecretError::Failed(failure(&error)))?;
        Ok(sealed.bytes().to_vec())
    }

    fn open(&self, name: &SecretName, sealed: &[u8]) -> Result<SecretBytes, SecretError> {
        let purpose = self.purpose(name);
        let (closed, purpose) = (blob(sealed), blob(&purpose));
        let mut opened = CalleeBuffer(CRYPT_INTEGER_BLOB::default());
        // SAFETY: as in `seal`; no description is asked for.
        unsafe {
            CryptUnprotectData(
                &raw const closed,
                None,
                Some(&raw const purpose),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &raw mut opened.0,
            )
        }
        .map_err(|error| {
            if unreadable(os_code(error.code())) {
                SecretError::Unreadable
            } else {
                SecretError::Failed(failure(&error))
            }
        })?;
        Ok(opened.bytes().to_vec().into())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flui_platform::{AppDataDir, SystemFailure};

    use super::{DataProtection, folder};
    use crate::secrets::sealed::Seal as _;
    use crate::secrets::{SecretBytes, SecretError, SecretName};

    const SESSION: SecretName = SecretName::from_static("session");

    fn key(app: &str) -> DataProtection {
        DataProtection {
            app: app.to_owned(),
        }
    }

    /// The user's key opens what it sealed for the same application under the
    /// same name, and nothing else.
    #[test]
    fn a_sealed_secret_opens_for_its_application_and_its_name() {
        let notes = key("com.example.notes");
        for secret in [Vec::new(), b"token".to_vec(), vec![7; SecretBytes::MAX_LEN]] {
            let sealed = notes
                .seal(&SESSION, &secret.clone().into())
                .expect("sealed");
            let opened = notes.open(&SESSION, &sealed).expect("opened");
            assert_eq!(opened.expose(), secret);
        }

        let mut sealed = notes
            .seal(&SESSION, &b"token".to_vec().into())
            .expect("sealed");
        assert!(!sealed.windows(5).any(|bytes| bytes == b"token"));
        let refused = |opened: Result<SecretBytes, SecretError>| {
            assert!(matches!(opened, Err(SecretError::Unreadable)), "{opened:?}");
        };
        refused(notes.open(&SecretName::from_static("other"), &sealed));
        refused(key("com.example.other").open(&SESSION, &sealed));
        refused(notes.open(&SESSION, b""));
        refused(notes.open(&SESSION, b"no seal"));
        *sealed.last_mut().expect("bytes") ^= 1;
        refused(notes.open(&SESSION, &sealed));
    }

    #[test]
    fn the_secrets_lie_in_the_applications_local_folder() {
        let app = AppDataDir::try_new("com.example.notes").expect("a folder's name");
        assert_eq!(
            folder(Ok(PathBuf::from(r"C:\Users\a\AppData\Local")), &app),
            Ok(PathBuf::from(
                r"C:\Users\a\AppData\Local\com.example.notes\secrets"
            ))
        );
        assert_eq!(
            folder(Err(5), &app),
            Err(SecretError::Failed(SystemFailure::Os(5)))
        );
    }
}

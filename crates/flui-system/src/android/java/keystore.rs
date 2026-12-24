//! The application's key in the Android Keystore, and what it seals.

use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::Arc;

use flui_platform::SystemFailure;
use flui_platform::capability::Activity;
use jni::objects::{JByteArray, JCharArray, JObject};
use jni::{Env, jni_str};

use super::super::UNNAMED_FAILURE;
use super::super::documents::MAX_NAME_UNITS;
use super::super::secrets::{TAG_BITS, joined, parted};
use super::{Java, bounded_string, in_frame, is_a, string_array, thrown};
use crate::android_sdk::android::content::Context;
use crate::android_sdk::android::security::keystore::KeyGenParameterSpecBuilder;
use crate::android_sdk::java::security::KeyStore;
use crate::android_sdk::javax::crypto::spec::GCMParameterSpec;
use crate::android_sdk::javax::crypto::{Cipher, KeyGenerator};
use crate::secrets::sealed::{Seal, failed};
use crate::secrets::{SecretBytes, SecretError, SecretName};

/// The Keystore's name as a provider of keys.
const PROVIDER: &str = "AndroidKeyStore";
/// The key's name; the Keystore keeps each application's names apart.
const ALIAS: &str = "dev.flui.secret";
const TRANSFORMATION: &str = "AES/GCM/NoPadding";
const KEY_BITS: i32 = 256;
/// `KeyProperties.PURPOSE_ENCRYPT` and `PURPOSE_DECRYPT`.
const PURPOSES: i32 = 1 | 2;
/// `Cipher.ENCRYPT_MODE`.
const ENCRYPT: i32 = 1;
/// `Cipher.DECRYPT_MODE`.
const DECRYPT: i32 = 2;
/// The local references one sealing or opening makes, with room to spare.
const LOCALS: usize = 32;

/// The key named [`ALIAS`], `null` where none was made.
fn key<'local>(env: &mut Env<'local>) -> jni::errors::Result<JObject<'local>> {
    let provider = env.new_string(PROVIDER)?;
    let keys = KeyStore::get_instance(env, &provider)?;
    keys.load(env, JObject::null())?;
    let alias = env.new_string(ALIAS)?;
    keys.get_key(env, &alias, JCharArray::null())
}

/// Make the key named [`ALIAS`].
fn make_key(env: &mut Env<'_>) -> jni::errors::Result<()> {
    let alias = env.new_string(ALIAS)?;
    let modes = string_array(env, &["GCM"])?;
    let paddings = string_array(env, &["NoPadding"])?;
    let description = KeyGenParameterSpecBuilder::new(env, &alias, PURPOSES)?;
    description.set_key_size(env, KEY_BITS)?;
    description.set_block_modes(env, &modes)?;
    description.set_encryption_paddings(env, &paddings)?;
    let description = description.build(env)?;
    let algorithm = env.new_string("AES")?;
    let provider = env.new_string(PROVIDER)?;
    let generator = KeyGenerator::get_instance(env, &algorithm, &provider)?;
    generator.init(env, &description)?;
    generator.generate_key(env).map(drop)
}

/// What the exception a failed call left says of the secret or its key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The Keystore took the key for good.
    KeyDead,
    /// The key does not open the bytes.
    NotSealedByIt,
    /// The service failed; it may answer another time.
    Service,
}

/// Take the exception the failed call left, and say what it means.
///
/// `UnrecoverableKeyException` is two answers: with a cause it carries a
/// failure of the Keystore's service, without one a key that was invalidated
/// (`AndroidKeyStoreProvider`, `AndroidKeyStoreSpi.engineGetKey`).
fn fault(env: &mut Env<'_>, error: &jni::errors::Error) -> Fault {
    let exception = matches!(error, jni::errors::Error::JavaException)
        .then(|| thrown(env))
        .flatten();
    let Some(exception) = exception else {
        return Fault::Service;
    };
    // `AEADBadTagException` is a `BadPaddingException`.
    if is_a(
        env,
        &exception,
        jni_str!("javax/crypto/BadPaddingException"),
    ) {
        return Fault::NotSealedByIt;
    }
    let invalidated = is_a(
        env,
        &exception,
        jni_str!("android/security/keystore/KeyPermanentlyInvalidatedException"),
    );
    let unrecoverable = is_a(
        env,
        &exception,
        jni_str!("java/security/UnrecoverableKeyException"),
    );
    let without_cause = exception.get_cause(env).is_ok_and(|cause| cause.is_null());
    env.exception_clear();
    if invalidated || (unrecoverable && without_cause) {
        Fault::KeyDead
    } else {
        Fault::Service
    }
}

/// The application's key in the Android Keystore.
pub(super) struct KeystoreSeal {
    pub(super) java: Arc<Java>,
    /// Where [`Self::first_key`] holds other UI runtimes and processes off.
    pub(super) folder: Result<PathBuf, SecretError>,
}

impl KeystoreSeal {
    /// `call` in a frame of its own, its failure as a secret's request
    /// answers it.
    fn run<R>(
        &self,
        call: impl FnOnce(&mut Env<'_>) -> jni::errors::Result<Result<R, SecretError>>,
    ) -> Result<R, SecretError> {
        self.java
            .attached(|env| {
                env.with_local_frame(LOCALS, |env| {
                    Ok::<_, jni::errors::Error>(match call(env) {
                        Ok(answer) => answer,
                        Err(error) => Err(match fault(env, &error) {
                            Fault::KeyDead | Fault::NotSealedByIt => SecretError::Unreadable,
                            Fault::Service => SecretError::Failed(UNNAMED_FAILURE),
                        }),
                    })
                })
            })
            .unwrap_or(Err(SecretError::Failed(UNNAMED_FAILURE)))
    }

    /// The right to make the key, held until the file closes.
    fn first_key(&self) -> Result<File, SecretError> {
        let folder = self.folder.as_deref().map_err(|error| *error)?;
        fs::create_dir_all(folder)
            .and_then(|()| File::create(folder.join("key.lock")))
            .and_then(|file| file.lock().map(|()| file))
            .map_err(|error| failed(&error))
    }

    /// `secret` sealed with the key there is; [`SecretError::Unreadable`]
    /// where there is none or the Keystore took it for good.
    fn sealed(&self, name: &SecretName, secret: &SecretBytes) -> Result<Vec<u8>, SecretError> {
        self.run(|env| {
            let key = key(env)?;
            if key.is_null() {
                return Ok(Err(SecretError::Unreadable));
            }
            let transformation = env.new_string(TRANSFORMATION)?;
            let cipher = Cipher::get_instance(env, &transformation)?;
            // Without parameters the Keystore draws the vector itself.
            cipher.init(env, ENCRYPT, &key)?;
            let associated = env.byte_array_from_slice(name.as_str().as_bytes())?;
            cipher.update_aad(env, &associated)?;
            let plain = env.byte_array_from_slice(secret.expose())?;
            let ciphertext = cipher.do_final(env, &plain)?;
            let vector = cipher.get_iv(env)?;
            let vector = env.convert_byte_array(&vector)?;
            let ciphertext = env.convert_byte_array(&ciphertext)?;
            Ok(joined(&vector, &ciphertext)
                .ok_or(SecretError::Failed(SystemFailure::MalformedAnswer)))
        })
    }
}

impl Seal for KeystoreSeal {
    fn seal(&self, name: &SecretName, secret: &SecretBytes) -> Result<Vec<u8>, SecretError> {
        let no_key = Err(SecretError::Unreadable);
        let sealed = self.sealed(name, secret);
        if sealed != no_key {
            return sealed;
        }
        // A second key under the same name would replace the first, and with
        // it what was sealed meanwhile: whoever comes later finds the key.
        let _alone = self.first_key()?;
        let sealed = self.sealed(name, secret);
        if sealed != no_key {
            return sealed;
        }
        self.run(|env| make_key(env).map(Ok))?;
        self.sealed(name, secret).map_err(|error| match error {
            SecretError::Unreadable => SecretError::Failed(UNNAMED_FAILURE),
            other => other,
        })
    }

    fn open(&self, name: &SecretName, sealed: &[u8]) -> Result<SecretBytes, SecretError> {
        let (vector, ciphertext) = parted(sealed)?;
        self.run(|env| {
            let key = key(env)?;
            if key.is_null() {
                return Ok(Err(SecretError::Unreadable));
            }
            let transformation = env.new_string(TRANSFORMATION)?;
            let cipher = Cipher::get_instance(env, &transformation)?;
            let vector = env.byte_array_from_slice(vector)?;
            let parameters = GCMParameterSpec::new(env, TAG_BITS as i32, &vector)?;
            cipher.init3(env, DECRYPT, &key, &parameters)?;
            let associated = env.byte_array_from_slice(name.as_str().as_bytes())?;
            cipher.update_aad(env, &associated)?;
            let ciphertext = env.byte_array_from_slice(ciphertext)?;
            let plain: JByteArray<'_> = cipher.do_final(env, &ciphertext)?;
            Ok(Ok(env.convert_byte_array(&plain)?.into()))
        })
    }
}

/// The folder of the application's secrets, among the files no backup takes.
pub(super) fn folder(activity: &Activity) -> Result<PathBuf, SecretError> {
    let path = activity
        .with_java(|frame| {
            in_frame(frame, |env, activity: &JObject<'_>| {
                let folder = env
                    .as_cast::<Context<'_>>(activity)?
                    .get_no_backup_files_dir(env)?;
                if folder.is_null() {
                    return Ok(None);
                }
                let path = folder.get_absolute_path(env)?;
                bounded_string(env, path, MAX_NAME_UNITS)
            })
        })
        .and_then(Result::ok)
        .flatten()
        .ok_or(SecretError::Failed(UNNAMED_FAILURE))?;
    Ok(PathBuf::from(path).join("secrets"))
}

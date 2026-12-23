//! The API key App Store Connect knows the caller by, and the short-lived
//! token each request carries in its name.

use std::fmt;
use std::io::Read as _;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use data_encoding::BASE64URL_NOPAD;
use rustls::pki_types::{PrivatePkcs8KeyDer, pem::PemObject as _};
use serde::{Deserialize, Serialize};

use super::{Error, Settings};

/// The most bytes a key file may take; Apple's is under 300.
const MAX_KEY_BYTES: u64 = 16 * 1024;

/// How long a token stands. App Store Connect refuses one that asks for more
/// than twenty minutes; each request gets its own, so a clock some minutes off
/// Apple's still falls inside.
const TOKEN_LIFE: Duration = Duration::from_mins(10);

/// The service a token is addressed to.
const AUDIENCE: &str = "appstoreconnect-v1";

/// An API key's identifier: ten capital letters and digits (`2X9R4HXF34`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct KeyId(String);

/// The account an API key was issued for: a UUID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct IssuerId(String);

/// A value of `[app_store]` of the wrong form.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ValueError {
    #[error(
        "[app_store] key_id `{0}` is not a key's identifier: ten capital letters and digits, as in \
         the key file's name"
    )]
    KeyId(String),
    #[error("[app_store] issuer `{0}` is not an issuer's identifier: a UUID")]
    Issuer(String),
}

impl KeyId {
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for KeyId {
    type Error = ValueError;

    fn try_from(id: String) -> Result<Self, ValueError> {
        let formed = id.len() == 10
            && id
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
        if formed {
            Ok(Self(id))
        } else {
            Err(ValueError::KeyId(id))
        }
    }
}

impl From<KeyId> for String {
    fn from(id: KeyId) -> Self {
        id.0
    }
}

impl IssuerId {
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for IssuerId {
    type Error = ValueError;

    fn try_from(id: String) -> Result<Self, ValueError> {
        let groups: Vec<&str> = id.split('-').collect();
        let formed = groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
            && groups
                .iter()
                .all(|group| group.bytes().all(|byte| byte.is_ascii_hexdigit()));
        if formed {
            Ok(Self(id))
        } else {
            Err(ValueError::Issuer(id))
        }
    }
}

impl From<IssuerId> for String {
    fn from(id: IssuerId) -> Self {
        id.0
    }
}

/// The key `[app_store]` names, read and ready to sign.
pub(crate) struct ApiKey {
    pair: EcdsaKeyPair,
    settings: Settings,
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ApiKey")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

impl ApiKey {
    /// The key `settings` of the `flui.toml` in `project_dir` names.
    ///
    /// # Errors
    ///
    /// [`Error::Key`] for a file that is missing, larger than a key, or holds
    /// no P-256 private key in Apple's form.
    pub(crate) fn read(settings: &Settings, project_dir: &Path) -> Result<Self, Error> {
        let path = project_dir.join(&settings.key);
        let refuse = |reason: String| Error::Key {
            path: path.clone(),
            reason,
        };
        let mut pem = Vec::new();
        std::fs::File::open(&path)
            .and_then(|file| file.take(MAX_KEY_BYTES + 1).read_to_end(&mut pem))
            .map_err(|error| refuse(error.to_string()))?;
        if pem.len() as u64 > MAX_KEY_BYTES {
            return Err(refuse("it is larger than any key file".to_owned()));
        }
        let pair = PrivatePkcs8KeyDer::from_pem_slice(&pem)
            .ok()
            .and_then(|der| {
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der.secret_pkcs8_der())
                    .ok()
            })
            .ok_or_else(|| {
                refuse(
                    "it holds no App Store Connect API key: name the AuthKey_*.p8 file Apple gave"
                        .to_owned(),
                )
            })?;
        Ok(Self {
            pair,
            settings: settings.clone(),
        })
    }

    /// A token that stands from `now` for [`TOKEN_LIFE`]: a JSON Web Token
    /// signed with ES256, as Apple's "Generating Tokens for API Requests" asks.
    #[must_use]
    pub(crate) fn token(&self, now: SystemTime) -> String {
        let issued = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let header = serde_json::json!({
            "alg": "ES256",
            "kid": self.settings.key_id.as_str(),
            "typ": "JWT",
        });
        let mut claims = serde_json::json!({
            "iat": issued,
            "exp": issued + TOKEN_LIFE.as_secs(),
            "aud": AUDIENCE,
        });
        // An individual key speaks for its user and names no issuer.
        match &self.settings.issuer {
            Some(issuer) => claims["iss"] = issuer.as_str().into(),
            None => claims["sub"] = "user".into(),
        }
        let encoded =
            |value: &serde_json::Value| BASE64URL_NOPAD.encode(value.to_string().as_bytes());
        let mut token = format!("{}.{}", encoded(&header), encoded(&claims));
        let signature = self
            .pair
            .sign(&SystemRandom::new(), token.as_bytes())
            .expect("BUG: a P-256 key that was read signs any message");
        token.push('.');
        token.push_str(&BASE64URL_NOPAD.encode(signature.as_ref()));
        token
    }
}

/// A key made for the test and its file in `dir`, with the settings naming it.
#[cfg(test)]
pub(crate) fn sample(dir: &Path, issuer: Option<&str>) -> (Settings, EcdsaKeyPair) {
    let pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
            .expect("a key");
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
        data_encoding::BASE64.encode(pkcs8.as_ref())
    );
    std::fs::write(dir.join("AuthKey_2X9R4HXF34.p8"), pem).expect("the key file");
    let settings = Settings {
        key: "AuthKey_2X9R4HXF34.p8".into(),
        key_id: KeyId::try_from("2X9R4HXF34".to_owned()).expect("a key id"),
        issuer: issuer.map(|id| IssuerId::try_from(id.to_owned()).expect("an issuer")),
    };
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref())
        .expect("the key made");
    (settings, pair)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, KeyPair as _, UnparsedPublicKey};

    const ISSUER: &str = "57246542-96fe-1a63-e053-0824d011072a";

    /// Every part of a token is what Apple's service reads: the key named in
    /// the header, a life under twenty minutes, the issuer of a team's key or
    /// the user of an individual one, and a signature the public key verifies.
    #[test]
    fn a_token_is_signed_by_the_key_and_names_whose_it_is() {
        let dir = tempfile::tempdir().expect("temp dir");
        let now = UNIX_EPOCH + Duration::from_hours(500_000);
        for (issuer, claim, value) in [(Some(ISSUER), "iss", ISSUER), (None, "sub", "user")] {
            let (settings, pair) = sample(dir.path(), issuer);
            let token = ApiKey::read(&settings, dir.path())
                .expect("the key")
                .token(now);
            let (signed, signature) = token.rsplit_once('.').expect("a signature");
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, pair.public_key().as_ref())
                .verify(
                    signed.as_bytes(),
                    &BASE64URL_NOPAD
                        .decode(signature.as_bytes())
                        .expect("base64url"),
                )
                .expect("signed by the key");
            let parts: Vec<serde_json::Value> = signed
                .split('.')
                .map(|part| {
                    let json = BASE64URL_NOPAD.decode(part.as_bytes()).expect("base64url");
                    serde_json::from_slice(&json).expect("JSON")
                })
                .collect();
            assert_eq!(
                parts[0],
                serde_json::json!({ "alg": "ES256", "kid": "2X9R4HXF34", "typ": "JWT" })
            );
            assert_eq!(
                parts[1],
                serde_json::json!({
                    "iat": 1_800_000_000_u64,
                    "exp": 1_800_000_600_u64,
                    "aud": "appstoreconnect-v1",
                    claim: value,
                })
            );
        }
    }

    /// A key file that cannot sign is refused by its path before anything is
    /// sent, and never by quoting what it holds.
    #[test]
    fn a_file_that_holds_no_key_is_refused_by_its_path() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (settings, _) = sample(dir.path(), None);
        let path = dir.path().join(&settings.key);
        let whole = std::fs::read(&path).expect("the key file");
        for held in [
            Some(b"a secret of another kind".to_vec()),
            Some(whole[..80].to_vec()),
            Some([whole, vec![b'\n'; 17 * 1024]].concat()),
            None,
        ] {
            match &held {
                Some(bytes) => std::fs::write(&path, bytes).expect("written"),
                None => std::fs::remove_file(&path).expect("removed"),
            }
            let refused = ApiKey::read(&settings, dir.path())
                .expect_err("no key")
                .to_string();
            assert!(refused.contains("[app_store] key"), "{refused}");
            assert!(refused.contains("AuthKey_2X9R4HXF34.p8"), "{refused}");
            assert!(!refused.contains("a secret"), "{refused}");
        }
    }

    /// The identifiers go into a token and onto a tool's command line, so only
    /// Apple's forms are taken.
    #[test]
    fn an_identifier_of_another_form_is_refused() {
        for id in ["2X9R4HXF3", "2X9R4HXF344", "2x9r4hxf34", "--key-id12", ""] {
            assert!(KeyId::try_from(id.to_owned()).is_err(), "{id}");
        }
        for id in [
            "57246542-96fe-1a63-e053-0824d011072",
            "5724654296fe1a63e0530824d011072a",
            "g7246542-96fe-1a63-e053-0824d011072a",
            "",
        ] {
            assert!(IssuerId::try_from(id.to_owned()).is_err(), "{id}");
        }
    }
}

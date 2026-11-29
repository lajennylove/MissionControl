//! Encryption of the secrets the site stores in its database, such as the mail connections'
//! refresh tokens (MC-T49, round 4). As Laravel encrypts with the application key, the key here is
//! derived from `IGNITE_SECRET_KEY` (the site's `.env` secret, never printed) with HKDF-SHA256, and
//! the value is sealed with AES-256-GCM. A stored value is `enc:v1:` followed by base64 of the
//! 12-byte nonce and the ciphertext with its tag; the plaintext never reaches the database.

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, Salt};
use ring::rand::{SecureRandom, SystemRandom};

/// The prefix of a stored, encrypted value.
pub const PREFIX: &str = "enc:v1:";
/// The label that binds the key to this use.
const INFO: &[u8] = b"mission-control secrets v1";
/// The salt of the derivation (fixed: the secret carries the entropy).
const SALT: &[u8] = b"mission-control-secrets";

/// Why a value could not be sealed or opened. Never holds the key or the plaintext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// The key is empty.
    NoKey,
    /// The stored value is not one this module wrote.
    NotSealed,
    /// The value did not open: the key is wrong or the value was changed.
    WrongKey,
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoKey => f.write_str("the site secret (IGNITE_SECRET_KEY) is not set"),
            Self::NotSealed => f.write_str("the stored value is not encrypted"),
            Self::WrongKey => f.write_str("the stored value does not open with the site secret"),
        }
    }
}

fn key(secret: &str) -> Result<LessSafeKey, SecretError> {
    if secret.is_empty() {
        return Err(SecretError::NoKey);
    }
    struct Len32;
    impl ring::hkdf::KeyType for Len32 {
        fn len(&self) -> usize {
            32
        }
    }
    let salt = Salt::new(HKDF_SHA256, SALT);
    let prk = salt.extract(secret.as_bytes());
    let okm = prk.expand(&[INFO], Len32).map_err(|_| SecretError::NoKey)?;
    let mut bytes = [0u8; 32];
    okm.fill(&mut bytes).map_err(|_| SecretError::NoKey)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| SecretError::NoKey)?;
    Ok(LessSafeKey::new(unbound))
}

/// Seals `plaintext` with the key derived from `secret`.
///
/// # Errors
///
/// The secret is empty, or the system's random source failed.
pub fn seal(secret: &str, plaintext: &str) -> Result<String, SecretError> {
    let key = key(secret)?;
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| SecretError::NoKey)?;
    let mut in_out = plaintext.as_bytes().to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::empty(),
        &mut in_out,
    )
    .map_err(|_| SecretError::NoKey)?;
    let mut sealed = nonce.to_vec();
    sealed.extend_from_slice(&in_out);
    Ok(format!("{PREFIX}{}", crate::api_base64::encode(&sealed)))
}

/// Opens a value [`seal`] wrote.
///
/// # Errors
///
/// The value is not sealed, the secret is empty, or it does not open with `secret`.
pub fn open(secret: &str, stored: &str) -> Result<String, SecretError> {
    let body = stored.strip_prefix(PREFIX).ok_or(SecretError::NotSealed)?;
    let mut bytes = crate::api_base64::decode(body).ok_or(SecretError::NotSealed)?;
    if bytes.len() < NONCE_LEN {
        return Err(SecretError::NotSealed);
    }
    let key = key(secret)?;
    let nonce_bytes: [u8; NONCE_LEN] = bytes[..NONCE_LEN]
        .try_into()
        .map_err(|_| SecretError::NotSealed)?;
    let opened = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::empty(),
            &mut bytes[NONCE_LEN..],
        )
        .map_err(|_| SecretError::WrongKey)?;
    String::from_utf8(opened.to_vec()).map_err(|_| SecretError::WrongKey)
}

/// The text of a stored setting: a sealed value is opened with `secret`, a plain value is returned
/// as it is. Used by the plugins' `config-get` and the SMTP password (MC-T49, round 6).
///
/// # Errors
///
/// A sealed value does not open with `secret` (the key changed), or the secret is empty.
pub fn reveal(stored: &str, secret: &str) -> Result<String, SecretError> {
    if stored.starts_with(PREFIX) {
        open(secret, stored)
    } else {
        Ok(stored.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "site-secret-for-tests-49-0123456789";

    #[test]
    fn a_token_round_trips_and_is_not_stored_in_clear() {
        let token = "1//0gRT-refresh-token-49";
        let sealed = seal(KEY, token).unwrap();
        assert!(sealed.starts_with(PREFIX));
        assert!(
            !sealed.contains(token),
            "the stored value holds no clear token"
        );
        assert_eq!(open(KEY, &sealed).unwrap(), token);
    }

    #[test]
    fn a_wrong_key_does_not_open_the_value() {
        let sealed = seal(KEY, "token-49").unwrap();
        assert_eq!(
            open("another-secret-49", &sealed),
            Err(SecretError::WrongKey)
        );
    }

    #[test]
    fn a_changed_value_does_not_open_and_a_plain_value_is_not_sealed() {
        let sealed = seal(KEY, "token-49").unwrap();
        let mut tampered = sealed.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'A' { 'B' } else { 'A' });
        assert!(open(KEY, &tampered).is_err());
        assert_eq!(open(KEY, "plain-token"), Err(SecretError::NotSealed));
    }

    #[test]
    fn reveal_opens_a_sealed_value_and_passes_a_plain_one() {
        let sealed = seal(KEY, "api-key-4444").unwrap();
        assert_eq!(reveal(&sealed, KEY).unwrap(), "api-key-4444");
        assert_eq!(reveal("plain", KEY).unwrap(), "plain");
        assert_eq!(reveal(&sealed, "other-key"), Err(SecretError::WrongKey));
    }

    #[test]
    fn an_empty_secret_is_refused() {
        assert_eq!(seal("", "x"), Err(SecretError::NoKey));
    }

    #[test]
    fn each_seal_uses_a_new_nonce() {
        assert_ne!(seal(KEY, "same").unwrap(), seal(KEY, "same").unwrap());
    }
}

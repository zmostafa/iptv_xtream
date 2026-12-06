//! Encrypted backups of what the user set up (account, addons, favourites, watch history, licence),
//! to move to a new device or restore after reinstalling. The catalogue isn't included: it is
//! downloaded again from the provider.
//!
//! File layout: `XTRB` | version (1 byte) | salt (16) | nonce (24) | ciphertext. The key comes from
//! the passphrase through Argon2id; the data is sealed with XChaCha20-Poly1305, with the header as
//! associated data, so any change to the file is detected.

use crate::db::Database;
use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::Zeroizing;

const MAGIC: &[u8; 4] = b"XTRB";
const VERSION: u8 = 1;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = MAGIC.len() + 1 + SALT_LEN + NONCE_LEN;
pub const MIN_PASSPHRASE: usize = 8;

/// Database keys (prefixes) that hold the user's own data.
const USER_KEYS: &[&str] = &[
    "api_url",
    "username",
    "password",
    "stremio_addons",
    "favorite_",
    "watched_",
    "recently_watched_",
    "use_external_player",
    super::LICENSE_KEY,
];

#[derive(Debug, PartialEq, Eq)]
pub enum BackupError {
    WeakPassphrase,
    NotABackup,
    NewerVersion,
    WrongPassphraseOrDamaged,
    Crypto,
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackupError::WeakPassphrase => write!(f, "Use a passphrase of at least {MIN_PASSPHRASE} characters."),
            BackupError::NotABackup => f.write_str("This file is not an Xtream backup."),
            BackupError::NewerVersion => f.write_str("This backup was made by a newer version of the app."),
            BackupError::WrongPassphraseOrDamaged => f.write_str("Wrong passphrase, or the backup file is damaged."),
            BackupError::Crypto => f.write_str("Encryption failed."),
        }
    }
}

impl std::error::Error for BackupError {}

#[derive(Serialize, Deserialize)]
struct Contents {
    created: u64,
    app_version: String,
    /// Raw database values, base64.
    entries: Vec<(String, String)>,
}

/// Encrypts the user's data with `passphrase`.
pub fn export(db: &Database, passphrase: &str, now: u64) -> Result<Vec<u8>, BackupError> {
    let mut entries: Vec<(String, String)> = db
        .export_entries(USER_KEYS)
        .into_iter()
        .map(|(key, value)| (key, STANDARD.encode(value)))
        .collect();
    // The password is in the keychain, not the database; the backup still needs it.
    let password = Zeroizing::new(db.credentials().password);
    if !password.is_empty() && !entries.iter().any(|(key, _)| key == "password") {
        let value = Zeroizing::new(serde_json::to_vec(&*password).map_err(|_| BackupError::Crypto)?);
        entries.push(("password".into(), STANDARD.encode(&*value)));
    }
    let contents = Contents {
        created: now,
        app_version: env!("CARGO_PKG_VERSION").into(),
        entries,
    };
    let plain = Zeroizing::new(serde_json::to_vec(&contents).map_err(|_| BackupError::Crypto)?);
    seal(&plain, passphrase)
}

/// Decrypts `file` and writes its entries back. Returns how many entries were restored.
pub fn import(db: &Database, file: &[u8], passphrase: &str) -> Result<usize, BackupError> {
    let plain = open(file, passphrase)?;
    let contents: Contents = serde_json::from_slice(&plain).map_err(|_| BackupError::WrongPassphraseOrDamaged)?;
    let entries: Vec<(String, Vec<u8>)> = contents
        .entries
        .into_iter()
        .filter(|(key, _)| USER_KEYS.iter().any(|allowed| key.starts_with(allowed)))
        .filter_map(|(key, value)| Some((key, STANDARD.decode(value).ok()?)))
        .collect();
    db.import_entries(&entries);
    Ok(entries.len())
}

fn derive_key(passphrase: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, BackupError> {
    // OWASP's Argon2id baseline: 19 MiB, 2 passes. Slow enough to make guessing expensive, quick
    // enough (a fraction of a second) on a phone.
    let params = Params::new(19 * 1024, 2, 1, Some(32)).map_err(|_| BackupError::Crypto)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|_| BackupError::Crypto)?;
    Ok(key)
}

fn seal(plain: &[u8], passphrase: &str) -> Result<Vec<u8>, BackupError> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(BackupError::WeakPassphrase);
    }
    let mut salt = [0u8; SALT_LEN];
    OsRng.fill_bytes(&mut salt);
    let key = derive_key(passphrase, &salt)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key.as_ref()));
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);

    let mut file = Vec::with_capacity(HEADER_LEN + plain.len() + 16);
    file.extend_from_slice(MAGIC);
    file.push(VERSION);
    file.extend_from_slice(&salt);
    file.extend_from_slice(&nonce);
    let sealed = cipher
        .encrypt(&nonce, Payload { msg: plain, aad: &file })
        .map_err(|_| BackupError::Crypto)?;
    file.extend_from_slice(&sealed);
    Ok(file)
}

fn open(file: &[u8], passphrase: &str) -> Result<Zeroizing<Vec<u8>>, BackupError> {
    if file.len() < HEADER_LEN || &file[..MAGIC.len()] != MAGIC {
        return Err(BackupError::NotABackup);
    }
    if file[MAGIC.len()] > VERSION {
        return Err(BackupError::NewerVersion);
    }
    let (header, sealed) = file.split_at(HEADER_LEN);
    let salt = &header[MAGIC.len() + 1..MAGIC.len() + 1 + SALT_LEN];
    let nonce = XNonce::from_slice(&header[MAGIC.len() + 1 + SALT_LEN..]);
    let key = derive_key(passphrase, salt)?;
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key.as_ref()));
    cipher
        .decrypt(nonce, Payload { msg: sealed, aad: header })
        .map(Zeroizing::new)
        .map_err(|_| BackupError::WrongPassphraseOrDamaged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_and_open() {
        let file = seal(b"hello", "correct horse").unwrap();
        assert_eq!(open(&file, "correct horse").unwrap().as_slice(), b"hello");
        assert_eq!(open(&file, "wrong horse!").unwrap_err(), BackupError::WrongPassphraseOrDamaged);
    }

    #[test]
    fn detects_tampering_and_junk() {
        let mut file = seal(b"hello", "correct horse").unwrap();
        let last = file.len() - 1;
        file[last] ^= 1;
        assert_eq!(open(&file, "correct horse").unwrap_err(), BackupError::WrongPassphraseOrDamaged);

        let mut file = seal(b"hello", "correct horse").unwrap();
        file[MAGIC.len() + 2] ^= 1; // salt is authenticated too
        assert_eq!(open(&file, "correct horse").unwrap_err(), BackupError::WrongPassphraseOrDamaged);

        assert_eq!(open(b"not a backup at all, really", "x").unwrap_err(), BackupError::NotABackup);
        assert_eq!(seal(b"hello", "short").unwrap_err(), BackupError::WeakPassphrase);
    }

    #[test]
    fn database_round_trip() {
        let dir = std::env::temp_dir().join(format!("xtream-backup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = Database::new(&dir.join("a"));
        source.save("username", &"demo".to_string());
        source.save("favorite_movie_42", &true);
        source.save("live_stream_1_1", &"catalogue, not user data".to_string());
        let file = export(&source, "correct horse", 1).unwrap();

        let target = Database::new(&dir.join("b"));
        assert_eq!(import(&target, &file, "correct horse").unwrap(), 2);
        assert_eq!(target.get::<String>("username").as_deref(), Some("demo"));
        assert_eq!(target.get::<bool>("favorite_movie_42"), Some(true));
        assert_eq!(target.get::<String>("live_stream_1_1"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

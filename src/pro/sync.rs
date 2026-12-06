//! Continue watching across devices (Pro): favourites, watched marks, history and resume
//! positions travel in one encrypted file per provider account, kept in a folder every device can
//! reach (iCloud Drive, Dropbox, a network share…). No server is involved.
//!
//! Each key carries the time it last changed; merging keeps the newer side of every key, so
//! devices can sync in any order and deletions (an unfavourited movie) spread too.
//!
//! File: `XTRS` | version (1) | nonce (24) | XChaCha20-Poly1305(bincode entries), with the header
//! as associated data. The key comes from the sync passphrase through Argon2id with a fixed salt,
//! so every device that knows the passphrase derives the same key.

use crate::api::Credentials;
use crate::db::{Database, SyncEntry};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use chacha20poly1305::XChaCha20Poly1305;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;
use zeroize::Zeroizing;

const MAGIC: &[u8; 4] = b"XTRS";
const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = MAGIC.len() + 1;
const SALT: &[u8; 16] = b"xtream-sync-v1\0\0";
pub const MIN_PASSPHRASE: usize = 8;

pub type SyncKey = Zeroizing<[u8; 32]>;

#[derive(Debug, PartialEq, Eq)]
pub enum SyncError {
    WeakPassphrase,
    WrongPassphraseOrDamaged,
    NewerVersion,
    /// iCloud hasn't downloaded the file to this device yet.
    NotDownloaded,
    Io(String),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::WeakPassphrase => write!(f, "Use a sync passphrase of at least {MIN_PASSPHRASE} characters."),
            SyncError::WrongPassphraseOrDamaged => write!(
                f,
                "The sync file was made with a different passphrase (or is damaged). Use the same passphrase on every device."
            ),
            SyncError::NewerVersion => write!(f, "The sync file comes from a newer version of Xtream. Update the app."),
            SyncError::NotDownloaded => write!(f, "iCloud is still downloading the sync file. Try again in a moment."),
            SyncError::Io(err) => write!(f, "{err}"),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Changes taken from other devices.
    pub pulled: usize,
    /// Changes from this device that the file didn't have.
    pub pushed: usize,
}

pub fn derive_key(passphrase: &str) -> Result<SyncKey, SyncError> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(SyncError::WeakPassphrase);
    }
    let params = Params::new(19 * 1024, 2, 1, Some(32)).map_err(|e| SyncError::Io(e.to_string()))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), SALT, key.as_mut())
        .map_err(|e| SyncError::Io(e.to_string()))?;
    Ok(key)
}

/// Identifies a provider account the same way on every device, without revealing it.
pub fn account_id(creds: &Credentials) -> String {
    let base = creds.base_url().to_lowercase();
    let host = base.split_once("://").map_or(base.as_str(), |(_, rest)| rest);
    let digest = Sha256::digest(format!("{host}\n{}", creds.username.trim()).as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn file_name(account: &str) -> String {
    format!("xtream-sync-{account}.xts")
}

fn seal(key: &SyncKey, entries: &[SyncEntry]) -> Result<Vec<u8>, SyncError> {
    let plain = Zeroizing::new(bincode::serialize(entries).map_err(|e| SyncError::Io(e.to_string()))?);
    let mut header = MAGIC.to_vec();
    header.push(VERSION);
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let sealed = XChaCha20Poly1305::new(key.as_ref().into())
        .encrypt(&nonce, Payload { msg: &plain, aad: &header })
        .map_err(|_| SyncError::Io("Encryption failed".into()))?;
    let mut file = header;
    file.extend_from_slice(&nonce);
    file.extend_from_slice(&sealed);
    Ok(file)
}

fn open(key: &SyncKey, file: &[u8]) -> Result<Vec<SyncEntry>, SyncError> {
    if file.len() < HEADER_LEN + NONCE_LEN || &file[..MAGIC.len()] != MAGIC {
        return Err(SyncError::WrongPassphraseOrDamaged);
    }
    if file[MAGIC.len()] > VERSION {
        return Err(SyncError::NewerVersion);
    }
    let (header, rest) = file.split_at(HEADER_LEN);
    let (nonce, sealed) = rest.split_at(NONCE_LEN);
    let plain = Zeroizing::new(
        XChaCha20Poly1305::new(key.as_ref().into())
            .decrypt(nonce.into(), Payload { msg: sealed, aad: header })
            .map_err(|_| SyncError::WrongPassphraseOrDamaged)?,
    );
    bincode::deserialize(&plain).map_err(|_| SyncError::WrongPassphraseOrDamaged)
}

/// Newer change per key wins. Returns what this device must apply and the merged set.
fn merge(local: Vec<SyncEntry>, remote: Vec<SyncEntry>) -> (Vec<SyncEntry>, Vec<SyncEntry>, usize) {
    let mut merged: HashMap<String, SyncEntry> = local.into_iter().map(|e| (e.key.clone(), e)).collect();
    let mut pushed = merged.len();
    let mut apply = Vec::new();
    for theirs in remote {
        match merged.get(&theirs.key) {
            Some(ours) if ours.changed > theirs.changed => {}
            Some(ours) => {
                pushed -= 1;
                if ours.changed < theirs.changed && ours.value != theirs.value {
                    apply.push(theirs.clone());
                }
                merged.insert(theirs.key.clone(), theirs);
            }
            None => {
                apply.push(theirs.clone());
                merged.insert(theirs.key.clone(), theirs);
            }
        }
    }
    let mut merged: Vec<SyncEntry> = merged.into_values().collect();
    merged.sort_by(|a, b| a.key.cmp(&b.key));
    (apply, merged, pushed)
}

/// Exchanges changes with the sync file for `account` in `folder`.
pub fn sync_with_folder(db: &Database, key: &SyncKey, folder: &Path, account: &str) -> Result<SyncReport, SyncError> {
    let name = file_name(account);
    let path = folder.join(&name);
    // An evicted iCloud file shows up as ".name.icloud"; writing over it would lose the remote changes.
    if !path.exists() && folder.join(format!(".{name}.icloud")).exists() {
        return Err(SyncError::NotDownloaded);
    }
    let remote = match std::fs::read(&path) {
        Ok(file) => open(key, &file)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(SyncError::Io(format!("Could not read {}: {err}", path.display()))),
    };
    let (apply, merged, pushed) = merge(db.sync_snapshot(), remote);
    db.apply_sync(&apply);
    if pushed > 0 || !path.exists() {
        std::fs::create_dir_all(folder).map_err(|e| SyncError::Io(format!("Could not create {}: {e}", folder.display())))?;
        let tmp = folder.join(format!("{name}.tmp"));
        std::fs::write(&tmp, seal(key, &merged)?).map_err(|e| SyncError::Io(format!("Could not write {}: {e}", tmp.display())))?;
        std::fs::rename(&tmp, &path).map_err(|e| SyncError::Io(format!("Could not save {}: {e}", path.display())))?;
    }
    Ok(SyncReport {
        pulled: apply.len(),
        pushed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::FavoriteKind;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("xtream-sync-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn two_devices_converge() {
        let (ipad, mac, cloud) = (temp("ipad"), temp("mac"), temp("cloud"));
        let a = Database::new(&ipad);
        let b = Database::new(&mac);
        let key = derive_key("correct horse battery").unwrap();

        a.toggle_favorite(FavoriteKind::Movie, "1", 42);
        a.save_resume(7, 600.0, 3000.0);
        b.save_watched(99);

        let first = sync_with_folder(&a, &key, &cloud, "acct").unwrap();
        assert_eq!(first.pulled, 0);
        let second = sync_with_folder(&b, &key, &cloud, "acct").unwrap();
        assert_eq!(second.pulled, 2);
        assert!(b.is_favorite(FavoriteKind::Movie, 42));
        assert_eq!(b.resume(7).map(|r| r.position), Some(600.0));

        // Unfavourite on the Mac; the iPad follows, and gets the Mac's watched mark.
        std::thread::sleep(std::time::Duration::from_millis(5));
        b.toggle_favorite(FavoriteKind::Movie, "1", 42);
        sync_with_folder(&b, &key, &cloud, "acct").unwrap();
        sync_with_folder(&a, &key, &cloud, "acct").unwrap();
        assert!(!a.is_favorite(FavoriteKind::Movie, 42));
        assert!(a.is_watched(99));

        // Nothing new: nothing pulled or pushed.
        assert_eq!(sync_with_folder(&a, &key, &cloud, "acct").unwrap(), SyncReport::default());

        let wrong = derive_key("another passphrase").unwrap();
        assert_eq!(sync_with_folder(&a, &wrong, &cloud, "acct"), Err(SyncError::WrongPassphraseOrDamaged));
        drop((a, b));
        for dir in [ipad, mac, cloud] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn account_ids_ignore_scheme_and_case() {
        let creds = |url: &str| Credentials {
            url: url.into(),
            username: "demo".into(),
            password: "x".into(),
        };
        assert_eq!(account_id(&creds("Panel.example.com:8080")), account_id(&creds("http://panel.example.com:8080/")));
        assert_ne!(account_id(&creds("a.example")), account_id(&creds("b.example")));
        assert_eq!(account_id(&creds("a.example")).len(), 16);
    }

    #[test]
    fn weak_passphrases_are_refused() {
        assert_eq!(derive_key("short").unwrap_err(), SyncError::WeakPassphrase);
    }
}

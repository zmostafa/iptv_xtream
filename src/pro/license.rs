//! Pro licences: a small JSON payload signed with Ed25519, checked offline against the public key
//! built into the app. No server, no account, nothing sent anywhere.
//!
//! Token format: `XTR1.<payload>.<signature>`, both parts URL-safe base64 without padding. Issue
//! tokens with `cargo run --bin xtream-license`; the signing key never leaves the seller's machine.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::fmt;

const PREFIX: &str = "XTR1";

/// Public half of the licence signing key.
pub const PUBLIC_KEY: [u8; 32] = [
    0xa1, 0x0e, 0xec, 0x46, 0x5a, 0x64, 0xe8, 0x6a, 0x2d, 0x7c, 0x41, 0x41, 0xbc, 0xa5, 0xb7, 0x90,
    0x9a, 0x0f, 0xb8, 0x94, 0x12, 0xa1, 0x45, 0x5e, 0xcd, 0x60, 0xaf, 0xea, 0x4d, 0x88, 0xce, 0x05,
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct License {
    /// Unique per sale, so a leaked key can be revoked in a later release.
    pub id: String,
    /// Who it was sold to (shown in Settings).
    pub name: String,
    pub plan: String,
    /// Unix seconds.
    pub issued: u64,
    /// Unix seconds; `None` for a lifetime licence.
    #[serde(default)]
    pub expires: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LicenseError {
    Malformed,
    BadSignature,
    Expired,
    Revoked,
}

impl fmt::Display for LicenseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LicenseError::Malformed => "This doesn't look like an Xtream licence key.",
            LicenseError::BadSignature => "This licence key is not valid.",
            LicenseError::Expired => "This licence has expired.",
            LicenseError::Revoked => "This licence key has been revoked.",
        })
    }
}

impl std::error::Error for LicenseError {}

/// Licence ids that leaked and must no longer unlock Pro.
const REVOKED: &[&str] = &[];

/// Checks `token` against the app's public key.
pub fn verify(token: &str, now: u64) -> Result<License, LicenseError> {
    let key = VerifyingKey::from_bytes(&PUBLIC_KEY).map_err(|_| LicenseError::BadSignature)?;
    verify_with(&key, token, now)
}

pub fn verify_with(key: &VerifyingKey, token: &str, now: u64) -> Result<License, LicenseError> {
    // Keys get pasted from emails and chats: drop whitespace and line breaks anywhere.
    let token: String = token.chars().filter(|c| !c.is_whitespace()).collect();
    let mut parts = token.split('.');
    let (Some(PREFIX), Some(payload), Some(signature), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(LicenseError::Malformed);
    };
    let payload = URL_SAFE_NO_PAD.decode(payload).map_err(|_| LicenseError::Malformed)?;
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| LicenseError::Malformed)?;
    let signature = Signature::from_slice(&signature).map_err(|_| LicenseError::Malformed)?;
    key.verify(&signed_message(&payload), &signature)
        .map_err(|_| LicenseError::BadSignature)?;
    let license: License = serde_json::from_slice(&payload).map_err(|_| LicenseError::Malformed)?;
    if REVOKED.contains(&license.id.as_str()) {
        return Err(LicenseError::Revoked);
    }
    if license.expires.is_some_and(|at| at <= now) {
        return Err(LicenseError::Expired);
    }
    Ok(license)
}

/// Signs `license` (used by the issuing tool and the tests).
pub fn issue(key: &SigningKey, license: &License) -> String {
    let payload = serde_json::to_vec(license).expect("licence serializes");
    let signature = key.sign(&signed_message(&payload));
    format!(
        "{PREFIX}.{}.{}",
        URL_SAFE_NO_PAD.encode(&payload),
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    )
}

/// The prefix is part of the signed bytes, so a token can't be replayed under another format.
fn signed_message(payload: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(PREFIX.len() + 1 + payload.len());
    message.extend_from_slice(PREFIX.as_bytes());
    message.push(b'.');
    message.extend_from_slice(payload);
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn license(expires: Option<u64>) -> License {
        License {
            id: "sale-1".into(),
            name: "Test Buyer".into(),
            plan: "pro".into(),
            issued: 1_000,
            expires,
        }
    }

    #[test]
    fn built_in_key_is_valid() {
        assert!(VerifyingKey::from_bytes(&PUBLIC_KEY).is_ok());
    }

    #[test]
    fn round_trip() {
        let token = issue(&key(), &license(None));
        assert_eq!(verify_with(&key().verifying_key(), &token, 5_000), Ok(license(None)));
    }

    #[test]
    fn tolerates_pasted_whitespace() {
        let token = issue(&key(), &license(None));
        let (a, b) = token.split_at(20);
        let pasted = format!("  {a}\n {b}\n");
        assert!(verify_with(&key().verifying_key(), &pasted, 5_000).is_ok());
    }

    #[test]
    fn rejects_tampering_other_keys_and_expiry() {
        let token = issue(&key(), &license(Some(2_000)));
        let verifying = key().verifying_key();
        assert_eq!(verify_with(&verifying, &token, 2_000), Err(LicenseError::Expired));
        assert!(verify_with(&verifying, &token, 1_500).is_ok());

        let other = SigningKey::from_bytes(&[9u8; 32]).verifying_key();
        assert_eq!(verify_with(&other, &token, 1_500), Err(LicenseError::BadSignature));

        let forged = issue(&key(), &license(None));
        let forged_payload = forged.split('.').nth(1).unwrap();
        let original_sig = token.split('.').nth(2).unwrap();
        let spliced = format!("XTR1.{forged_payload}.{original_sig}");
        assert_eq!(verify_with(&verifying, &spliced, 1_500), Err(LicenseError::BadSignature));

        assert_eq!(verify_with(&verifying, "hello", 0), Err(LicenseError::Malformed));
        assert_eq!(verify_with(&verifying, "XTR1.a.b.c", 0), Err(LicenseError::Malformed));
    }
}

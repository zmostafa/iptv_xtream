//! Issues Xtream Pro licence keys. The signing key stays on the seller's machine; only its public
//! half is built into the app (`src/pro/license.rs`).
//!
//!     xtream-license keygen <key file>                    create a signing key (once)
//!     xtream-license pubkey <key file>                    print the public key for the app
//!     xtream-license issue  <key file> <name> [days]      print a licence key (lifetime if no days)

use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::OsRng;
use ed25519_dalek::SigningKey;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};
use xtream::pro::license::{issue, License};
use zeroize::Zeroizing;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", path] => keygen(Path::new(path)),
        ["pubkey", path] => load(Path::new(path)).map(|key| print_public(&key)),
        ["issue", path, name] => issue_key(Path::new(path), name, None),
        ["issue", path, name, days] => match days.parse::<u64>() {
            Ok(days) => issue_key(Path::new(path), name, Some(days)),
            Err(_) => Err(format!("days must be a number, got {days}")),
        },
        _ => Err("usage: xtream-license keygen <key file> | pubkey <key file> | issue <key file> <name> [days]".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn keygen(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Err(format!("{} already exists; refusing to overwrite a signing key", path.display()));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let key = SigningKey::generate(&mut OsRng);
    let hex = Zeroizing::new(to_hex(key.as_bytes()));
    std::fs::write(path, hex.as_bytes()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    eprintln!("Signing key written to {} (back it up; anyone with it can issue licences).", path.display());
    print_public(&key);
    Ok(())
}

fn load(path: &Path) -> Result<SigningKey, String> {
    let text = Zeroizing::new(std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?);
    let bytes = from_hex(text.trim()).ok_or("the key file is not a 32-byte hex key")?;
    let bytes: Zeroizing<[u8; 32]> = Zeroizing::new(bytes.try_into().map_err(|_| "the key file is not a 32-byte hex key")?);
    Ok(SigningKey::from_bytes(&bytes))
}

fn print_public(key: &SigningKey) {
    let public = key.verifying_key().to_bytes();
    println!("pub const PUBLIC_KEY: [u8; 32] = [");
    for row in public.chunks(16) {
        let row: Vec<String> = row.iter().map(|b| format!("0x{b:02x}")).collect();
        println!("    {},", row.join(", "));
    }
    println!("];");
}

fn issue_key(path: &Path, name: &str, days: Option<u64>) -> Result<(), String> {
    let key = load(path)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs();
    let mut id = [0u8; 8];
    OsRng.fill_bytes(&mut id);
    let license = License {
        id: to_hex(&id),
        name: name.to_string(),
        plan: "pro".into(),
        issued: now,
        expires: days.map(|d| now + d * 86_400),
    };
    eprintln!("Licence {} for {name}{}", license.id, days.map(|d| format!(", {d} days")).unwrap_or_default());
    println!("{}", issue(&key, &license));
    Ok(())
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

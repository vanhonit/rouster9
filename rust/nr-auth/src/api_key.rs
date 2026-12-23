//! `src/shared/utils/apiKey.js`: the gateway's own keys, `sk-{machineId}-{keyId}-{crc8}`.
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// apiKey.js:3
pub const DEFAULT_SECRET: &str = "endpoint-proxy-api-key-secret";
const ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
const KEY_ID_LEN: usize = 6;

/// `generateKeyId`, from the operating system's random source instead of `Math.random`.
pub fn random_key_id() -> Result<String, String> {
    let mut id = String::new();
    while id.len() < KEY_ID_LEN {
        let mut byte = [0u8];
        getrandom::fill(&mut byte).map_err(|error| error.to_string())?;
        // 252 is the largest multiple of 36 in a byte: above it the draw would be uneven.
        if byte[0] < 252 {
            id.push(char::from(ALPHABET[usize::from(byte[0]) % ALPHABET.len()]));
        }
    }
    Ok(id)
}

/// `generateApiKeyWithMachine` for one key id.
pub fn api_key(secret: &str, machine_id: &str, key_id: &str) -> Result<String, String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|e| e.to_string())?;
    mac.update(machine_id.as_bytes());
    mac.update(key_id.as_bytes());
    let digest = mac.finalize().into_bytes();
    let crc: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("sk-{machine_id}-{key_id}-{crc}"))
}

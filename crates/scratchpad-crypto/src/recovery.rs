use crate::error::{CryptoError, CryptoResult};
use crate::keys::SyncRootSecret;
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

const PREFIX: &str = "SPV1";
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CHECKSUM_DOMAIN: &[u8] = b"scratchpad.sync.v1.recovery-check";

fn checksum_16(secret: &[u8; 32]) -> [u8; 2] {
    let mut h = Sha256::new();
    h.update(CHECKSUM_DOMAIN);
    h.update(secret);
    let d = h.finalize();
    [d[0], d[1]]
}

fn decode_char(ch: u8) -> Option<u8> {
    match ch.to_ascii_uppercase() {
        b'0' | b'O' => Some(0),
        b'1' | b'I' | b'L' => Some(1),
        b'2' => Some(2),
        b'3' => Some(3),
        b'4' => Some(4),
        b'5' => Some(5),
        b'6' => Some(6),
        b'7' => Some(7),
        b'8' => Some(8),
        b'9' => Some(9),
        b'A' => Some(10),
        b'B' => Some(11),
        b'C' => Some(12),
        b'D' => Some(13),
        b'E' => Some(14),
        b'F' => Some(15),
        b'G' => Some(16),
        b'H' => Some(17),
        b'J' => Some(18),
        b'K' => Some(19),
        b'M' => Some(20),
        b'N' => Some(21),
        b'P' => Some(22),
        b'Q' => Some(23),
        b'R' => Some(24),
        b'S' => Some(25),
        b'T' => Some(26),
        b'V' => Some(27),
        b'W' => Some(28),
        b'X' => Some(29),
        b'Y' => Some(30),
        b'Z' => Some(31),
        _ => None,
    }
}

/// Encodes a 256-bit `SyncRootSecret` into a human-friendly Crockford Base32 recovery key
/// with a `SPV1-` version prefix and 16-bit SHA-256 checksum (grouped in 4-character blocks).
pub fn encode_recovery_key(secret: &SyncRootSecret) -> String {
    let mut payload = [0u8; 34];
    payload[..32].copy_from_slice(secret.as_bytes());
    let cs = checksum_16(secret.as_bytes());
    payload[32..34].copy_from_slice(&cs);

    // 34 bytes = 272 bits -> ceil(272 / 5) = 55 Base32 characters (last 3 bits zero-padded).
    let mut raw_chars = Vec::with_capacity(55);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in &payload {
        acc = (acc << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let idx = ((acc >> bits) & 0x1F) as usize;
            raw_chars.push(ALPHABET[idx] as char);
        }
    }
    if bits > 0 {
        let idx = ((acc << (5 - bits)) & 0x1F) as usize;
        raw_chars.push(ALPHABET[idx] as char);
    }
    payload.zeroize();

    let mut out = String::with_capacity(PREFIX.len() + 1 + 55 + 14);
    out.push_str(PREFIX);
    for chunk in raw_chars.chunks(4) {
        out.push('-');
        for &c in chunk {
            out.push(c);
        }
    }
    out
}

/// Decodes and checksum-verifies a Crockford Base32 Recovery Key (`SPV1-...`).
/// Accepts case-insensitive input, hyphens, spaces, and Crockford ambiguity aliases (`O`->`0`, `I`/`L`->`1`).
pub fn decode_recovery_key(input: &str) -> CryptoResult<SyncRootSecret> {
    let trimmed = input.trim();
    let body = trimmed
        .strip_prefix("SPV1")
        .or_else(|| trimmed.strip_prefix("spv1"))
        .or_else(|| {
            trimmed
                .get(..4)
                .filter(|p| p.eq_ignore_ascii_case(PREFIX))
                .map(|_| &trimmed[4..])
        })
        .ok_or(CryptoError::InvalidRecoveryKeyFormat)?;

    let mut symbols = Vec::with_capacity(55);
    for b in body.bytes() {
        if b == b'-' || b.is_ascii_whitespace() {
            continue;
        }
        let val = decode_char(b).ok_or(CryptoError::InvalidRecoveryKeyFormat)?;
        symbols.push(val);
    }
    if symbols.len() != 55 {
        return Err(CryptoError::InvalidRecoveryKeyFormat);
    }

    let mut payload = [0u8; 34];
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut out_idx = 0usize;
    for sym in symbols {
        acc = (acc << 5) | u32::from(sym);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            if out_idx < payload.len() {
                payload[out_idx] = ((acc >> bits) & 0xFF) as u8;
                out_idx += 1;
            }
        }
    }
    // Reject non-zero trailing padding bits to prevent malleable alternate encodings.
    if out_idx != 34 || (acc & ((1 << bits) - 1)) != 0 {
        payload.zeroize();
        return Err(CryptoError::InvalidRecoveryKeyFormat);
    }

    let mut secret_bytes = [0u8; 32];
    secret_bytes.copy_from_slice(&payload[..32]);
    let expected_cs = checksum_16(&secret_bytes);
    let actual_cs = [payload[32], payload[33]];
    payload.zeroize();

    if actual_cs != expected_cs {
        secret_bytes.zeroize();
        return Err(CryptoError::InvalidRecoveryKeyChecksum);
    }
    let secret = SyncRootSecret::from_bytes(secret_bytes);
    secret_bytes.zeroize();
    Ok(secret)
}

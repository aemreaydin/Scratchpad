use crate::error::{CryptoError, CryptoResult};

/// Minimum padded payload size (4 KiB) to hide small-note size differences.
pub const PADME_MIN_BYTES: usize = 4096;

/// Computes the Padmé padded length for `len` bytes (Nikitin et al., PETS 2019:
/// O(log log M) length leakage with <= 12% overhead, clamped to `PADME_MIN_BYTES`).
pub fn padme_padded_len(len: usize) -> usize {
    if len <= PADME_MIN_BYTES {
        return PADME_MIN_BYTES;
    }
    let e = (usize::BITS - 1) - len.leading_zeros();
    let s = (usize::BITS - 1) - (e as usize).leading_zeros();
    let z = e.saturating_sub(s);
    let bit_mask = (1usize << z).saturating_sub(1);
    len.saturating_add(bit_mask) & !bit_mask
}

/// Frames `plaintext` as `[be32(len) || plaintext || zero_pad]` up to `padme_padded_len(4 + len)`.
pub fn pad_payload(plaintext: &[u8], max_plain_bytes: usize) -> CryptoResult<Vec<u8>> {
    if plaintext.len() > max_plain_bytes || plaintext.len() > u32::MAX as usize {
        return Err(CryptoError::PayloadTooLarge);
    }
    let framed_len = 4usize
        .checked_add(plaintext.len())
        .ok_or(CryptoError::PayloadTooLarge)?;
    let target_len = padme_padded_len(framed_len);
    let mut out = vec![0u8; target_len];
    out[..4].copy_from_slice(&(plaintext.len() as u32).to_be_bytes());
    out[4..4 + plaintext.len()].copy_from_slice(plaintext);
    Ok(out)
}

/// Strips Padmé framing and verifies length bounds and zero padding bytes.
pub fn unpad_payload(padded: &[u8], max_plain_bytes: usize) -> CryptoResult<Vec<u8>> {
    if padded.len() < 4 {
        return Err(CryptoError::InvalidPadding);
    }
    let plain_len = u32::from_be_bytes([padded[0], padded[1], padded[2], padded[3]]) as usize;
    if plain_len > max_plain_bytes {
        return Err(CryptoError::PayloadTooLarge);
    }
    let end = 4usize
        .checked_add(plain_len)
        .ok_or(CryptoError::InvalidPadding)?;
    if end > padded.len() {
        return Err(CryptoError::InvalidPadding);
    }
    // Verify canonical zero padding tail.
    if padded[end..].iter().any(|&b| b != 0) {
        return Err(CryptoError::InvalidPadding);
    }
    Ok(padded[4..end].to_vec())
}

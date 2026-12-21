/// Decodes standard Base64 (RFC 4648) strictly, rejecting non-canonical padding or invalid chars.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if cleaned.is_empty() {
        return Ok(Vec::new());
    }
    if !cleaned.len().is_multiple_of(4) {
        return Err("base64 length must be a multiple of 4".to_owned());
    }
    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    let (chunks, _) = cleaned.as_chunks::<4>();
    for (chunk_idx, chunk) in chunks.iter().enumerate() {
        let is_last = (chunk_idx + 1) * 4 == cleaned.len();
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                if !is_last || i < 2 {
                    return Err("invalid base64 padding".to_owned());
                }
                pad += 1;
                vals[i] = 0;
            } else {
                if pad > 0 {
                    return Err("non-trailing base64 padding".to_owned());
                }
                vals[i] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return Err(format!("invalid base64 character '{}'", b as char)),
                };
            }
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad < 2 {
            out.push(((vals[1] & 0x0F) << 4) | (vals[2] >> 2));
        }
        if pad == 0 {
            out.push(((vals[2] & 0x03) << 6) | vals[3]);
        }
    }
    Ok(out)
}

pub fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub fn decode_hex(input: &str) -> Result<Vec<u8>, String> {
    let s = input.trim();
    if !s.len().is_multiple_of(2) {
        return Err("hex string must have even length".to_owned());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    let (pairs, _) = bytes.as_chunks::<2>();
    for pair in pairs {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("invalid hex character '{}'", b as char)),
    }
}

/// Converts a 64-byte IEEE P1363 ECDSA P-256 signature (`r || s`) to ASN.1 DER `Ecdsa-Sig-Value`.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn p1363_to_der_ecdsa_sig(sig: &[u8]) -> Result<Vec<u8>, String> {
    if sig.len() != 64 {
        return Err(format!(
            "expected 64-byte P1363 signature, got {}",
            sig.len()
        ));
    }
    let r = encode_der_unsigned_int(&sig[..32]);
    let s = encode_der_unsigned_int(&sig[32..]);
    let body_len = r.len() + s.len();
    let mut der = Vec::with_capacity(2 + body_len);
    der.push(0x30);
    der.push(body_len as u8);
    der.extend_from_slice(&r);
    der.extend_from_slice(&s);
    Ok(der)
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn encode_der_unsigned_int(raw: &[u8]) -> Vec<u8> {
    let first_nz = raw.iter().position(|&b| b != 0).unwrap_or(raw.len() - 1);
    let trimmed = &raw[first_nz..];
    let needs_zero = (trimmed[0] & 0x80) != 0;
    let mut out = Vec::with_capacity(2 + trimmed.len() + usize::from(needs_zero));
    out.push(0x02);
    out.push((trimmed.len() + usize::from(needs_zero)) as u8);
    if needs_zero {
        out.push(0x00);
    }
    out.extend_from_slice(trimmed);
    out
}

/// Constant-time slice equality for digest/thumbprint comparisons.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_hex_roundtrip() {
        assert_eq!(decode_base64("U2NyYXRjaHBhZA==").unwrap(), b"Scratchpad");
        assert_eq!(decode_base64("YWJj").unwrap(), b"abc");
        assert!(decode_base64("abc").is_err());
        assert!(decode_base64("a=aa").is_err());
        assert_eq!(encode_hex_lower(&[0x0a, 0xff]), "0aff");
        assert_eq!(decode_hex("0AFF").unwrap(), vec![0x0a, 0xff]);
        assert!(decode_hex("0af").is_err());
    }

    #[test]
    fn p1363_to_der_handles_leading_zero_and_high_bit() {
        let mut sig = [0u8; 64];
        sig[31] = 0x80; // needs leading 0x00 sign byte
        sig[32] = 0x00;
        sig[63] = 0x01; // trimmed to single byte 0x01
        let der = p1363_to_der_ecdsa_sig(&sig).unwrap();
        assert_eq!(
            der,
            vec![0x30, 0x07, 0x02, 0x02, 0x00, 0x80, 0x02, 0x01, 0x01]
        );
    }
}

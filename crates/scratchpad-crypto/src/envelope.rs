use crate::error::{CryptoError, CryptoResult};
use crate::keys::{DeviceKeypair, EpochDerivedKeys};
use crate::padme::{pad_payload, unpad_payload};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, VerifyingKey};
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const ENVELOPE_VERSION: u8 = 1;
/// Matches `scratchpad_storage::MAX_DOC_BYTES` (16 MiB).
pub const MAX_PLAINTEXT_BYTES: usize = 16 * 1024 * 1024;
/// Upper bound on ciphertext (16 MiB + 12% Padmé headroom + AEAD tag).
pub const MAX_CIPHERTEXT_BYTES: usize = MAX_PLAINTEXT_BYTES + 2 * 1024 * 1024;

/// Fixed unencrypted outer header length:
/// version(1) + type(1) + epoch(8) + obj_id(16) + obj_salt(16) + nonce(24)
/// + writer_dev_id(16) + writer_seq(8) + commit_tag(32) + ciphertext_len(4) = 126 bytes.
pub const ENVELOPE_HEADER_LEN: usize = 1 + 1 + 8 + 16 + 16 + 24 + 16 + 8 + 32 + 4;
pub const ENVELOPE_SIGNATURE_LEN: usize = 64;
const SIG_DOMAIN: &[u8] = b"scratchpad.sync.v1.env";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EnvelopeType {
    Delta = 1,
    Snapshot = 2,
    Manifest = 3,
    EpochRotation = 4,
}

impl EnvelopeType {
    fn from_u8(v: u8) -> CryptoResult<Self> {
        match v {
            1 => Ok(Self::Delta),
            2 => Ok(Self::Snapshot),
            3 => Ok(Self::Manifest),
            4 => Ok(Self::EpochRotation),
            other => Err(CryptoError::UnsupportedEnvelopeType(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvelopeHeader {
    pub version: u8,
    pub envelope_type: EnvelopeType,
    pub epoch: u64,
    pub obj_id: [u8; 16],
    pub obj_salt: [u8; 16],
    pub nonce: [u8; 24],
    pub writer_dev_id: [u8; 16],
    pub writer_seq: u64,
    pub commit_tag: [u8; 32],
    pub ciphertext_len: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedEnvelope {
    pub header: EnvelopeHeader,
    pub plaintext: Vec<u8>,
}

fn build_signature_message(
    vault_anchor_id: &[u8; 32],
    header_bytes: &[u8],
    ciphertext: &[u8],
) -> Vec<u8> {
    let ct_hash = Sha256::digest(ciphertext);
    let mut msg = Vec::with_capacity(SIG_DOMAIN.len() + 32 + header_bytes.len() + 32);
    msg.extend_from_slice(SIG_DOMAIN);
    msg.extend_from_slice(vault_anchor_id);
    msg.extend_from_slice(header_bytes);
    msg.extend_from_slice(&ct_hash);
    msg
}

fn encode_header(header: &EnvelopeHeader) -> [u8; ENVELOPE_HEADER_LEN] {
    let mut buf = [0u8; ENVELOPE_HEADER_LEN];
    buf[0] = header.version;
    buf[1] = header.envelope_type as u8;
    buf[2..10].copy_from_slice(&header.epoch.to_be_bytes());
    buf[10..26].copy_from_slice(&header.obj_id);
    buf[26..42].copy_from_slice(&header.obj_salt);
    buf[42..66].copy_from_slice(&header.nonce);
    buf[66..82].copy_from_slice(&header.writer_dev_id);
    buf[82..90].copy_from_slice(&header.writer_seq.to_be_bytes());
    buf[90..122].copy_from_slice(&header.commit_tag);
    buf[122..126].copy_from_slice(&header.ciphertext_len.to_be_bytes());
    buf
}

fn decode_header(buf: &[u8]) -> CryptoResult<EnvelopeHeader> {
    if buf.len() < ENVELOPE_HEADER_LEN {
        return Err(CryptoError::MalformedEnvelope);
    }
    let version = buf[0];
    if version != ENVELOPE_VERSION {
        return Err(CryptoError::UnsupportedVersion(version));
    }
    let envelope_type = EnvelopeType::from_u8(buf[1])?;
    let epoch = u64::from_be_bytes(buf[2..10].try_into().unwrap());
    let mut obj_id = [0u8; 16];
    obj_id.copy_from_slice(&buf[10..26]);
    let mut obj_salt = [0u8; 16];
    obj_salt.copy_from_slice(&buf[26..42]);
    let mut nonce = [0u8; 24];
    nonce.copy_from_slice(&buf[42..66]);
    let mut writer_dev_id = [0u8; 16];
    writer_dev_id.copy_from_slice(&buf[66..82]);
    let writer_seq = u64::from_be_bytes(buf[82..90].try_into().unwrap());
    let mut commit_tag = [0u8; 32];
    commit_tag.copy_from_slice(&buf[90..122]);
    let ciphertext_len = u32::from_be_bytes(buf[122..126].try_into().unwrap());

    Ok(EnvelopeHeader {
        version,
        envelope_type,
        epoch,
        obj_id,
        obj_salt,
        nonce,
        writer_dev_id,
        writer_seq,
        commit_tag,
        ciphertext_len,
    })
}

/// Seals, Padmé-pads, encrypts (XChaCha20-Poly1305 with per-object HKDF subkey & hedged nonce),
/// and Ed25519-signs a sync payload.
pub fn seal_envelope(
    envelope_type: EnvelopeType,
    vault_anchor_id: &[u8; 32],
    epoch_keys: &EpochDerivedKeys,
    writer: &DeviceKeypair,
    writer_seq: u64,
    plaintext: &[u8],
) -> CryptoResult<Vec<u8>> {
    let padded = pad_payload(plaintext, MAX_PLAINTEXT_BYTES)?;
    let mut obj_id = [0u8; 16];
    let mut obj_salt = [0u8; 16];
    rand::rng().fill_bytes(&mut obj_id);
    rand::rng().fill_bytes(&mut obj_salt);

    let writer_dev_id = writer.public_identity("").device_id;
    let (obj_key, commit_tag) = epoch_keys.derive_object_keys(&obj_id, &obj_salt);
    let ciphertext_len = (padded.len() + 16) as u32;
    if (ciphertext_len as usize) > MAX_CIPHERTEXT_BYTES {
        return Err(CryptoError::PayloadTooLarge);
    }

    // Build preliminary AAD without nonce for hedged nonce derivation, then finalize header with nonce.
    let mut prelim_header = EnvelopeHeader {
        version: ENVELOPE_VERSION,
        envelope_type,
        epoch: epoch_keys.epoch,
        obj_id,
        obj_salt,
        nonce: [0u8; 24],
        writer_dev_id,
        writer_seq,
        commit_tag,
        ciphertext_len,
    };
    let prelim_bytes = encode_header(&prelim_header);
    let nonce = epoch_keys.derive_hedged_nonce(&writer_dev_id, writer_seq, &prelim_bytes, &padded);
    prelim_header.nonce = nonce;
    let header_bytes = encode_header(&prelim_header);

    let cipher = XChaCha20Poly1305::new(obj_key.as_bytes().into());
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &padded,
                aad: &header_bytes,
            },
        )
        .map_err(|_| CryptoError::DecryptionFailed)?;
    debug_assert_eq!(ciphertext.len(), ciphertext_len as usize);

    let sig_msg = build_signature_message(vault_anchor_id, &header_bytes, &ciphertext);
    let sig = writer.signing_key().sign(&sig_msg);

    let mut out =
        Vec::with_capacity(ENVELOPE_HEADER_LEN + ciphertext.len() + ENVELOPE_SIGNATURE_LEN);
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(&ciphertext);
    out.extend_from_slice(&sig.to_bytes());
    Ok(out)
}

/// Strictly verifies Ed25519 signature (`verify_strict`), epoch floor, key commitment,
/// XChaCha20-Poly1305 AEAD tag, and Padmé padding before returning plaintext.
pub fn open_envelope<F>(
    raw: &[u8],
    vault_anchor_id: &[u8; 32],
    min_accepted_epoch: u64,
    epoch_keys: &EpochDerivedKeys,
    lookup_writer_sign_pub: F,
) -> CryptoResult<OpenedEnvelope>
where
    F: Fn(&[u8; 16]) -> Option<[u8; 32]>,
{
    if raw.len() < ENVELOPE_HEADER_LEN + 16 + ENVELOPE_SIGNATURE_LEN {
        return Err(CryptoError::MalformedEnvelope);
    }
    let header_bytes = &raw[..ENVELOPE_HEADER_LEN];
    let header = decode_header(header_bytes)?;
    if header.epoch < min_accepted_epoch || header.epoch != epoch_keys.epoch {
        return Err(CryptoError::EpochRollback {
            received: header.epoch,
            min_accepted: min_accepted_epoch.max(epoch_keys.epoch),
        });
    }
    let ct_len = header.ciphertext_len as usize;
    if !(16..=MAX_CIPHERTEXT_BYTES).contains(&ct_len) {
        return Err(CryptoError::PayloadTooLarge);
    }
    let expected_total = ENVELOPE_HEADER_LEN
        .checked_add(ct_len)
        .and_then(|v| v.checked_add(ENVELOPE_SIGNATURE_LEN))
        .ok_or(CryptoError::MalformedEnvelope)?;
    if raw.len() != expected_total {
        return Err(CryptoError::MalformedEnvelope);
    }

    let ciphertext = &raw[ENVELOPE_HEADER_LEN..ENVELOPE_HEADER_LEN + ct_len];
    let sig_bytes: [u8; 64] = raw[ENVELOPE_HEADER_LEN + ct_len..]
        .try_into()
        .map_err(|_| CryptoError::MalformedEnvelope)?;

    // 1. Verify Ed25519 signature STRICTLY before any decryption or unpadding.
    let writer_pub_bytes =
        lookup_writer_sign_pub(&header.writer_dev_id).ok_or(CryptoError::UnknownWriterDevice)?;
    let verifying_key =
        VerifyingKey::from_bytes(&writer_pub_bytes).map_err(|_| CryptoError::SignatureInvalid)?;
    let sig = Signature::from_bytes(&sig_bytes);
    let sig_msg = build_signature_message(vault_anchor_id, header_bytes, ciphertext);
    verifying_key
        .verify_strict(&sig_msg, &sig)
        .map_err(|_| CryptoError::SignatureInvalid)?;

    // 2. Derive per-object key and constant-time verify key commitment.
    let (obj_key, expected_commit) =
        epoch_keys.derive_object_keys(&header.obj_id, &header.obj_salt);
    if !bool::from(header.commit_tag.ct_eq(&expected_commit)) {
        return Err(CryptoError::KeyCommitmentMismatch);
    }

    // 3. Authenticated decryption (XChaCha20-Poly1305).
    let cipher = XChaCha20Poly1305::new(obj_key.as_bytes().into());
    let padded = cipher
        .decrypt(
            XNonce::from_slice(&header.nonce),
            Payload {
                msg: ciphertext,
                aad: header_bytes,
            },
        )
        .map_err(|_| CryptoError::DecryptionFailed)?;

    // 4. Unpad & enforce MAX_PLAINTEXT_BYTES.
    let plaintext = unpad_payload(&padded, MAX_PLAINTEXT_BYTES)?;
    Ok(OpenedEnvelope { header, plaintext })
}

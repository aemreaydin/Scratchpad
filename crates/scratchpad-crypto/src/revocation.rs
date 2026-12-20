use crate::error::{CryptoError, CryptoResult};
use crate::keys::{DeviceKeypair, DevicePublicIdentity, EpochKey, SyncRootSecret};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, VerifyingKey};
use hkdf::Hkdf;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroize;

/// Reserved recipient ID identifying the offline Recovery Key wrap share.
pub const RECOVERY_RECIPIENT_ID: [u8; 16] = [0xFF; 16];
const ROTATION_SIG_DOMAIN: &[u8] = b"scratchpad.sync.v1.epoch-rotation";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedEpochShare {
    pub recipient_id: [u8; 16],
    pub eph_pub: [u8; 32],
    pub ciphertext: Vec<u8>,
}

/// Signed serverless epoch rotation record (`epoch e -> e + 1`).
/// Note: `MailboxRoutingId_{e+1}` is encrypted inside each recipient's `WrappedEpochShare` so
/// external observers / blind relays cannot correlate consecutive epochs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpochRotationRecord {
    pub vault_anchor_id: [u8; 32],
    pub prev_epoch: u64,
    pub new_epoch: u64,
    pub signer_dev_id: [u8; 16],
    pub revoked_device_ids: Vec<[u8; 16]>,
    pub active_roster: Vec<DevicePublicIdentity>,
    pub wrapped_shares: Vec<WrappedEpochShare>,
    pub signature: Vec<u8>, // 64-byte Ed25519 signature
}

#[derive(Debug, Clone)]
pub struct UnwrappedEpochMaterial {
    pub epoch_key: EpochKey,
    pub next_mailbox_routing_id: [u8; 32],
}

fn wrap_for_recipient(
    vault_anchor_id: &[u8; 32],
    new_epoch: u64,
    recipient_id: &[u8; 16],
    recipient_wrap_pub: &[u8; 32],
    new_epoch_key: &EpochKey,
    next_mailbox_routing_id: &[u8; 32],
) -> CryptoResult<WrappedEpochShare> {
    let mut eph_bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut eph_bytes);
    let eph_secret = X25519StaticSecret::from(eph_bytes);
    eph_bytes.zeroize();
    let eph_pub = X25519PublicKey::from(&eph_secret).to_bytes();
    let shared = eph_secret.diffie_hellman(&X25519PublicKey::from(*recipient_wrap_pub));

    let wrap_key = derive_wrap_key(
        vault_anchor_id,
        new_epoch,
        shared.as_bytes(),
        &eph_pub,
        recipient_wrap_pub,
        recipient_id,
    );

    let mut plain = [0u8; 64];
    plain[..32].copy_from_slice(new_epoch_key.as_bytes());
    plain[32..64].copy_from_slice(next_mailbox_routing_id);

    let aad = build_wrap_aad(vault_anchor_id, new_epoch, recipient_id);
    let cipher = XChaCha20Poly1305::new((&wrap_key).into());
    let nonce = XNonce::from_slice(&[0u8; 24]); // single-use ephemeral DH key -> zero nonce is unique
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: &plain,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::DecryptionFailed)?;
    plain.zeroize();

    Ok(WrappedEpochShare {
        recipient_id: *recipient_id,
        eph_pub,
        ciphertext,
    })
}

fn unwrap_with_secret(
    vault_anchor_id: &[u8; 32],
    new_epoch: u64,
    share: &WrappedEpochShare,
    recipient_secret: &X25519StaticSecret,
) -> CryptoResult<UnwrappedEpochMaterial> {
    let recipient_pub = X25519PublicKey::from(recipient_secret).to_bytes();
    let shared = recipient_secret.diffie_hellman(&X25519PublicKey::from(share.eph_pub));
    let wrap_key = derive_wrap_key(
        vault_anchor_id,
        new_epoch,
        shared.as_bytes(),
        &share.eph_pub,
        &recipient_pub,
        &share.recipient_id,
    );
    let aad = build_wrap_aad(vault_anchor_id, new_epoch, &share.recipient_id);
    let cipher = XChaCha20Poly1305::new((&wrap_key).into());
    let mut plain = cipher
        .decrypt(
            XNonce::from_slice(&[0u8; 24]),
            Payload {
                msg: &share.ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::DecryptionFailed)?;
    if plain.len() != 64 {
        plain.zeroize();
        return Err(CryptoError::MalformedEnvelope);
    }
    let mut ek = [0u8; 32];
    let mut mb = [0u8; 32];
    ek.copy_from_slice(&plain[..32]);
    mb.copy_from_slice(&plain[32..64]);
    plain.zeroize();
    let out = UnwrappedEpochMaterial {
        epoch_key: EpochKey::from_bytes(ek),
        next_mailbox_routing_id: mb,
    };
    ek.zeroize();
    Ok(out)
}

fn derive_wrap_key(
    vault_anchor_id: &[u8; 32],
    new_epoch: u64,
    shared: &[u8; 32],
    eph_pub: &[u8; 32],
    recipient_pub: &[u8; 32],
    recipient_id: &[u8; 16],
) -> [u8; 32] {
    let mut salt = [0u8; 40];
    salt[..32].copy_from_slice(vault_anchor_id);
    salt[32..40].copy_from_slice(&new_epoch.to_be_bytes());
    let hk = Hkdf::<Sha256>::new(Some(&salt), shared);
    let mut info = Vec::with_capacity(10 + 32 + 32 + 16);
    info.extend_from_slice(b"epoch-wrap");
    info.extend_from_slice(eph_pub);
    info.extend_from_slice(recipient_pub);
    info.extend_from_slice(recipient_id);
    let mut key = [0u8; 32];
    hk.expand(&info, &mut key).expect("valid HKDF expand");
    key
}

fn build_wrap_aad(vault_anchor_id: &[u8; 32], new_epoch: u64, recipient_id: &[u8; 16]) -> [u8; 56] {
    let mut aad = [0u8; 56];
    aad[..32].copy_from_slice(vault_anchor_id);
    aad[32..40].copy_from_slice(&new_epoch.to_be_bytes());
    aad[40..56].copy_from_slice(recipient_id);
    aad
}

impl EpochRotationRecord {
    fn canonical_unsigned_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(ROTATION_SIG_DOMAIN);
        buf.extend_from_slice(&self.vault_anchor_id);
        buf.extend_from_slice(&self.prev_epoch.to_be_bytes());
        buf.extend_from_slice(&self.new_epoch.to_be_bytes());
        buf.extend_from_slice(&self.signer_dev_id);
        buf.extend_from_slice(&(self.revoked_device_ids.len() as u32).to_be_bytes());
        for rev in &self.revoked_device_ids {
            buf.extend_from_slice(rev);
        }
        buf.extend_from_slice(&(self.active_roster.len() as u32).to_be_bytes());
        for dev in &self.active_roster {
            buf.extend_from_slice(&dev.device_id);
            buf.extend_from_slice(&dev.sign_pub);
            buf.extend_from_slice(&dev.wrap_pub);
        }
        buf.extend_from_slice(&(self.wrapped_shares.len() as u32).to_be_bytes());
        for s in &self.wrapped_shares {
            buf.extend_from_slice(&s.recipient_id);
            buf.extend_from_slice(&s.eph_pub);
            buf.extend_from_slice(&(s.ciphertext.len() as u32).to_be_bytes());
            buf.extend_from_slice(&s.ciphertext);
        }
        buf
    }

    /// Deterministic hash used for tie-breaking if two surviving devices concurrently rotate `e -> e+1`.
    pub fn tie_break_hash(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.canonical_unsigned_bytes());
        h.update(&self.signature);
        let d = h.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&d);
        out
    }

    pub fn verify_signature(&self, signer_pub: &[u8; 32]) -> CryptoResult<()> {
        let vk = VerifyingKey::from_bytes(signer_pub).map_err(|_| CryptoError::SignatureInvalid)?;
        let sig_bytes: [u8; 64] = self
            .signature
            .as_slice()
            .try_into()
            .map_err(|_| CryptoError::SignatureInvalid)?;
        let sig = Signature::from_bytes(&sig_bytes);
        vk.verify_strict(&self.canonical_unsigned_bytes(), &sig)
            .map_err(|_| CryptoError::SignatureInvalid)
    }
}

/// Creates a signed serverless epoch rotation (`prev_epoch -> prev_epoch + 1`) wrapping the fresh
/// random `EpochKey_{e+1}` and `MailboxRoutingId_{e+1}` to every surviving device AND `recovery_wrap_pub`.
pub fn create_epoch_rotation(
    vault_anchor_id: &[u8; 32],
    prev_epoch: u64,
    signer: &DeviceKeypair,
    surviving_roster: Vec<DevicePublicIdentity>,
    revoked_device_ids: Vec<[u8; 16]>,
    recovery_wrap_pub: &[u8; 32],
) -> CryptoResult<(EpochKey, EpochRotationRecord)> {
    let new_epoch = prev_epoch.saturating_add(1);
    let new_epoch_key = EpochKey::generate();
    let derived = new_epoch_key.derive(vault_anchor_id, new_epoch);

    let mut shares = Vec::with_capacity(surviving_roster.len() + 1);
    for dev in &surviving_roster {
        shares.push(wrap_for_recipient(
            vault_anchor_id,
            new_epoch,
            &dev.device_id,
            &dev.wrap_pub,
            &new_epoch_key,
            &derived.mailbox_routing_id,
        )?);
    }
    // Always wrap to the offline Recovery Key's public key so Recovery Key stays valid across revocations.
    shares.push(wrap_for_recipient(
        vault_anchor_id,
        new_epoch,
        &RECOVERY_RECIPIENT_ID,
        recovery_wrap_pub,
        &new_epoch_key,
        &derived.mailbox_routing_id,
    )?);

    let mut record = EpochRotationRecord {
        vault_anchor_id: *vault_anchor_id,
        prev_epoch,
        new_epoch,
        signer_dev_id: signer.public_identity("").device_id,
        revoked_device_ids,
        active_roster: surviving_roster,
        wrapped_shares: shares,
        signature: Vec::new(),
    };
    let sig = signer
        .signing_key()
        .sign(&record.canonical_unsigned_bytes());
    record.signature = sig.to_bytes().to_vec();
    Ok((new_epoch_key, record))
}

/// Unwraps `EpochKey_{e+1}` and `MailboxRoutingId_{e+1}` for a surviving active device.
pub fn unwrap_epoch_for_device(
    record: &EpochRotationRecord,
    device: &DeviceKeypair,
) -> CryptoResult<UnwrappedEpochMaterial> {
    let dev_id = device.public_identity("").device_id;
    let share = record
        .wrapped_shares
        .iter()
        .find(|s| s.recipient_id == dev_id)
        .ok_or(CryptoError::ShareNotFound)?;
    unwrap_with_secret(
        &record.vault_anchor_id,
        record.new_epoch,
        share,
        &device.wrap_secret(),
    )
}

/// Unwraps `EpochKey_{e+1}` using the offline `SyncRootSecret` (lost-all-devices recovery flow).
pub fn unwrap_epoch_for_recovery(
    record: &EpochRotationRecord,
    root_secret: &SyncRootSecret,
) -> CryptoResult<UnwrappedEpochMaterial> {
    let share = record
        .wrapped_shares
        .iter()
        .find(|s| s.recipient_id == RECOVERY_RECIPIENT_ID)
        .ok_or(CryptoError::ShareNotFound)?;
    let rec_priv = root_secret.derive_recovery_wrap_priv();
    let rec_secret = X25519StaticSecret::from(*rec_priv.as_bytes());
    unwrap_with_secret(
        &record.vault_anchor_id,
        record.new_epoch,
        share,
        &rec_secret,
    )
}

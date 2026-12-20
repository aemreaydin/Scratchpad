use crate::error::{CryptoError, CryptoResult};
use ed25519_dalek::{SigningKey, VerifyingKey};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

type HmacSha256 = Hmac<Sha256>;

const ROOT_HKDF_SALT: &[u8] = b"scratchpad.sync.v1.root";
const DEVICE_ID_DOMAIN: &[u8] = b"scratchpad.sync.v1.device-id";

/// 32-byte zeroized secret container with redacted `Debug` output and no `Copy`/`Display`.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretBytes32([u8; 32]);

impl SecretBytes32 {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn random() -> Self {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for SecretBytes32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretBytes32([REDACTED])")
    }
}

/// Public cryptographic anchors derived from `SyncRootSecret` and stored on every active device.
/// Contains zero secret material; safe to persist in plaintext sync metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootPublicBundle {
    pub vault_anchor_id: [u8; 32],
    pub recovery_wrap_pub: [u8; 32],
    pub recovery_verify_pub: [u8; 32],
}

/// Offline 256-bit root secret. Generated once on vault creation, exported as a Recovery Key
/// (`SPV1-...`), and zeroized from device memory immediately after initial setup.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SyncRootSecret(SecretBytes32);

impl fmt::Debug for SyncRootSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncRootSecret([REDACTED])")
    }
}

impl SyncRootSecret {
    pub fn generate() -> Self {
        Self(SecretBytes32::random())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(SecretBytes32::from_bytes(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    fn hkdf(&self) -> Hkdf<Sha256> {
        Hkdf::<Sha256>::new(Some(ROOT_HKDF_SALT), self.0.as_bytes())
    }

    pub fn derive_vault_anchor_id(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        self.hkdf()
            .expand(b"vault-anchor-id", &mut out)
            .expect("32-byte HKDF expand is valid");
        out
    }

    pub fn derive_recovery_wrap_priv(&self) -> SecretBytes32 {
        let mut out = [0u8; 32];
        self.hkdf()
            .expand(b"recovery-x25519-priv", &mut out)
            .expect("32-byte HKDF expand is valid");
        SecretBytes32::from_bytes(out)
    }

    pub fn derive_recovery_sign_seed(&self) -> SecretBytes32 {
        let mut out = [0u8; 32];
        self.hkdf()
            .expand(b"recovery-ed25519-seed", &mut out)
            .expect("32-byte HKDF expand is valid");
        SecretBytes32::from_bytes(out)
    }

    pub fn derive_public_bundle(&self) -> RootPublicBundle {
        let vault_anchor_id = self.derive_vault_anchor_id();
        let wrap_priv = self.derive_recovery_wrap_priv();
        let x_secret = X25519StaticSecret::from(*wrap_priv.as_bytes());
        let recovery_wrap_pub = X25519PublicKey::from(&x_secret).to_bytes();

        let sign_seed = self.derive_recovery_sign_seed();
        let ed_signing = SigningKey::from_bytes(sign_seed.as_bytes());
        let recovery_verify_pub = ed_signing.verifying_key().to_bytes();

        RootPublicBundle {
            vault_anchor_id,
            recovery_wrap_pub,
            recovery_verify_pub,
        }
    }
}

/// Public identity of a single paired device (persisted in the signed device roster).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicePublicIdentity {
    pub device_id: [u8; 16],
    pub sign_pub: [u8; 32],
    pub wrap_pub: [u8; 32],
    pub label: String,
}

impl DevicePublicIdentity {
    pub fn compute_device_id(sign_pub: &[u8; 32], wrap_pub: &[u8; 32]) -> [u8; 16] {
        let mut hasher = Sha256::new();
        hasher.update(DEVICE_ID_DOMAIN);
        hasher.update(sign_pub);
        hasher.update(wrap_pub);
        let digest = hasher.finalize();
        let mut id = [0u8; 16];
        id.copy_from_slice(&digest[..16]);
        id
    }

    pub fn verify_self_consistency(&self) -> bool {
        Self::compute_device_id(&self.sign_pub, &self.wrap_pub) == self.device_id
            && VerifyingKey::from_bytes(&self.sign_pub).is_ok()
    }
}

/// Per-device Ed25519 + X25519 private keypair bound to the local OS Keychain / DPAPI store.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct DeviceKeypair {
    sign_seed: SecretBytes32,
    wrap_priv: SecretBytes32,
}

impl fmt::Debug for DeviceKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceKeypair([REDACTED])")
    }
}

impl DeviceKeypair {
    pub fn generate() -> Self {
        Self {
            sign_seed: SecretBytes32::random(),
            wrap_priv: SecretBytes32::random(),
        }
    }

    pub fn from_seeds(sign_seed: [u8; 32], wrap_priv: [u8; 32]) -> Self {
        Self {
            sign_seed: SecretBytes32::from_bytes(sign_seed),
            wrap_priv: SecretBytes32::from_bytes(wrap_priv),
        }
    }

    pub fn to_storage_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Vec::with_capacity(64);
        out.extend_from_slice(self.sign_seed.as_bytes());
        out.extend_from_slice(self.wrap_priv.as_bytes());
        Zeroizing::new(out)
    }

    pub fn from_storage_bytes(bytes: &[u8]) -> CryptoResult<Self> {
        if bytes.len() != 64 {
            return Err(CryptoError::InvalidKeyLength);
        }
        let mut sign_seed = [0u8; 32];
        let mut wrap_priv = [0u8; 32];
        sign_seed.copy_from_slice(&bytes[..32]);
        wrap_priv.copy_from_slice(&bytes[32..64]);
        let kp = Self::from_seeds(sign_seed, wrap_priv);
        sign_seed.zeroize();
        wrap_priv.zeroize();
        Ok(kp)
    }

    pub fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(self.sign_seed.as_bytes())
    }

    pub fn wrap_secret(&self) -> X25519StaticSecret {
        X25519StaticSecret::from(*self.wrap_priv.as_bytes())
    }

    pub fn public_identity(&self, label: impl Into<String>) -> DevicePublicIdentity {
        let sign_pub = self.signing_key().verifying_key().to_bytes();
        let wrap_pub = X25519PublicKey::from(&self.wrap_secret()).to_bytes();
        let device_id = DevicePublicIdentity::compute_device_id(&sign_pub, &wrap_pub);
        DevicePublicIdentity {
            device_id,
            sign_pub,
            wrap_pub,
            label: label.into(),
        }
    }
}

/// Rotatable 256-bit epoch key (`epoch >= 1`). Replaced on every device revocation.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct EpochKey(SecretBytes32);

impl fmt::Debug for EpochKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EpochKey([REDACTED])")
    }
}

impl EpochKey {
    pub fn generate() -> Self {
        Self(SecretBytes32::random())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(SecretBytes32::from_bytes(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    pub fn derive(&self, vault_anchor_id: &[u8; 32], epoch: u64) -> EpochDerivedKeys {
        let mut salt = [0u8; 40];
        salt[..32].copy_from_slice(vault_anchor_id);
        salt[32..40].copy_from_slice(&epoch.to_be_bytes());
        let hk = Hkdf::<Sha256>::new(Some(&salt), self.0.as_bytes());

        let mut prk_material = [0u8; 32];
        hk.expand(b"epoch-prk-subkey", &mut prk_material)
            .expect("valid HKDF expand");
        let mut mailbox_routing_id = [0u8; 32];
        hk.expand(b"relay-mailbox-id", &mut mailbox_routing_id)
            .expect("valid HKDF expand");
        let mut relay_auth_seed = [0u8; 32];
        hk.expand(b"relay-write-ed25519", &mut relay_auth_seed)
            .expect("valid HKDF expand");
        let mut manifest_key = [0u8; 32];
        hk.expand(b"manifest-aead-key", &mut manifest_key)
            .expect("valid HKDF expand");
        let mut hedge_key = [0u8; 32];
        hk.expand(b"nonce-hedge-key", &mut hedge_key)
            .expect("valid HKDF expand");

        EpochDerivedKeys {
            epoch,
            epoch_prk: SecretBytes32::from_bytes(prk_material),
            mailbox_routing_id,
            relay_auth_seed: SecretBytes32::from_bytes(relay_auth_seed),
            manifest_key: SecretBytes32::from_bytes(manifest_key),
            hedge_key: SecretBytes32::from_bytes(hedge_key),
        }
    }
}

/// Domain-separated subkeys derived from `(VaultAnchorId, epoch, EpochKey_e)`.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct EpochDerivedKeys {
    #[zeroize(skip)]
    pub epoch: u64,
    epoch_prk: SecretBytes32,
    #[zeroize(skip)]
    pub mailbox_routing_id: [u8; 32],
    pub relay_auth_seed: SecretBytes32,
    pub manifest_key: SecretBytes32,
    pub hedge_key: SecretBytes32,
}

impl fmt::Debug for EpochDerivedKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EpochDerivedKeys")
            .field("epoch", &self.epoch)
            .field("keys", &"[REDACTED]")
            .finish()
    }
}

impl EpochDerivedKeys {
    /// Derives a unique per-object XChaCha20-Poly1305 encryption key and 32-byte key-commitment tag.
    pub fn derive_object_keys(
        &self,
        obj_id: &[u8; 16],
        obj_salt: &[u8; 16],
    ) -> (SecretBytes32, [u8; 32]) {
        let hk = Hkdf::<Sha256>::new(Some(obj_salt), self.epoch_prk.as_bytes());
        let mut aead_info = [0u8; 8 + 16 + 16];
        aead_info[..8].copy_from_slice(b"obj-aead");
        aead_info[8..24].copy_from_slice(obj_id);
        aead_info[24..40].copy_from_slice(obj_salt);
        let mut obj_key = [0u8; 32];
        hk.expand(&aead_info, &mut obj_key)
            .expect("valid HKDF expand");

        let mut commit_info = [0u8; 10 + 16 + 16];
        commit_info[..10].copy_from_slice(b"obj-commit");
        commit_info[10..26].copy_from_slice(obj_id);
        commit_info[26..42].copy_from_slice(obj_salt);
        let mut commit_tag = [0u8; 32];
        hk.expand(&commit_info, &mut commit_tag)
            .expect("valid HKDF expand");

        (SecretBytes32::from_bytes(obj_key), commit_tag)
    }

    /// Computes a hedged 192-bit nonce mixing fresh OS CSPRNG bytes with `(device_id, seq, aad, plaintext)`
    /// for SIV-like resilience against VM snapshot rollback or degraded RNG states.
    pub fn derive_hedged_nonce(
        &self,
        device_id: &[u8; 16],
        seq: u64,
        aad: &[u8],
        plaintext: &[u8],
    ) -> [u8; 24] {
        let mut rnd = [0u8; 16];
        rand::rng().fill_bytes(&mut rnd);
        self.derive_hedged_nonce_with_entropy(device_id, seq, &rnd, aad, plaintext)
    }

    pub(crate) fn derive_hedged_nonce_with_entropy(
        &self,
        device_id: &[u8; 16],
        seq: u64,
        entropy16: &[u8; 16],
        aad: &[u8],
        plaintext: &[u8],
    ) -> [u8; 24] {
        let aad_hash = Sha256::digest(aad);
        let pt_hash = Sha256::digest(plaintext);
        let mut mac = <HmacSha256 as KeyInit>::new_from_slice(self.hedge_key.as_bytes())
            .expect("HMAC accepts 32-byte key");
        mac.update(b"nonce");
        mac.update(device_id);
        mac.update(&seq.to_be_bytes());
        mac.update(entropy16);
        mac.update(&aad_hash);
        mac.update(&pt_hash);
        let digest = mac.finalize().into_bytes();
        let mut nonce = [0u8; 24];
        nonce.copy_from_slice(&digest[..24]);
        nonce
    }
}

pub mod envelope;
pub mod error;
pub mod keys;
pub mod padme;
pub mod revocation;

pub use envelope::{
    ENVELOPE_HEADER_LEN, ENVELOPE_SIGNATURE_LEN, ENVELOPE_VERSION, EnvelopeHeader, EnvelopeType,
    MAX_CIPHERTEXT_BYTES, MAX_PLAINTEXT_BYTES, OpenedEnvelope, open_envelope, seal_envelope,
};
pub use error::{CryptoError, CryptoResult};
pub use keys::{
    DeviceKeypair, DevicePublicIdentity, EpochDerivedKeys, EpochKey, RootPublicBundle,
    SecretBytes32, SyncRootSecret,
};
pub use padme::{PADME_MIN_BYTES, pad_payload, padme_padded_len, unpad_payload};
pub use recovery::{decode_recovery_key, encode_recovery_key};
pub use revocation::{
    EpochRotationRecord, RECOVERY_RECIPIENT_ID, UnwrappedEpochMaterial, WrappedEpochShare,
    create_epoch_rotation, unwrap_epoch_for_device, unwrap_epoch_for_recovery,
};

pub mod recovery;

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn recovery_key_roundtrip_tolerates_case_and_aliases_and_rejects_typos() {
        let root = SyncRootSecret::generate();
        let encoded = encode_recovery_key(&root);
        assert!(encoded.starts_with("SPV1-"));
        let decoded = decode_recovery_key(&encoded).unwrap();
        assert_eq!(decoded.as_bytes(), root.as_bytes());

        // Lowercase + whitespace + Crockford ambiguity aliases (`o`->`0`, `l`->`1`)
        let aliased = encoded.to_lowercase().replace('-', " ").replace('0', "o");
        let decoded2 = decode_recovery_key(&aliased).unwrap();
        assert_eq!(decoded2.as_bytes(), root.as_bytes());

        // Single-character flip must fail checksum
        let mut chars: Vec<char> = encoded.chars().collect();
        let last = chars.len() - 1;
        chars[last] = if chars[last] == 'A' { 'B' } else { 'A' };
        let tampered: String = chars.into_iter().collect();
        assert!(decode_recovery_key(&tampered).is_err());
    }

    #[test]
    fn envelope_seal_open_tamper_rollback_and_revocation_flow() {
        let root = SyncRootSecret::generate();
        let pub_bundle = root.derive_public_bundle();
        let dev_a = DeviceKeypair::generate();
        let dev_b = DeviceKeypair::generate();
        let dev_stolen = DeviceKeypair::generate();
        let id_a = dev_a.public_identity("MacBook");
        let id_b = dev_b.public_identity("Desktop");
        let id_stolen = dev_stolen.public_identity("Lost Laptop");

        let epoch1 = EpochKey::generate();
        let e1_keys = epoch1.derive(&pub_bundle.vault_anchor_id, 1);

        let sealed = seal_envelope(
            EnvelopeType::Delta,
            &pub_bundle.vault_anchor_id,
            &e1_keys,
            &dev_a,
            1,
            b"# Secret note\nBuy oat milk",
        )
        .unwrap();

        // Padmé 4 KiB floor hides exact small-note size
        assert!(
            sealed.len() >= ENVELOPE_HEADER_LEN + PADME_MIN_BYTES + 16 + ENVELOPE_SIGNATURE_LEN
        );

        let opened = open_envelope(&sealed, &pub_bundle.vault_anchor_id, 1, &e1_keys, |id| {
            (*id == id_a.device_id).then_some(id_a.sign_pub)
        })
        .unwrap();
        assert_eq!(opened.plaintext, b"# Secret note\nBuy oat milk");

        // Bit-flip in ciphertext must fail signature verification BEFORE decryption
        let mut flipped = sealed.clone();
        flipped[ENVELOPE_HEADER_LEN + 5] ^= 0x01;
        assert_eq!(
            open_envelope(&flipped, &pub_bundle.vault_anchor_id, 1, &e1_keys, |id| {
                (*id == id_a.device_id).then_some(id_a.sign_pub)
            }),
            Err(CryptoError::SignatureInvalid)
        );

        // Epoch rollback must be rejected
        assert!(matches!(
            open_envelope(&sealed, &pub_bundle.vault_anchor_id, 2, &e1_keys, |id| {
                (*id == id_a.device_id).then_some(id_a.sign_pub)
            }),
            Err(CryptoError::EpochRollback { .. })
        ));

        // Serverless revocation: A rotates epoch 1 -> 2, excluding dev_stolen
        let (epoch2, rot_record) = create_epoch_rotation(
            &pub_bundle.vault_anchor_id,
            1,
            &dev_a,
            vec![id_a.clone(), id_b.clone()],
            vec![id_stolen.device_id],
            &pub_bundle.recovery_wrap_pub,
        )
        .unwrap();
        rot_record.verify_signature(&id_a.sign_pub).unwrap();

        // Surviving device B unwraps epoch 2 + new mailbox ID
        let b_unwrapped = unwrap_epoch_for_device(&rot_record, &dev_b).unwrap();
        assert_eq!(b_unwrapped.epoch_key.as_bytes(), epoch2.as_bytes());
        assert_ne!(
            b_unwrapped.next_mailbox_routing_id,
            e1_keys.mailbox_routing_id
        );

        // Offline Recovery Key ALSO unwraps epoch 2 without Device A ever holding SyncRootSecret!
        let rec_unwrapped = unwrap_epoch_for_recovery(&rot_record, &root).unwrap();
        assert_eq!(rec_unwrapped.epoch_key.as_bytes(), epoch2.as_bytes());

        // Stolen device cannot unwrap epoch 2
        assert!(matches!(
            unwrap_epoch_for_device(&rot_record, &dev_stolen),
            Err(CryptoError::ShareNotFound)
        ));

        // Debug output never leaks key bytes
        assert_eq!(format!("{root:?}"), "SyncRootSecret([REDACTED])");
        assert_eq!(format!("{dev_a:?}"), "DeviceKeypair([REDACTED])");
        assert_eq!(format!("{epoch1:?}"), "EpochKey([REDACTED])");
    }

    #[test]
    fn hedged_nonce_differs_on_different_plaintext_even_with_identical_rng() {
        let root = SyncRootSecret::generate();
        let anchor = root.derive_vault_anchor_id();
        let ek = EpochKey::generate().derive(&anchor, 1);
        let dev = [7u8; 16];
        let fixed_rng = [0xAA; 16];
        let n1 = ek.derive_hedged_nonce_with_entropy(&dev, 1, &fixed_rng, b"aad", b"plain-A");
        let n2 = ek.derive_hedged_nonce_with_entropy(&dev, 1, &fixed_rng, b"aad", b"plain-B");
        assert_ne!(n1, n2);
    }

    proptest! {
        #[test]
        fn padme_roundtrip_and_overhead_bound(data in proptest::collection::vec(any::<u8>(), 0..32_768)) {
            let padded = pad_payload(&data, MAX_PLAINTEXT_BYTES).unwrap();
            prop_assert!(padded.len() >= PADME_MIN_BYTES);
            if data.len() + 4 > PADME_MIN_BYTES {
                // Padmé guarantees <= 12% overhead above minimum floor
                prop_assert!(padded.len() * 100 <= (data.len() + 4) * 113);
            }
            let unpadded = unpad_payload(&padded, MAX_PLAINTEXT_BYTES).unwrap();
            prop_assert_eq!(unpadded, data);
        }
    }
}

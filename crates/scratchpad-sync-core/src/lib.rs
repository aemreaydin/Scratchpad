pub mod crdt;
pub mod engine;
pub mod error;
pub mod merge;
pub mod transport;

pub use crdt::{
    CommitHash, DerivedConflictTab, DeviceId, DocCommit, LamportClock, Lww, PeerWatermark,
    ReplicatedPayload, SYNC_SCHEMA_VERSION, SyncedTabMeta, TabTombstone, WorkspaceCrdtState,
    fractional_midpoint, hex_encode,
};
pub use engine::{
    KeyStorage, ReconcileOutcome, SyncConfig, SyncEngine, SyncHealth, SyncStatusSnapshot,
    is_legacy_sequential_tab_id,
};
pub use error::{SyncError, SyncResult};
pub use merge::{MergeOutcome, make_conflict_tab_id, merge_markdown_3way};
pub use transport::{
    CoordinatedIo, DefaultCoordinatedIo, DeviceEnrollmentRecord, EnvelopeDescriptor,
    FsSyncTransport, SyncTransport, VAULT_MARKER_FILENAME, VaultMarker,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MemSecretStore(Mutex<HashMap<String, Vec<u8>>>);

    impl KeyStorage for MemSecretStore {
        fn get_secret(&self, account: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self.0.lock().unwrap().get(account).cloned())
        }
        fn set_secret(&self, account: &str, secret: &[u8]) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert(account.to_owned(), secret.to_vec());
            Ok(())
        }
        fn delete_secret(&self, account: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(account);
            Ok(())
        }
    }

    #[test]
    fn two_devices_encrypted_folder_sync_rekey_merge_and_revocation_e2e() {
        let shared_folder = tempfile::tempdir().unwrap();
        let dev_a_dir = tempfile::tempdir().unwrap();
        let dev_b_dir = tempfile::tempdir().unwrap();
        let dev_c_dir = tempfile::tempdir().unwrap();

        let sec_a = Arc::new(MemSecretStore::default());
        let sec_b = Arc::new(MemSecretStore::default());
        let sec_c = Arc::new(MemSecretStore::default());

        // 1. Device A initializes encrypted vault with a tab
        let mut a = SyncEngine::open(dev_a_dir.path(), sec_a, None).unwrap();
        let tab_a_id = scratchpad_storage::generate_ulid_tab_id();
        let recovery_key = a
            .init_new_vault(
                shared_folder.path().to_path_buf(),
                true,
                &[(
                    tab_a_id.clone(),
                    Some("Sprint".into()),
                    "# Sprint\n- [ ] Ship Phase 1\nNotes".into(),
                )],
            )
            .unwrap()
            .expect("encrypted vault returns one-time recovery key");
        assert!(recovery_key.starts_with("SPV1-"));

        // 2. Device B joins with Recovery Key while holding a pre-existing legacy `tab-1`!
        let mut b = SyncEngine::open(dev_b_dir.path(), sec_b, None).unwrap();
        let join_b = b
            .join_existing_vault(
                shared_folder.path().to_path_buf(),
                Some(&recovery_key),
                &[(
                    "tab-1".into(),
                    Some("Local Old".into()),
                    "Pre-existing note on B".into(),
                )],
            )
            .unwrap();
        // Legacy `tab-1` was re-keyed to a fresh ULID and both tabs survived!
        assert_eq!(join_b.rekeyed_legacy_tabs.len(), 1);
        assert_eq!(join_b.tabs.len(), 2);

        // 3. Offline concurrent edits on A and B:
        //    A edits prose ("Notes" -> "Notes from A"), B toggles checklist ("- [ ] Ship Phase 1" -> "- [x] Ship Phase 1").
        let mut a_tabs = a
            .sync_cycle(&[(
                tab_a_id.clone(),
                Some("Sprint".into()),
                "# Sprint\n- [ ] Ship Phase 1\nNotes".into(),
            )])
            .unwrap()
            .tabs;
        assert_eq!(a_tabs.len(), 2);

        // Mutate Sprint on A
        for t in &mut a_tabs {
            if t.0 == tab_a_id {
                t.2 = "# Sprint\n- [ ] Ship Phase 1\nNotes from A".into();
            }
        }
        // Mutate Sprint on B offline
        let mut b_tabs = join_b.tabs.clone();
        for t in &mut b_tabs {
            if t.0 == tab_a_id {
                t.2 = "# Sprint\n- [x] Ship Phase 1\nNotes".into();
            }
        }

        // Push independently (non-overlapping uptime!)
        let _ = a.sync_cycle(&a_tabs).unwrap();
        let out_b = b.sync_cycle(&b_tabs).unwrap();
        let out_a = a.sync_cycle(&a_tabs).unwrap();

        assert_eq!(out_a.tabs, out_b.tabs);
        let merged_sprint = out_a.tabs.iter().find(|t| t.0 == tab_a_id).unwrap();
        assert_eq!(
            merged_sprint.2,
            "# Sprint\n- [x] Ship Phase 1\nNotes from A"
        );

        // 4. Device C joins, then A revokes Device C (epoch 1 -> 2).
        let mut c = SyncEngine::open(dev_c_dir.path(), sec_c, None).unwrap();
        let _ = c
            .join_existing_vault(shared_folder.path().to_path_buf(), Some(&recovery_key), &[])
            .unwrap();
        // Sync A so A sees C's enrollment, then revoke C!
        let out_a2 = a.sync_cycle(&out_a.tabs).unwrap();
        let c_dev_id = c.local_device_identity().device_id;
        let new_epoch = a.revoke_device(c_dev_id).unwrap();
        assert_eq!(new_epoch, 2);

        // Surviving device B picks up epoch 2 automatically via its wrapped share!
        let mut a_post_rev = out_a2.tabs.clone();
        a_post_rev[0].2.push_str("\nPost-revocation secret");
        let _ = a.sync_cycle(&a_post_rev).unwrap();
        let b_post_rev = b.sync_cycle(&out_b.tabs).unwrap();
        assert_eq!(b.config().current_epoch, 2);
        assert!(b_post_rev.tabs[0].2.contains("Post-revocation secret"));

        // Revoked device C CANNOT unwrap epoch 2 or read post-revocation edits!
        let c_post_rev = c.sync_cycle(&out_b.tabs).unwrap();
        assert_eq!(c.config().current_epoch, 1);
        assert!(!c_post_rev.tabs[0].2.contains("Post-revocation secret"));
    }

    #[test]
    fn unencrypted_folder_mode_roundtrips_without_recovery_key() {
        let shared = tempfile::tempdir().unwrap();
        let d1 = tempfile::tempdir().unwrap();
        let d2 = tempfile::tempdir().unwrap();
        let mut a = SyncEngine::open(d1.path(), Arc::new(MemSecretStore::default()), None).unwrap();
        let mut b = SyncEngine::open(d2.path(), Arc::new(MemSecretStore::default()), None).unwrap();

        let tid = scratchpad_storage::generate_ulid_tab_id();
        let rec = a
            .init_new_vault(
                shared.path().to_path_buf(),
                false,
                &[(tid.clone(), Some("Plain".into()), "Hello plain sync".into())],
            )
            .unwrap();
        assert!(rec.is_none());

        let joined = b
            .join_existing_vault(shared.path().to_path_buf(), None, &[])
            .unwrap();
        assert_eq!(joined.tabs.len(), 1);
        assert_eq!(joined.tabs[0].0, tid);
        assert_eq!(joined.tabs[0].2, "Hello plain sync");
    }
}

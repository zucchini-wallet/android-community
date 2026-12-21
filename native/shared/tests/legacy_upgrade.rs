//! Immutable snapshots captured before the NU7 change, with a public test mnemonic.
use serde_json::{Value, json};
use zucchini_wallet_browser_db::BrowserWalletDb;
use zucchini_wallet_core::Network;
use zucchini_wallet_vault::RecoverySeedVault;

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn call(request: Value) -> Value {
    serde_json::from_str(&zucchini_native::call_json(&request.to_string())).unwrap()
}

#[test]
fn old_native_snapshots_keep_identity_metadata_and_authenticated_generation() {
    let expected: Value =
        serde_json::from_str(include_str!("fixtures/native-alpha24/identities.json")).unwrap();
    let vault = RecoverySeedVault::from_mnemonic(WORDS, "").unwrap();
    for (network, name, bytes) in [
        (
            Network::Mainnet,
            "mainnet",
            include_bytes!("fixtures/native-alpha24/mainnet.zdb").as_slice(),
        ),
        (
            Network::Testnet,
            "testnet",
            include_bytes!("fixtures/native-alpha24/testnet.zdb").as_slice(),
        ),
    ] {
        let saved = vault
            .decrypt_zcash_database_snapshot(network, 0, bytes)
            .unwrap();
        assert_eq!(saved.generation, 17);
        let mut database = BrowserWalletDb::restore(network, &saved.database).unwrap();
        let account = vault.zcash_account(network, 0).unwrap();
        assert_eq!(account.unified_address, expected[name]["address"]);
        assert_eq!(account.sapling_address, expected[name]["sapling"]);
        assert_eq!(account.transparent_address, expected[name]["transparent"]);
        assert_eq!(
            vault.export_zcash_incoming_viewing_key(network, 0).unwrap(),
            expected[name]["incomingViewingKey"]
        );
        assert_eq!(
            vault.evm_account(0).unwrap().address,
            expected[name]["base"]
        );
        assert_eq!(
            vault.solana_account(0).unwrap().address,
            expected[name]["solana"]
        );
        for (key, value) in expected[name]["metadata"].as_object().unwrap() {
            assert_eq!(
                database.native_metadata(key).unwrap().as_deref(),
                value.as_str()
            );
        }
        // A new generation remains readable without resetting metadata or original ciphertext.
        let original = bytes.to_vec();
        let updated = vault
            .encrypt_zcash_database_snapshot(
                zucchini_wallet_vault::ZcashDatabaseSnapshotMetadata {
                    network,
                    account_index: 0,
                    generation: 18,
                    fully_scanned_height: None,
                },
                &database.snapshot().unwrap(),
                &[0x54; 12],
            )
            .unwrap();
        assert_eq!(
            vault
                .decrypt_zcash_database_snapshot(network, 0, &updated)
                .unwrap()
                .generation,
            18
        );
        assert_eq!(bytes, original);
        assert!(
            vault
                .decrypt_zcash_database_snapshot(
                    if network == Network::Mainnet {
                        Network::Testnet
                    } else {
                        Network::Mainnet
                    },
                    0,
                    bytes,
                )
                .is_err()
        );
    }
}

#[test]
fn old_native_funded_snapshot_keeps_pending_canonical_bytes_and_recovery_state() {
    let bytes = include_bytes!("fixtures/native-alpha24/testnet-funded.zdb");
    let txid = include_str!("fixtures/native-alpha24/testnet-pending.txid");
    let raw = include_bytes!("fixtures/native-alpha24/testnet-pending.tx");
    let vault = RecoverySeedVault::from_mnemonic(WORDS, "").unwrap();
    let saved = vault
        .decrypt_zcash_database_snapshot(Network::Testnet, 0, bytes)
        .unwrap();
    assert_eq!(saved.generation, 18);
    assert_eq!(saved.fully_scanned_height, Some(4_134_001));
    let database = BrowserWalletDb::restore(Network::Testnet, &saved.database).unwrap();
    assert_eq!(database.transaction_bytes(txid).unwrap(), raw.as_slice());
    assert_eq!(
        database
            .native_metadata("submission_status")
            .unwrap()
            .as_deref(),
        Some("submission_unknown")
    );
    assert_eq!(
        database
            .native_metadata("last_submission")
            .unwrap()
            .as_deref(),
        Some(txid)
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("old-wallet.zdb");
    std::fs::write(&path, bytes).unwrap();
    for _ in 0..2 {
        let opened = call(
            json!({"operation":"import","network":"testnet","mnemonic":WORDS,"databasePath":path}),
        );
        assert_eq!(opened["ok"], true, "{opened}");
        let id = &opened["result"]["sessionId"];
        let status = call(json!({"operation":"status","sessionId":id}));
        assert_eq!(status["result"]["lastSubmissionTxid"], txid);
        assert_eq!(
            status["result"]["lastSubmissionStatus"],
            "submission_unknown"
        );
        assert_eq!(
            status["result"]["lastSubmissionContext"]["orderId"],
            "old-swap"
        );
        assert!(
            status["result"]["transactions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tx| tx["txid"] == txid)
        );
        assert_eq!(call(json!({"operation":"lock","sessionId":id}))["ok"], true);
    }
    let saved = vault
        .decrypt_zcash_database_snapshot(Network::Testnet, 0, &std::fs::read(path).unwrap())
        .unwrap();
    let reopened = BrowserWalletDb::restore(Network::Testnet, &saved.database).unwrap();
    assert_eq!(reopened.transaction_bytes(txid).unwrap(), raw.as_slice());
}

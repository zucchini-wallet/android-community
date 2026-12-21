use zcash_primitives::transaction::{Transaction, TxVersion};
use zcash_protocol::consensus::BranchId;
use zucchini_wallet_core::Network;

#[test]
fn reads_official_nu8_testnet_activation_coinbase() {
    const HEIGHT: u32 = 4_726_000;
    let branch_id = Network::Testnet.consensus_branch_id(HEIGHT);
    assert_eq!(Network::Testnet.consensus_branch_id(HEIGHT - 1), 0x7719_0ad9);
    assert_eq!(branch_id, 0x42e1_3092);
    let branch = BranchId::try_from(branch_id).unwrap();
    // Coinbase of 0000192b58c1243a6fc53a41732593296ceee18de4923a0c354697acbad04b6d.
    let raw = include_bytes!("fixtures/nu8-testnet-activation.tx");
    let mut input = raw.as_slice();
    let transaction = Transaction::read(&mut input, branch).unwrap();
    assert!(input.is_empty());
    assert_eq!(transaction.version(), TxVersion::V7);
    assert_eq!(transaction.consensus_branch_id(), branch);
    assert_eq!(transaction.txid().to_string(), "2cfcd2419b313a995b9200b4842ae35c8845213322ad461f89a2769ebcf85248");
}

#[test]
fn receives_chromium_generated_nu8_ironwood_payment() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::Value;
    use zucchini_wallet_browser_db::BrowserWalletDb;
    use zucchini_wallet_vault::RecoverySeedVault;

    // Only the public BIP39 vector is used. The transaction spends a synthetic Orchard note.
    const VECTOR: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let fixture: Value = serde_json::from_str(include_str!("fixtures/browser-nu8-receive.json")).unwrap();
    let bytes = |field: &str| STANDARD.decode(fixture[field].as_str().unwrap()).unwrap();
    let key = RecoverySeedVault::from_mnemonic(VECTOR, "independent recipient fixture")
        .unwrap().zcash_unified_full_viewing_key(Network::Testnet, 0).unwrap();
    let checkpoint = bytes("recipientCheckpoint");
    let mut wallet = BrowserWalletDb::create(Network::Testnet).unwrap();
    wallet.ensure_account("Offline recipient", &key, &checkpoint).unwrap();
    let received = wallet.scan_compact_blocks(&checkpoint, &[bytes("settlementBlock")]).unwrap();
    let height = u32::try_from(fixture["minedHeight"].as_u64().unwrap()).unwrap();
    let txid = fixture["txid"].as_str().unwrap();
    assert_eq!(received.ironwood_balance_zatoshis, 100_000);
    wallet.enhance_transaction(txid, height, &bytes("rawTransaction")).unwrap();
    let tx = wallet.native_transaction_detail(txid).unwrap().unwrap();
    assert_eq!(tx.total_received_zatoshis, 100_000);
    assert_eq!(tx.mined_height, Some(4_726_013));
    assert_eq!(tx.received_memos, ["browser shielded receive"]);
}

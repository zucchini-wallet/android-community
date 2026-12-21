//! Public cross-client vectors only: verify the existing vendored derivation,
//! without adding an Intents key, changing the native ABI, or sending requests.
use serde_json::Value;
use zucchini_wallet_vault::RecoverySeedVault;

#[test]
fn existing_native_vault_matches_shared_intents_identity_vectors() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/near-intents-identity-v1.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let vault = RecoverySeedVault::from_mnemonic(
            case["mnemonic"].as_str().unwrap(),
            case["passphrase"].as_str().unwrap(),
        )
        .unwrap();
        let account = vault.evm_account(0).unwrap();
        assert_eq!(
            account.address.to_lowercase(),
            case["identity"]["accountId"]
        );
        assert_eq!(account.derivation_path, fixture["derivationPath"]);
        assert_eq!(
            account.address.to_lowercase(),
            case["identity"]["signer"]["address"]
        );
        // This fixed public-fixture message cannot authorize an intent/payment.
        // It checks compatibility of the existing signer without exposing it in UI.
        let signature = vault
            .sign_evm_personal_message(0, fixture["ownershipMessage"].as_str().unwrap().as_bytes())
            .unwrap();
        let encoded = format!(
            "0x{}",
            signature
                .as_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        assert_eq!(encoded, case["ownershipSignature"]);
    }
}

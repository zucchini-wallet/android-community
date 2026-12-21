//! Public fixture wallets in disposable directories only; no RPC or broadcast.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::Path;
const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const ACCOUNT: &str = "0x9858effd232b4033e47d90003d41ec34ecaeda94";
fn call(value: Value) -> Value {
    serde_json::from_str(&call_json(&value.to_string())).unwrap()
}
fn open(directory: &Path, network: &str, words: &str) -> String {
    let value = call(
        json!({"operation":"import","network":network,"mnemonic":words,"databasePath":directory.join(format!("{network}-0123456789abcdef.wallet"))}),
    );
    assert_eq!(value["ok"], true, "{value}");
    value["result"]["sessionId"].as_str().unwrap().into()
}
fn close(id: &str) {
    assert_eq!(call(json!({"operation":"lock","sessionId":id}))["ok"], true);
}
fn setup(id: &str, operation: &str, discriminator: u8) -> Value {
    setup_at(
        id,
        operation,
        discriminator,
        "https://api.zucchinifi.xyz/v1/",
    )
}
fn setup_at(id: &str, operation: &str, discriminator: u8, gateway: &str) -> Value {
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 300;
    let deadline = chrono::DateTime::from_timestamp(expiry, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut bytes = [discriminator; 32];
    bytes[..4].copy_from_slice(&[0x25, 0x28, 0x12, 0xb3]);
    let nonce = STANDARD.encode(bytes);
    let payload = json!({"signer_id":ACCOUNT,"verifying_contract":"intents.near","deadline":deadline,"nonce":nonce,"intents":[{"intent":"transfer","receiver_id":"recipient.near","tokens":{"nep141:usdc.near":"1000000"}}]}).to_string();
    let authorization = json!({"version":1,"requestId":operation,"standard":"erc191","payload":payload,"receiverId":"recipient.near","tokenId":"nep141:usdc.near","amount":"1000000","nonce":nonce,"deadline":deadline,"currentSalt":"252812b3"});
    let public_vault = RecoverySeedVault::from_mnemonic(WORDS, "").unwrap();
    let pending = public_vault
        .prepare_near_intents_transfer(&authorization.to_string(), (expiry - 300) as u64)
        .unwrap();
    let wrapper = json!({"gatewayOrigin":gateway,"operation":{"version":1,"operationId":operation,"accountId":ACCOUNT,"kind":"pay","mode":"execution","state":"PREPARED","request":{"operationId":operation,"accountId":ACCOUNT,"mode":"execution","kind":"pay","originAssetId":"nep141:usdc.near"},"quote":{"depositAddress":"recipient.near","amountInAtomic":"1000000","deadline":deadline,"paymentDeadline":deadline},"authorization":authorization,"createdAtEpochSeconds":expiry-300,"updatedAtEpochSeconds":expiry-300,"evidence":{"safeToRetry":false,"intentHash":pending.intent_hash()}}});
    let saved =
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}));
    assert_eq!(saved["ok"], true, "{saved}");
    authorization
}
fn journal_signer(value: Value) -> Value {
    let request: Request = serde_json::from_value(value).unwrap();
    let mut all = sessions().lock().unwrap();
    let Some(session) = request.session_id.as_deref().and_then(|id| all.get_mut(id)) else {
        return json!({"ok":false,"error":{"code":"locked"}});
    };
    match intents::exercise_journal_signer_for_test(&request, session) {
        Ok(result) => json!({"ok":true,"result":result}),
        Err(Failure(code, message)) => json!({"ok":false,"error":{"code":code,"message":message}}),
    }
}
fn prepare(id: &str, authorization: &Value) -> Value {
    journal_signer(
        json!({"operation":"prepareIntentsTransfer","sessionId":id,"value":authorization.to_string()}),
    )
}
fn sign(id: &str, operation: &str) -> Value {
    journal_signer(
        json!({"operation":"authorizeIntentsTransfer","sessionId":id,"proposalId":operation,"confirm":true,"message":"252812b3"}),
    )
}
#[test]
fn intents_signature_is_durable_across_networks_and_locks_and_blocks_duplicates() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let file = directory.path().join("testnet-0123456789abcdef.wallet");
    let before = fs::read(&file).unwrap();
    let authorization = setup(&id, "public-payment-1", 1);
    assert_eq!(prepare(&id, &authorization)["ok"], true);
    let signed = sign(&id, "public-payment-1");
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(
        fs::read(&file).unwrap(),
        before,
        "Intents must not mutate Zcash storage"
    );
    assert_eq!(
        prepare(&id, &authorization)["error"]["code"],
        "intents_recovery_required"
    );
    assert_eq!(
        call(json!({"operation":"removeIntentsJournal","sessionId":id}))["error"]["code"],
        "intents_recovery_required"
    );
    close(&id);
    assert_eq!(
        sign(&id, "public-payment-1")["ok"],
        false,
        "Locked session cannot sign"
    );
    let next = open(directory.path(), "mainnet", WORDS);
    let recovered = call(
        json!({"operation":"readIntentsAuthorization","sessionId":next,"proposalId":"public-payment-1"}),
    );
    assert_eq!(
        recovered["result"]["authorization"], signed["result"],
        "Recovery returns original signature bytes"
    );
    let second = setup(&next, "public-payment-2", 2);
    assert_eq!(
        prepare(&next, &second)["error"]["code"],
        "intents_recovery_required"
    );
    assert_eq!(
        call(json!({"operation":"preflightRemoval","sessionId":next}))["error"]["code"],
        "intents_recovery_required"
    );
    let all = sessions().lock().unwrap();
    let s = all.get(&next).unwrap();
    let path = intents_journal::path(s).unwrap();
    let encrypted = fs::read(path).unwrap();
    assert!(!String::from_utf8_lossy(&encrypted).contains("recipient.near"));
    assert!(
        !String::from_utf8_lossy(&encrypted).contains(
            signed["result"]["signedData"]["signature"]
                .as_str()
                .unwrap()
        )
    );
    drop(all);
    close(&next);
}
#[test]
fn intents_rejects_cross_wallet_tamper_namespace_and_concurrent_writer() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    setup(&id, "public-payment", 1);
    let mut all = sessions().lock().unwrap();
    let session = all.get_mut(&id).unwrap();
    let path = intents_journal::path(session).unwrap();
    let encrypted = fs::read(&path).unwrap();
    let held = intents_journal::LockedJournal::open(session).unwrap();
    assert_eq!(
        intents_journal::LockedJournal::open(session)
            .err()
            .unwrap()
            .0,
        "intents_busy"
    );
    drop(held);
    let other = RecoverySeedVault::from_mnemonic(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        "",
    )
    .unwrap();
    assert!(other.decrypt_near_intents_state(&encrypted).is_err());
    let plaintext = session
        .vault
        .decrypt_near_intents_state(&encrypted)
        .unwrap();
    let mut value: Value = serde_json::from_slice(&plaintext).unwrap();
    value["accountId"] = json!("0x0000000000000000000000000000000000000001");
    let changed = session
        .vault
        .encrypt_near_intents_state(&serde_json::to_vec(&value).unwrap(), &[1; 12])
        .unwrap();
    fs::write(&path, changed).unwrap();
    assert_eq!(
        intents_journal::LockedJournal::open(session)
            .err()
            .unwrap()
            .0,
        "intents_journal_invalid"
    );
    let mut changed = encrypted.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    fs::write(&path, changed).unwrap();
    assert_eq!(
        intents_journal::LockedJournal::open(session)
            .err()
            .unwrap()
            .0,
        "intents_journal_invalid"
    );
    fs::write(path, encrypted).unwrap();
    drop(all);
    close(&id);
}
#[test]
fn intents_pending_review_cannot_survive_lock_or_change_payee_or_cancel() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let authorization = setup(&id, "public-payment", 1);
    let mut tampered = authorization.clone();
    tampered["receiverId"] = json!("other.near");
    assert_eq!(prepare(&id, &tampered)["ok"], false);
    assert_eq!(prepare(&id, &authorization)["ok"], true);
    close(&id);
    let id = open(directory.path(), "testnet", WORDS);
    assert_eq!(sign(&id, "public-payment")["ok"], false);
    assert_eq!(prepare(&id, &authorization)["ok"], true);
    assert_eq!(
        call(json!({"operation":"rejectIntentsTransfer","sessionId":id}))["ok"],
        true
    );
    assert_eq!(sign(&id, "public-payment")["ok"], false);
    close(&id);
}
#[test]
fn intents_failed_without_final_evidence_stays_blocked_and_used_nonce_survives_restart() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let authorization = setup(&id, "public-payment", 1);
    assert_eq!(prepare(&id, &authorization)["ok"], true);
    assert_eq!(sign(&id, "public-payment")["ok"], true);
    let journal = call(json!({"operation":"readIntentsJournal","sessionId":id}));
    let mut wrapper = journal["result"]["orders"][0].clone();
    wrapper["operation"]["state"] = json!("FAILED");
    wrapper["operation"]["updatedAtEpochSeconds"] = json!(
        wrapper["operation"]["updatedAtEpochSeconds"]
            .as_u64()
            .unwrap()
            + 1
    );
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["ok"],
        true
    );
    let next = setup(&id, "public-payment-next", 2);
    assert_eq!(
        prepare(&id, &next)["error"]["code"],
        "intents_recovery_required"
    );
    wrapper["operation"]["evidence"]["safeToRetry"] = json!(true);
    wrapper["operation"]["updatedAtEpochSeconds"] = json!(
        wrapper["operation"]["updatedAtEpochSeconds"]
            .as_u64()
            .unwrap()
            + 1
    );
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["ok"],
        true
    );
    assert_eq!(
        prepare(&id, &next)["error"]["code"],
        "intents_recovery_required",
        "FAILED must not retire a signature"
    );
    wrapper["operation"]["state"] = json!("EXPIRED");
    wrapper["operation"]["updatedAtEpochSeconds"] = json!(
        wrapper["operation"]["updatedAtEpochSeconds"]
            .as_u64()
            .unwrap()
            + 1
    );
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["ok"],
        true
    );
    close(&id);
    let id = open(directory.path(), "mainnet", WORDS);
    let same_nonce = setup(&id, "public-payment-replay", 1);
    assert_eq!(
        prepare(&id, &same_nonce)["error"]["code"],
        "intents_recovery_required"
    );
    close(&id);
}

#[test]
fn intents_unfunded_instructions_do_not_trap_wallet_removal() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let wrapper = json!({"gatewayOrigin":"https://api.zucchinifi.xyz/v1/","operation":{"version":1,"operationId":"public-unfunded","accountId":ACCOUNT,"kind":"fund","mode":"execution","state":"AWAITING_DEPOSIT","request":{"operationId":"public-unfunded","accountId":ACCOUNT,"mode":"execution","kind":"fund"},"quote":{"depositAddress":"0x1111111111111111111111111111111111111111"},"authorization":null,"createdAtEpochSeconds":1,"updatedAtEpochSeconds":1}});
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["ok"],
        true
    );
    assert_eq!(
        call(json!({"operation":"preflightRemoval","sessionId":id}))["result"]["safeToRemove"],
        true
    );
    let mut deposited = wrapper;
    deposited["operation"]["state"] = json!("PROCESSING");
    deposited["operation"]["updatedAtEpochSeconds"] = json!(2);
    deposited["operation"]["evidence"] = json!({"providerStatus":"PROCESSING"});
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":deposited.to_string()}))
            ["ok"],
        true
    );
    assert_eq!(
        call(json!({"operation":"preflightRemoval","sessionId":id}))["error"]["code"],
        "intents_recovery_required"
    );
    close(&id);
}

#[test]
fn intents_external_deposit_candidates_survive_correction_lost_reply_and_restart() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let hash = format!("0x{}", "11".repeat(32));
    let mut wrapper = json!({"gatewayOrigin":"https://api.zucchinifi.xyz/v1/","originTransactionHash":hash,"operation":{"version":1,"operationId":"public-lost-deposit","accountId":ACCOUNT,"kind":"fund","mode":"execution","state":"AWAITING_DEPOSIT","request":{"operationId":"public-lost-deposit","accountId":ACCOUNT,"mode":"execution","kind":"fund"},"authorization":null,"createdAtEpochSeconds":1,"updatedAtEpochSeconds":1,"evidence":{"safeToRetry":false}}});
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["ok"],
        true
    );
    assert_eq!(
        call(json!({"operation":"preflightRemoval","sessionId":id}))["error"]["code"],
        "intents_recovery_required"
    );
    wrapper
        .as_object_mut()
        .unwrap()
        .remove("originTransactionHash");
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["result"]
            ["originTransactionHash"],
        hash
    );
    let corrected = format!("0x{}", "22".repeat(32));
    wrapper["originTransactionHash"] = json!(corrected);
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["result"]
            ["originTransactionHashes"],
        json!([hash, corrected])
    );
    close(&id);
    let id = open(directory.path(), "mainnet", WORDS);
    let snapshot = call(json!({"operation":"readIntentsJournal","sessionId":id}));
    assert_eq!(
        snapshot["result"]["orders"][0]["originTransactionHash"],
        corrected
    );
    assert_eq!(
        snapshot["result"]["orders"][0]["originTransactionHashes"],
        json!([hash, corrected])
    );
    for candidate in 3..=8 {
        wrapper["originTransactionHash"] =
            json!(format!("0x{}", format!("{candidate:02x}").repeat(32)));
        assert_eq!(
            call(
                json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()})
            )["ok"],
            true
        );
    }
    wrapper["originTransactionHash"] = json!(format!("0x{}", "99".repeat(32)));
    assert_eq!(
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["error"]
            ["code"],
        "intents_deposit_candidates_full"
    );
    wrapper
        .as_object_mut()
        .unwrap()
        .remove("originTransactionHash");
    wrapper["originTransactionHashes"] = json!([]);
    assert_eq!(call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":wrapper.to_string()}))["result"]["originTransactionHashes"].as_array().unwrap().len(), 8);
    assert_eq!(
        call(json!({"operation":"removeIntentsJournal","sessionId":id}))["error"]["code"],
        "intents_recovery_required"
    );
    close(&id);
}
#[test]
fn intents_history_is_never_trimmed_implicitly_and_removal_preserves_unresolved_authorization() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let authorization = setup(&id, "public-active", 1);
    assert_eq!(prepare(&id, &authorization)["ok"], true);
    assert_eq!(sign(&id, "public-active")["ok"], true);
    let all = sessions().lock().unwrap();
    let s = all.get(&id).unwrap();
    let mut saved = intents_journal::LockedJournal::open(s).unwrap();
    for index in 0..120 {
        let operation = format!("public-final-{index}");
        saved.journal.orders.insert(operation.clone(),json!({"operation":{"operationId":operation,"state":"CANCELLED","authorization":null,"updatedAtEpochSeconds":index+1,"evidence":{"safeToRetry":true}}}));
    }
    saved.save(s).unwrap();
    assert_eq!(saved.journal.orders.len(), 121);
    assert!(saved.journal.orders.contains_key("public-active"));
    assert!(saved.journal.authorizations.contains_key("public-active"));
    assert!(saved.journal.has_unresolved());
    drop(saved);
    drop(all);
    assert_eq!(
        call(
            json!({"operation":"removeIntentsOrder","sessionId":id,"proposalId":"public-final-1","confirm":false})
        )["ok"],
        false
    );
    assert_eq!(
        call(
            json!({"operation":"removeIntentsOrder","sessionId":id,"proposalId":"public-final-1","confirm":true})
        )["ok"],
        true
    );
    assert_eq!(
        call(
            json!({"operation":"removeIntentsOrder","sessionId":id,"proposalId":"public-active","confirm":true})
        )["error"]["code"],
        "intents_recovery_required"
    );
    assert_eq!(
        call(json!({"operation":"readIntentsJournal","sessionId":id}))["result"]["orders"]
            .as_array()
            .unwrap()
            .len(),
        120
    );
    let all = sessions().lock().unwrap();
    let s = all.get(&id).unwrap();
    let mut saved = intents_journal::LockedJournal::open(s).unwrap();
    for index in 0..9 {
        saved.journal.orders.insert(format!("public-capacity-{index}"), json!({"operation":{"state":"CANCELLED","authorization":null,"evidence":{"safeToRetry":true}}}));
    }
    assert_eq!(saved.save(s).unwrap_err().0, "intents_history_full");
    drop(saved);
    drop(all);
    assert_eq!(
        call(json!({"operation":"readIntentsJournal","sessionId":id}))["result"]["orders"]
            .as_array()
            .unwrap()
            .len(),
        120
    );
    close(&id);
}

#[test]
fn intents_payment_cutoff_is_independent_from_signature_expiry_and_legacy_fallback_is_bounded() {
    let quote_expiry = "2026-10-26T00:00:00Z";
    let cutoff = "2026-10-23T00:10:00Z";
    let created = chrono::DateTime::parse_from_rfc3339("2026-10-23T00:00:00Z")
        .unwrap()
        .timestamp() as u64;
    let cutoff_seconds = created + 600;
    let mut operation = json!({"createdAtEpochSeconds":created,"quote":{"deadline":quote_expiry,"paymentDeadline":cutoff}});
    assert_eq!(
        intents::effective_payment_deadline(&operation).unwrap(),
        cutoff_seconds
    );
    operation["quote"]["paymentDeadline"] = json!("2026-10-23T00:15:01Z");
    assert!(
        intents::effective_payment_deadline(&operation).is_err(),
        "A three-day provider expiry cannot extend the payment cutoff beyond fifteen minutes"
    );
    operation["quote"]["paymentDeadline"] = json!("2026-10-23T00:15:00Z");
    assert_eq!(
        intents::effective_payment_deadline(&operation).unwrap(),
        created + 900
    );
    operation["quote"]
        .as_object_mut()
        .unwrap()
        .remove("paymentDeadline");
    assert_eq!(
        intents::effective_payment_deadline(&operation).unwrap(),
        cutoff_seconds
    );
    operation["quote"]["deadline"] = json!("2026-10-23T00:05:00Z");
    assert_eq!(
        intents::effective_payment_deadline(&operation).unwrap(),
        created + 300
    );
    operation["quote"]["paymentDeadline"] = json!("not a deadline");
    assert!(intents::effective_payment_deadline(&operation).is_err());
    operation["quote"]["paymentDeadline"] = json!(quote_expiry);
    assert!(intents::effective_payment_deadline(&operation).is_err());
}

#[test]
fn intents_payment_cutoff_blocks_prepare_and_sign_but_retains_saved_recovery() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let authorization = setup(&id, "public-expiring-payment", 1);
    assert_eq!(prepare(&id, &authorization)["ok"], true);
    // Simulate crossing the payment cutoff without waiting or changing the provider authorization.
    let all = sessions().lock().unwrap();
    let session = all.get(&id).unwrap();
    let mut saved = intents_journal::LockedJournal::open(session).unwrap();
    saved
        .journal
        .orders
        .get_mut("public-expiring-payment")
        .unwrap()["operation"]["quote"]["paymentDeadline"] = json!("2000-01-01T00:00:00Z");
    saved.save(session).unwrap();
    drop(saved);
    drop(all);
    assert_eq!(
        sign(&id, "public-expiring-payment")["error"]["code"],
        "intents_payment_window_closed"
    );
    assert_eq!(
        prepare(&id, &authorization)["error"]["code"],
        "intents_payment_window_closed"
    );
    assert_eq!(
        call(json!({"operation":"readIntentsJournal","sessionId":id}))["result"]["orders"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        call(
            json!({"operation":"readIntentsAuthorization","sessionId":id,"proposalId":"public-expiring-payment"})
        )["result"]["authorization"],
        Value::Null
    );
    close(&id);
}

#[test]
fn intents_native_provider_deadline_is_exact_and_cannot_exceed_four_days() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let mut authorization = setup(&id, "public-provider-versioned", 9);
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let expires = clock + 3 * 86_400;
    let nanos = (expires as i64) * 1_000_000_000 + 123_456_789;
    let deadline = chrono::DateTime::from_timestamp(expires as i64, 123_456_789)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    let payment_deadline = chrono::DateTime::from_timestamp((clock + 600) as i64, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut bytes = [9u8; 32];
    bytes[..5].copy_from_slice(&[0x56, 0x28, 0xf6, 0xc6, 0]);
    bytes[5..9].copy_from_slice(&[0x25, 0x28, 0x12, 0xb3]);
    bytes[9..17].copy_from_slice(&nanos.to_le_bytes());
    let nonce = STANDARD.encode(bytes);
    let mut payload: Value =
        serde_json::from_str(authorization["payload"].as_str().unwrap()).unwrap();
    payload["deadline"] = json!(deadline);
    payload["nonce"] = json!(nonce);
    authorization["payload"] = json!(payload.to_string());
    authorization["deadline"] = json!(deadline);
    authorization["nonce"] = json!(nonce);
    let all = sessions().lock().unwrap();
    let session = all.get(&id).unwrap();
    let mut saved = intents_journal::LockedJournal::open(session).unwrap();
    let order = &mut saved
        .journal
        .orders
        .get_mut("public-provider-versioned")
        .unwrap()["operation"];
    order["quote"]["deadline"] = json!(deadline);
    order["quote"]["paymentDeadline"] = json!(payment_deadline);
    order["authorization"] = authorization.clone();
    let pending = session
        .vault
        .prepare_near_intents_transfer(&authorization.to_string(), clock)
        .unwrap();
    order["evidence"]["intentHash"] = json!(pending.intent_hash());
    saved.save(session).unwrap();
    drop(saved);
    drop(all);
    let review = prepare(&id, &authorization);
    assert_eq!(review["ok"], true, "{review}");
    let signed = sign(&id, "public-provider-versioned");
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(
        signed["result"]["signedData"]["payload"],
        authorization["payload"]
    );
    assert_eq!(
        signed["result"]["review"]["deadline"],
        authorization["deadline"]
    );
    let mut excessive = authorization.clone();
    let excessive_expiry = clock + 5 * 86_400;
    let excessive_deadline = chrono::DateTime::from_timestamp(excessive_expiry as i64, 123_456_789)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    let excessive_nanos = (excessive_expiry as i64) * 1_000_000_000 + 123_456_789;
    bytes[9..17].copy_from_slice(&excessive_nanos.to_le_bytes());
    let excessive_nonce = STANDARD.encode(bytes);
    let mut excessive_payload: Value =
        serde_json::from_str(excessive["payload"].as_str().unwrap()).unwrap();
    excessive_payload["deadline"] = json!(excessive_deadline);
    excessive_payload["nonce"] = json!(excessive_nonce);
    excessive["payload"] = json!(excessive_payload.to_string());
    excessive["deadline"] = json!(excessive_deadline);
    excessive["nonce"] = json!(excessive_nonce);
    let vault = RecoverySeedVault::from_mnemonic(WORDS, "").unwrap();
    assert!(
        vault
            .prepare_near_intents_transfer(&excessive.to_string(), clock)
            .is_err(),
        "A short payment cutoff cannot permit an authorization beyond four days"
    );
    assert_eq!(
        call(json!({"operation":"readIntentsJournal","sessionId":id}))["result"]["orders"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "The old long-expiry order stays readable"
    );
    close(&id);
}

#[test]
fn intents_actual_abi_blocks_public_prepare_and_sign_without_destroying_history() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "mainnet", WORDS);
    let authorization = setup(&id, "public-disabled-payment", 4);
    for operation in ["prepareIntentsTransfer", "authorizeIntentsTransfer"] {
        let result = call(
            json!({"operation":operation,"sessionId":id,"value":authorization.to_string(),"proposalId":"public-disabled-payment","confirm":true,"message":"252812b3"}),
        );
        assert_eq!(
            result["error"]["code"],
            if cfg!(feature = "near-intents-testing-pilot") {
                "intents_testing_pilot_only"
            } else {
                "intents_payments_unavailable"
            }
        );
    }
    let journal = call(json!({"operation":"readIntentsJournal","sessionId":id}));
    assert_eq!(journal["result"]["orders"].as_array().unwrap().len(), 1);
    assert!(
        journal["result"]["authorizations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    close(&id);
}

#[test]
fn intents_old_long_signed_envelope_remains_exact_after_policy_downgrade_and_network_switch() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/near-intents-versioned-transfer-v1.json"
    ))
    .unwrap();
    let case = &fixture["cases"][0];
    let request_id = case["request"]["requestId"].as_str().unwrap();
    let mut review = case["request"].clone();
    review["accountId"] = json!(ACCOUNT);
    review["network"] = json!("mainnet");
    review["verifierContract"] = json!("intents.near");
    review["payloadHash"] = case["payloadHash"].clone();
    review["intentHash"] = case["intentHash"].clone();
    let all = sessions().lock().unwrap();
    let session = all.get(&id).unwrap();
    let mut saved = intents_journal::LockedJournal::open(session).unwrap();
    saved.journal.authorizations.insert(
        request_id.into(),
        intents_journal::Authorization {
            request_id: request_id.into(),
            review,
            signed_data: case["signedData"].clone(),
            status: "signed".into(),
            created_at: 1,
            updated_at: 1,
        },
    );
    saved.save(session).unwrap();
    drop(saved);
    drop(all);
    close(&id);
    let restored = open(directory.path(), "mainnet", WORDS);
    let recovered = call(
        json!({"operation":"readIntentsAuthorization","sessionId":restored,"proposalId":request_id}),
    );
    assert_eq!(recovered["ok"], true);
    assert_eq!(
        recovered["result"]["authorization"]["signedData"],
        case["signedData"]
    );
    assert_eq!(
        call(json!({"operation":"removeIntentsJournal","sessionId":restored}))["error"]["code"],
        "intents_recovery_required"
    );
    close(&restored);
}

#[cfg(feature = "near-intents-testing-pilot")]
#[test]
fn private_pilot_does_not_enable_public_signing_or_erase_legacy_recovery() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let authorization = setup_at(
        &id,
        "public-testing-payment",
        9,
        "https://staging.example.invalid/v1/",
    );
    for operation in [
        "prepareIntentsTransfer",
        "authorizeIntentsTransfer",
        "signIntentsOwnershipProof",
    ] {
        let rejected = call(
            json!({"operation":operation,"sessionId":id,"value":authorization.to_string(),"proposalId":"public-testing-payment","confirm":true,"message":"252812b3"}),
        );
        assert_eq!(rejected["error"]["code"], "intents_testing_pilot_only");
    }
    // Existing historical signatures remain recoverable; this offline helper
    // invokes the old implementation but is absent from production binaries.
    assert_eq!(prepare(&id, &authorization)["ok"], true);
    let signed = sign(&id, "public-testing-payment");
    close(&id);
    let restored = open(directory.path(), "mainnet", WORDS);
    let recovered = call(
        json!({"operation":"readIntentsAuthorization","sessionId":restored,"proposalId":"public-testing-payment"}),
    );
    assert_eq!(recovered["result"]["authorization"], signed["result"]);
    close(&restored);
}

#[test]
fn intents_lost_prepare_reply_marker_survives_status_save_and_blocks_removal() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    setup(&id, "lost-prepare", 9);
    let all = sessions().lock().unwrap();
    let session = all.get(&id).unwrap();
    let mut saved = intents_journal::LockedJournal::open(session).unwrap();
    let wrapper = saved.journal.orders.get_mut("lost-prepare").unwrap();
    wrapper["operation"]["authorization"] = Value::Null;
    wrapper["operation"]["state"] = json!("QUOTED");
    wrapper["authorizationRequested"] = json!(true);
    let mut old = wrapper.clone();
    saved.save(session).unwrap();
    drop(saved);
    drop(all);
    old["authorizationRequested"] = json!(false);
    let updated =
        call(json!({"operation":"saveIntentsOrder","sessionId":id,"value":old.to_string()}));
    assert_eq!(updated["ok"], true);
    assert_eq!(updated["result"]["authorizationRequested"], true);
    assert_eq!(
        call(json!({"operation":"preflightRemoval","sessionId":id}))["error"]["code"],
        "intents_recovery_required"
    );
    close(&id);
    let restored = open(directory.path(), "mainnet", WORDS);
    assert_eq!(
        call(json!({"operation":"removeIntentsJournal","sessionId":restored}))["error"]["code"],
        "intents_recovery_required"
    );
    close(&restored);
}

#[cfg(feature = "near-intents-testing-pilot")]
#[test]
fn dormant_public_ownership_proof_is_scoped_and_never_a_payment_authorization() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "testnet", WORDS);
    let operation_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    setup_at(
        &id,
        operation_id,
        11,
        "https://staging.example.invalid/v1/",
    );
    let all = sessions().lock().unwrap();
    let session = all.get(&id).unwrap();
    let mut saved = intents_journal::LockedJournal::open(session).unwrap();
    let order = &mut saved.journal.orders.get_mut(operation_id).unwrap()["operation"];
    order["authorization"] = Value::Null;
    order["state"] = json!("QUOTED");
    saved.save(session).unwrap();
    drop(saved);
    drop(all);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let installation = "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo";
    let challenge = json!({"version":1,"purpose":"prepare_intents_payment","gatewayOrigin":"https://staging.example.invalid","installationPublicKey":installation,"operationId":operation_id,"accountId":ACCOUNT,"requestHash":"a".repeat(64),"issuedAtEpochSeconds":now,"expiresAtEpochSeconds":now+300});
    let request = json!({"challenge":challenge,"installationPublicKey":installation,"operationId":operation_id});
    let result = journal_signer(
        json!({"operation":"signIntentsOwnershipProof","sessionId":id,"value":request.to_string()}),
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["challenge"], request["challenge"]);
    let signature = result["result"]["signature"].as_str().unwrap();
    assert!(signature.starts_with("0x") && signature.len() == 132);
    assert!(["1b", "1c"].contains(&&signature[130..]));
    let mut wrong = request.clone();
    wrong["installationPublicKey"] = json!("B".repeat(43));
    assert_eq!(
        journal_signer(
            json!({"operation":"signIntentsOwnershipProof","sessionId":id,"value":wrong.to_string()})
        )["ok"],
        false
    );
    wrong = request.clone();
    wrong["challenge"]["expiresAtEpochSeconds"] = json!(now + 301);
    assert_eq!(
        journal_signer(
            json!({"operation":"signIntentsOwnershipProof","sessionId":id,"value":wrong.to_string()})
        )["ok"],
        false
    );
    let journal = call(json!({"operation":"readIntentsJournal","sessionId":id}));
    assert!(
        journal["result"]["authorizations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    close(&id);
    assert_eq!(
        journal_signer(
            json!({"operation":"signIntentsOwnershipProof","sessionId":id,"value":request.to_string()})
        )["ok"],
        false
    );
}

#[test]
fn private_execution_is_bound_to_the_build_gateway_and_mainnet() {
    let _guard = session_test_guard();
    let production = "https://api.zucchinifi.xyz/v1/";
    let staging = "https://staging.example.invalid/v1/";
    let expected = if cfg!(feature = "near-intents-testing-pilot") {
        staging
    } else {
        production
    };
    // Exercise the gateway binding with the synthetic transfer request.
    let fixture: Value = serde_json::from_str(include_str!(
        "../vendor/zucchini-wallet-vault/tests/fixtures/confidential-intents-transfer-v1.json"
    ))
    .unwrap();
    let context: Value =
        serde_json::from_str(fixture["ownershipHashInput"].as_str().unwrap()).unwrap();
    let mut request = context["request"].clone();
    request["ledger"] = json!("confidential");
    request["identityVersion"] = json!(2);
    let operation = &request["operationId"];
    let account = &request["accountId"];
    let installation = "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo";
    for (network, gateway) in [
        ("mainnet", production),
        ("mainnet", staging),
        ("testnet", expected),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let id = open(directory.path(), network, WORDS);
        let now = intents::funding_clock().unwrap();
        let deadline = chrono::DateTime::from_timestamp((now + 600) as i64, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let wrapper = json!({"gatewayOrigin":gateway,"operation":{
            "version":1,"ledger":"confidential","identityVersion":2,
            "operationId":operation,"accountId":account,"kind":"pay","mode":"execution",
            "state":"QUOTED","request":request,"createdAtEpochSeconds":now,"updatedAtEpochSeconds":now,
            "quote":{"deadline":deadline,"paymentDeadline":deadline}
        }});
        let local = |op: &str, value: &Value| {
            call(json!({
                "operation":op,"sessionId":id,"identityVersion":2,"ledger":"confidential",
                "value":value.to_string(),"proposalId":operation
            }))
        };
        assert_eq!(local("saveIntentsOrder", &wrapper)["ok"], true);
        let mut proof = json!({
            "operationId":operation,"installationPublicKey":installation,"challenge":{
                "version":1,"purpose":"prepare_intents_payment","gatewayOrigin":gateway.strip_suffix("/v1/").unwrap(),
                "installationPublicKey":installation,"operationId":operation,"accountId":account,
                "requestHash":fixture["request"]["requestHash"],"issuedAtEpochSeconds":now,"expiresAtEpochSeconds":now+300
            }
        });
        let result = local("signIntentsOwnershipProof", &proof);
        let prepare = local("prepareIntentsTransfer", &json!({"requestId":operation}));
        let approve = local("authorizeIntentsTransfer", &Value::Null);
        if network == "mainnet" && gateway == expected {
            assert_eq!(
                result["result"]["challenge"], proof["challenge"],
                "{result}"
            );
            assert!(
                result["result"]["signature"]
                    .as_str()
                    .unwrap()
                    .starts_with("0x")
            );
            // The signer still requires a prepared order and reviewed proposal.
            assert_eq!(prepare["error"]["code"], "invalid_intents_review");
            assert_eq!(approve["error"]["code"], "invalid_intents_review");
            proof["challenge"]["requestHash"] = json!("0".repeat(64));
            assert_eq!(local("signIntentsOwnershipProof", &proof)["ok"], false);
        } else {
            let blocked = if cfg!(feature = "near-intents-testing-pilot") {
                "intents_testing_pilot_only"
            } else {
                "intents_payments_unavailable"
            };
            for response in [result, prepare, approve] {
                assert_eq!(response["error"]["code"], blocked);
            }
        }
        let journal = local("readIntentsJournal", &Value::Null);
        assert_eq!(journal["result"]["authorizations"], json!([]));
        assert_eq!(journal["result"]["orders"][0]["gatewayOrigin"], gateway);
        close(&id);
    }
}

#[test]
fn intents_native_ownership_matches_independent_public_signature_fixture() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/near-intents-ownership-v1.json"
    ))
    .unwrap();
    let vault =
        RecoverySeedVault::from_mnemonic(fixture["mnemonic"].as_str().unwrap(), "").unwrap();
    let challenge = &fixture["challenge"];
    let proof = vault
        .sign_near_intents_ownership(
            &challenge.to_string(),
            challenge["gatewayOrigin"].as_str().unwrap(),
            challenge["installationPublicKey"].as_str().unwrap(),
            challenge["operationId"].as_str().unwrap(),
            fixture["nowSeconds"].as_u64().unwrap(),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&proof.to_json().unwrap()).unwrap(),
        fixture["proof"]
    );
}

#[test]
fn intents_native_synthetic_provider_payload_matches_independent_signature() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/near-intents-provider-transfer-v1.json"
    ))
    .unwrap();
    let vault =
        RecoverySeedVault::from_mnemonic(fixture["mnemonic"].as_str().unwrap(), "").unwrap();
    let request = &fixture["request"];
    let now = fixture["nowSeconds"].as_u64().unwrap();
    let mut pending = vault
        .prepare_near_intents_transfer(&request.to_string(), now)
        .unwrap();
    assert_eq!(
        pending.intent_hash(),
        fixture["intentHash"].as_str().unwrap()
    );
    let review: Value = serde_json::from_str(&pending.review_json().unwrap()).unwrap();
    assert_eq!(review["payloadHash"], fixture["payloadHash"]);
    let signed = vault
        .sign_near_intents_transfer(&mut pending, now, request["currentSalt"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&signed.to_json().unwrap()).unwrap(),
        fixture["signedData"]
    );
}

#[test]
fn intents_v2_derivation_and_journal_are_additive_and_legacy_wallet_data_is_unchanged() {
    let _guard = session_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let id = open(dir.path(), "testnet", WORDS);
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/near-intents-identity-v2.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let vault = RecoverySeedVault::from_mnemonic(
            case["mnemonic"].as_str().unwrap(),
            case["passphrase"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(vault.near_intents_signer_metadata_v2().unwrap()).unwrap(),
            case["metadata"]
        );
        assert_eq!(
            vault.evm_account(0).unwrap().address.to_ascii_lowercase(),
            case["legacyAccountId"]
        );
    }
    for key in ["swap-orders-v1", "buy-orders-v1", "x-binding-v1"] {
        assert_eq!(
            call(
                json!({"operation":"writeAppData","sessionId":id,"key":key,"value":"{\"existing\":true}"})
            )["ok"],
            true
        );
    }
    let before = call(json!({"operation":"status","sessionId":id}))["result"].clone();
    let database_before = fs::read(dir.path().join("testnet-0123456789abcdef.wallet")).unwrap();
    let legacy = call(json!({"operation":"intentsSignerMetadata","sessionId":id}));
    let v2 = call(json!({"operation":"intentsSignerMetadata","sessionId":id,"identityVersion":2}));
    assert_ne!(v2["result"]["accountId"], legacy["result"]["accountId"]);
    assert_eq!(v2["result"], fixture["cases"][0]["metadata"]);
    assert_eq!(
        call(json!({"operation":"readIntentsJournal","sessionId":id,"identityVersion":2}))["result"]
            ["orders"],
        json!([])
    );
    let after = call(json!({"operation":"status","sessionId":id}))["result"].clone();
    for key in [
        "address",
        "receivers",
        "publicAccounts",
        "transactions",
        "swapSubmissions",
    ] {
        assert_eq!(before[key], after[key], "{key}");
    }
    assert_eq!(
        fs::read(dir.path().join("testnet-0123456789abcdef.wallet")).unwrap(),
        database_before
    );
    for key in ["swap-orders-v1", "buy-orders-v1", "x-binding-v1"] {
        assert_eq!(
            call(json!({"operation":"readAppData","sessionId":id,"key":key}))["result"]["value"],
            "{\"existing\":true}"
        );
    }
    close(&id);
}

#[test]
fn intents_v2_signing_is_profile_bound_and_keeps_legacy_pending_recovery() {
    let _guard = session_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let id = open(dir.path(), "testnet", WORDS);
    let old = setup(&id, "legacy-kept", 42);
    assert_eq!(prepare(&id, &old)["ok"], true);
    assert_eq!(sign(&id, "legacy-kept")["ok"], true);
    let legacy_before =
        call(json!({"operation":"readIntentsJournal","sessionId":id}))["result"].clone();
    let vault = RecoverySeedVault::from_mnemonic(WORDS, "").unwrap();
    let metadata = vault.near_intents_signer_metadata_v2().unwrap();
    let account = metadata.signer.account_id;
    let now = intents::funding_clock().unwrap();
    let deadline = chrono::DateTime::from_timestamp((now + 300) as i64, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let nonce = STANDARD.encode([0x42; 32]);
    let op = "dedicated-public-fixture";
    let payload=json!({"signer_id":account,"verifying_contract":"intents.near","deadline":deadline,"nonce":nonce,"intents":[{"intent":"transfer","receiver_id":"recipient.near","tokens":{"nep141:usdc.near":"1000000"}}]}).to_string();
    let authorization = json!({"version":1,"requestId":op,"standard":"erc191","payload":payload,"receiverId":"recipient.near","tokenId":"nep141:usdc.near","amount":"1000000","nonce":nonce,"deadline":deadline,"currentSalt":"42424242"});
    let pending = vault
        .prepare_near_intents_transfer_v2(&authorization.to_string(), now)
        .unwrap();
    let wrapper = json!({"gatewayOrigin":"https://staging.example.invalid/v1/","operation":{"version":1,"operationId":op,"accountId":account,"kind":"pay","mode":"execution","state":"PREPARED","request":{"operationId":op,"accountId":account,"mode":"execution","kind":"pay","originAssetId":"nep141:usdc.near"},"quote":{"depositAddress":"recipient.near","amountInAtomic":"1000000","deadline":deadline,"paymentDeadline":deadline},"authorization":authorization,"createdAtEpochSeconds":now,"updatedAtEpochSeconds":now,"evidence":{"safeToRetry":false,"intentHash":pending.intent_hash()}}});
    assert_eq!(
        call(
            json!({"operation":"saveIntentsOrder","sessionId":id,"identityVersion":2,"value":wrapper.to_string()})
        )["ok"],
        true
    );
    let prepare = json!({"operation":"prepareIntentsTransfer","sessionId":id,"identityVersion":2,"value":authorization.to_string()});
    assert_eq!(
        journal_signer(prepare.clone())["result"]["identityVersion"],
        2
    );
    assert_eq!(
        journal_signer(
            json!({"operation":"authorizeIntentsTransfer","sessionId":id,"proposalId":op,"confirm":true,"message":"42424242"})
        )["ok"],
        false
    );
    assert_eq!(journal_signer(prepare)["ok"], true);
    let signed = journal_signer(
        json!({"operation":"authorizeIntentsTransfer","sessionId":id,"identityVersion":2,"proposalId":op,"confirm":true,"message":"42424242"}),
    );
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(
        call(json!({"operation":"readIntentsJournal","sessionId":id}))["result"],
        legacy_before
    );
    close(&id);
    let reopened = open(dir.path(), "mainnet", WORDS);
    assert_eq!(
        call(
            json!({"operation":"readIntentsAuthorization","sessionId":reopened,"identityVersion":2,"proposalId":op})
        )["result"]["authorization"],
        signed["result"]
    );
    assert_eq!(
        call(json!({"operation":"removeIntentsJournal","sessionId":reopened,"identityVersion":2}))
            ["ok"],
        false
    );
    close(&reopened);
}

#[test]
fn confidential_session_is_empty_and_its_journal_never_replaces_public_profiles() {
    let _guard = session_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let session = open(dir.path(), "mainnet", WORDS);
    let before = call(json!({"operation":"status","sessionId":session}));
    let proof = call(
        json!({"operation":"signConfidentialSessionProof","sessionId":session,"identityVersion":2,"ledger":"confidential","message":"252812b3"}),
    );
    assert_eq!(proof["ok"], true, "{proof}");
    let payload: Value =
        serde_json::from_str(proof["result"]["payload"].as_str().unwrap()).unwrap();
    assert_eq!(payload["verifying_contract"], "intents.near");
    assert_eq!(
        payload["signer_id"],
        "0xeb95a1a6de9a8921efa9233056c4b400957bda39"
    );
    assert_eq!(payload["intents"], json!([]));
    // Compare signed values directly so scheduling delays cannot affect this check.
    let nonce: [u8; 32] = STANDARD
        .decode(payload["nonce"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let started = i64::from_le_bytes(nonce[17..25].try_into().unwrap());
    let expires = i64::from_le_bytes(nonce[9..17].try_into().unwrap());
    let deadline = chrono::DateTime::parse_from_rfc3339(payload["deadline"].as_str().unwrap())
        .unwrap()
        .timestamp_nanos_opt()
        .unwrap();
    const SECOND: i64 = 1_000_000_000;
    assert_eq!(expires, deadline);
    assert_eq!(expires - started, 180 * SECOND);
    // The gateway rejects a deadline more than 300 seconds ahead of its own clock.
    for skew_seconds in [-30, 0, 30] {
        let gateway_now = started + skew_seconds * SECOND;
        assert!((1..=300 * SECOND).contains(&(deadline - gateway_now)));
    }
    let after = call(json!({"operation":"status","sessionId":session}));
    assert_eq!(
        before["result"]["publicAccounts"],
        after["result"]["publicAccounts"]
    );
    assert_eq!(before["result"]["receivers"], after["result"]["receivers"]);
    let mut files = Vec::new();
    {
        let mut all = sessions().lock().unwrap();
        let s = all.get_mut(&session).unwrap();
        for version in [1, 2] {
            let mut journal = intents_journal::LockedJournal::open_version(s, version).unwrap();
            journal.save(s).unwrap();
            drop(journal);
            let path = intents_journal::path_for_version(s, version).unwrap();
            files.push((path.clone(), fs::read(path).unwrap()));
        }
        let mut private = intents_journal::LockedJournal::open_profile(s, 2, true).unwrap();
        private.save(s).unwrap();
        drop(private);
        let private_path = intents_journal::path_for_profile(s, 2, true).unwrap();
        let envelope = fs::read(&private_path).unwrap();
        assert_eq!(&envelope[..8], b"ZUCINT03");
        assert!(s.vault.decrypt_near_intents_state(&envelope).is_err());
        assert!(s.vault.decrypt_near_intents_state_v2(&envelope).is_err());
        assert!(
            s.vault
                .decrypt_confidential_intents_state(&envelope)
                .is_ok()
        );
    }
    for (path, bytes) in files {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert_eq!(
        call(
            json!({"operation":"readIntentsJournal","sessionId":session,"identityVersion":1,"ledger":"confidential"})
        )["ok"],
        false
    );
    close(&session);
    assert_eq!(
        call(
            json!({"operation":"signConfidentialSessionProof","sessionId":session,"identityVersion":2,"ledger":"confidential","message":"252812b3"})
        )["ok"],
        false
    );
    let reopened = open(dir.path(), "testnet", WORDS);
    assert_eq!(
        call(
            json!({"operation":"readIntentsJournal","sessionId":reopened,"identityVersion":2,"ledger":"confidential"})
        )["ok"],
        true
    );
    close(&reopened);
}

#[test]
fn private_provider_confirmation_is_distinct_from_public_inclusion_and_404_never_releases() {
    let mut order = json!({"ledger":"confidential","identityVersion":2,"accountId":"fixture","kind":"fund","state":"COMPLETE","quote":{"minimumAmountOutAtomic":"9000"},"request":{"originAssetId":"nep141:zec.omft.near","destinationAssetId":"nep141:zec.omft.near","amountAtomic":"10000"},"evidence":{"safeToRetry":true,"providerStatus":"SUCCESS","nearTransactionHash":"public-hash-is-not-private-proof"}});
    assert!(!intents_journal::order_terminal(
        &json!({"operation":order})
    ));
    order["evidence"]["confirmation"] = json!({"kind":"provider_confirmed_private","accountId":"fixture","assetId":"nep141:zec.omft.near","amountAtomic":"10000","status":"SUCCESS","observedAtEpochSeconds":intents::funding_clock().unwrap()});
    assert!(intents_journal::order_terminal(&json!({"operation":order})));
    order["evidence"]["confirmation"]["accountId"] = json!("other");
    assert!(!intents_journal::order_terminal(
        &json!({"operation":order})
    ));
    for state in ["FAILED", "RECOVERY_REQUIRED", "EXPIRED"] {
        order["state"] = json!(state);
        assert!(!intents_journal::order_terminal(
            &json!({"operation":order})
        ));
    }
    let wrapper = json!({"operation":{"evidence":{"fundingTransactionHash":"ab".repeat(32)}}});
    assert!(intents_journal::has_origin_transaction(&wrapper));
}

#[test]
fn private_unused_terminal_quotes_are_removable_but_ambiguity_is_not() {
    for state in ["EXPIRED", "FAILED"] {
        let wrapper = json!({"operation":{"ledger":"confidential","kind":"fund","state":state,"authorization":null,"evidence":{"safeToRetry":true,"providerStatus":"PENDING_DEPOSIT"}}});
        assert!(intents_journal::order_terminal(&wrapper));
        for (key, value) in [
            ("authorizationRequested", json!(true)),
            ("originTransactionHash", json!("ab".repeat(32))),
            ("localFunding", json!({"transactionId":"ab".repeat(32)})),
        ] {
            let mut protected = wrapper.clone();
            protected[key] = value;
            assert!(!intents_journal::order_terminal(&protected));
        }
        let mut protected = wrapper.clone();
        protected["operation"]["authorization"] = json!({"payload":"saved"});
        assert!(!intents_journal::order_terminal(&protected));
        for status in [
            "PROCESSING",
            "KNOWN_DEPOSIT_TX",
            "INCOMPLETE_DEPOSIT",
            "SUCCESS",
        ] {
            let mut protected = wrapper.clone();
            protected["operation"]["evidence"]["providerStatus"] = json!(status);
            assert!(!intents_journal::order_terminal(&protected));
        }
    }
}

#[test]
fn private_conversion_terminal_credit_binds_asset_owner_and_signed_minimum() {
    let account = "0xeb95a1a6de9a8921efa9233056c4b400957bda39";
    let mut order = json!({
        "ledger":"confidential","identityVersion":2,"accountId":account,"kind":"pay","state":"COMPLETE",
        "quote":{"minimumAmountOutAtomic":"9000"},
        "request":{"originAssetId":"nep245:token.near:eth:fixture","destinationAssetId":"nep141:zec.omft.near","recipientAddress":account,"amountAtomic":"10000"},
        "evidence":{"safeToRetry":true,"providerStatus":"SUCCESS","destinationTransactionHashes":[],"confirmation":{
            "kind":"provider_confirmed_private","accountId":account,"assetId":"nep141:zec.omft.near","amountAtomic":"9000","status":"SUCCESS","observedAtEpochSeconds":intents::funding_clock().unwrap()
        }}
    });
    assert!(intents_journal::private_conversion(&order));
    assert!(intents_journal::order_terminal(&json!({"operation":order})));
    for (key, value) in [
        ("amountAtomic", json!("8999")),
        ("amountAtomic", json!("09000")),
        (
            "amountAtomic",
            json!("340282366920938463463374607431768211456"),
        ),
        ("assetId", json!("nep141:other.near")),
        ("accountId", json!("other")),
    ] {
        let mut altered = order.clone();
        altered["evidence"]["confirmation"][key] = value;
        assert!(!intents_journal::order_terminal(
            &json!({"operation":altered})
        ));
    }
    let mut external = order.clone();
    external["request"]["recipientAddress"] = json!("t1external");
    assert!(!intents_journal::private_conversion(&external));
    assert!(!intents_journal::order_terminal(
        &json!({"operation":external})
    ));
    let mut old_evm = order.clone();
    old_evm["request"]["destinationAssetId"] =
        json!("nep141:base-0x833589fcd6edb6e08f4c7c32d4f71b54bda02913.omft.near");
    assert!(!intents_journal::private_conversion(&old_evm));
    order["state"] = json!("REFUNDED");
    order["evidence"]["providerStatus"] = json!("REFUNDED");
    order["evidence"]["confirmation"]["status"] = json!("REFUNDED");
    order["evidence"]["confirmation"]["assetId"] = order["request"]["originAssetId"].clone();
    order["evidence"]["confirmation"]["amountAtomic"] = json!("10000");
    assert!(intents_journal::order_terminal(&json!({"operation":order})));
    order["evidence"]["confirmation"]["amountAtomic"] = json!("10001");
    assert!(!intents_journal::order_terminal(
        &json!({"operation":order})
    ));
}

#[test]
fn private_authorization_survives_interrupted_submission_until_confirmed() {
    let _guard = session_test_guard();
    let directory = tempfile::tempdir().unwrap();
    let id = open(directory.path(), "mainnet", WORDS);
    let key = "aaaaaaab-bbbb-cccc-dddd-eeeeeeeeeeee";
    let now = intents::funding_clock().unwrap();
    // Simulate the durable commit immediately before submission with a
    // non-spendable marker. No provider instruction is signed or submitted.
    let envelope =
        json!({"standard":"erc191","payload":"exact offline bytes","signature":"fixture"});
    let account = {
        let all = sessions().lock().unwrap();
        let s = all.get(&id).unwrap();
        let mut saved = intents_journal::LockedJournal::open_profile(s, 2, true).unwrap();
        saved.journal.authorizations.insert(
            key.into(),
            intents_journal::Authorization {
                request_id: key.into(),
                review: json!({"intentHash":"fixture"}),
                signed_data: envelope.clone(),
                status: "signed".into(),
                created_at: now,
                updated_at: now,
            },
        );
        saved.save(s).unwrap();
        saved.journal.account_id.clone()
    };
    close(&id);
    let id = open(directory.path(), "mainnet", WORDS);
    let read = || {
        call(json!({
            "operation":"readIntentsAuthorization","sessionId":id,
            "identityVersion":2,"ledger":"confidential","proposalId":key
        }))["result"]["authorization"]
            .clone()
    };
    assert_eq!(read()["signedData"], envelope);
    let mut wrapper = json!({"gatewayOrigin":intents::EXECUTION_GATEWAY,"operation":{
        "version":1,"ledger":"confidential","identityVersion":2,
        "operationId":key,"accountId":account,"kind":"pay","mode":"execution",
        "request":{"ledger":"confidential","identityVersion":2,"operationId":key,
            "accountId":account,"kind":"pay","mode":"execution","destinationAssetId":"nep141:btc.omft.near"},
        "authorization":{"requestId":key},"createdAtEpochSeconds":now,"updatedAtEpochSeconds":now,
        "evidence":{"intentHash":"fixture","safeToRetry":false}
    }});
    for (state, status) in [
        ("SUBMITTED", "submitted"),
        ("RECOVERY_REQUIRED", "submitted"),
        ("COMPLETE", "success"),
    ] {
        wrapper["operation"]["state"] = json!(state);
        if state == "COMPLETE" {
            wrapper["operation"]["evidence"] = json!({"intentHash":"fixture","safeToRetry":true,
                "providerStatus":"SUCCESS","destinationTransactionHashes":["confirmed"]});
        }
        assert_eq!(
            call(json!({"operation":"saveIntentsOrder","sessionId":id,
            "identityVersion":2,"ledger":"confidential","value":wrapper.to_string()}))["ok"],
            true
        );
        let saved = read();
        assert_eq!(saved["signedData"], envelope);
        assert_eq!(saved["status"], status);
        assert_eq!(
            call(json!({"operation":"removeIntentsJournal","sessionId":id,
            "identityVersion":2,"ledger":"confidential"}))["ok"],
            state == "COMPLETE"
        );
    }
    close(&id);
}

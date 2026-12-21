//! Quote-bound shielded Zcash funding. Reuses the normal Zcash proposal,
//! authorization, transaction storage and exact-byte retry path.
use super::*;
use zucchini_wallet_browser_db::BrowserZcashTransferReview;

fn invalid() -> Failure {
    Failure(
        "invalid_intents_funding",
        "The Zcash funding request does not match the saved Intents quote.",
    )
}
fn active(context: Option<&Value>) -> Option<&Value> {
    context.filter(|value| value["kind"] == "intents_funding")
}
pub(super) fn require_shielded_sources(pools: &[String]) -> Result<()> {
    if pools.is_empty()
        || !pools
            .iter()
            .all(|pool| matches!(pool.as_str(), "sapling" | "orchard" | "ironwood"))
    {
        return Err(Failure(
            "shielded_funding_required",
            "Intents funding requires shielded Zcash funds. Shield public funds before continuing.",
        ));
    }
    Ok(())
}
fn validate_pool_route(review: &BrowserZcashTransferReview) -> Result<()> {
    require_shielded_sources(&review.source_pools)?;
    if review.destination_pool != "transparent"
        || review.send_max
        || review.memo.as_deref().is_some_and(|memo| !memo.is_empty())
        || !review
            .change_pools
            .iter()
            .all(|pool| matches!(pool.as_str(), "sapling" | "orchard" | "ironwood"))
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn validate_review(
    s: &Session,
    context: Option<&Value>,
    review: &BrowserZcashTransferReview,
) -> Result<()> {
    drop(lock_for_submission(s, context, review)?);
    Ok(())
}
pub(super) fn lock_for_submission(
    s: &Session,
    context: Option<&Value>,
    review: &BrowserZcashTransferReview,
) -> Result<Option<intents_journal::LockedJournal>> {
    let Some(context) = active(context) else {
        return Ok(None);
    };
    if s.network != Network::Mainnet
        || context["identityVersion"] != 2
        || context["ledger"] != "confidential"
    {
        return Err(Failure(
            "intents_funding_unavailable",
            "Zcash funding requires the Mainnet private wallet.",
        ));
    }
    validate_pool_route(review)?;
    let saved = intents_journal::LockedJournal::open_profile(
        s,
        context["identityVersion"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(invalid)?,
        context["ledger"] == "confidential",
    )?;
    let wrapper = saved
        .journal
        .orders
        .get(context["orderId"].as_str().ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    let order = &wrapper["operation"];
    validate_binding(wrapper, context, review)?;
    if intents_journal::has_origin_transaction(wrapper) || !wrapper["localFunding"].is_null() {
        return Err(Failure(
            "order_already_funded",
            "This order already has a saved transaction. Check its status.",
        ));
    }
    if intents::effective_payment_deadline(order)? <= intents::funding_clock()? {
        return Err(invalid());
    }
    Ok(Some(saved))
}
fn validate_binding(
    wrapper: &Value,
    context: &Value,
    review: &BrowserZcashTransferReview,
) -> Result<()> {
    let order = &wrapper["operation"];
    let quote = &order["quote"];
    if order["ledger"] != context["ledger"]
        || (context["ledger"] == "confidential" && order["identityVersion"] != 2)
        || wrapper["gatewayOrigin"] != intents::EXECUTION_GATEWAY
        || order["kind"] != "fund"
        || order["mode"] != "execution"
        || order["state"] != "AWAITING_DEPOSIT"
        || order["operationId"] != context["orderId"]
        || order["request"]["originAssetId"] != "nep141:zec.omft.near"
        || order["request"]["refundAddress"] != order["accountId"]
        || order["request"]["recipientAddress"] != order["accountId"]
        || quote["originAsset"]["assetId"] != "nep141:zec.omft.near"
        || quote["originAsset"]["blockchain"] != "zec"
        || quote["amountInAtomic"].as_str() != Some(&review.amount_zatoshis.to_string())
        || quote["depositAddress"].as_str() != Some(&review.recipient)
        || quote["depositMemo"].as_str().unwrap_or("") != review.memo.as_deref().unwrap_or("")
        || context["expiresAt"].as_u64() != Some(intents::effective_payment_deadline(order)?)
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn broadcast_deadline(s: &Session) -> Result<Option<u64>> {
    let Some(raw) =
        s.db.native_metadata("submission_context")
            .map_err(db_error)?
    else {
        return Ok(None);
    };
    let context: Value = serde_json::from_str(&raw).map_err(db_error)?;
    active(Some(&context))
        .map(|value| value["expiresAt"].as_u64().ok_or_else(invalid))
        .transpose()
}
pub(super) fn check_broadcast_deadline(deadline: Option<u64>) -> Result<()> {
    if deadline.is_some_and(|value| intents::funding_clock().map_or(true, |now| now >= value)) {
        return Err(Failure(
            "intents_payment_window_closed",
            "The payment window has ended. Check this request in history.",
        ));
    }
    Ok(())
}
/// Called before network broadcast, including retries. A crash after the Zcash
/// DB commit but before this journal write is repaired from the durable DB map;
/// it never regenerates or resigns a transaction.
pub(super) fn record_before_broadcast(s: &Session, txid: &str) -> Result<()> {
    let Some(raw) =
        s.db.native_metadata("submission_context")
            .map_err(db_error)?
    else {
        return Ok(());
    };
    let context: Value = serde_json::from_str(&raw).map_err(db_error)?;
    let Some(context) = active(Some(&context)) else {
        return Ok(());
    };
    if s.network != Network::Mainnet {
        return Err(invalid());
    }
    let id = context["orderId"].as_str().ok_or_else(invalid)?;
    let map = parity::intents_funding_submissions(s)?;
    if map[id]["txid"] != txid || map[id]["context"] != *context {
        return Err(invalid());
    }
    let mut saved = intents_journal::LockedJournal::open_profile(
        s,
        context["identityVersion"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(invalid)?,
        context["ledger"] == "confidential",
    )?;
    record_locked(s, context, txid, &mut saved)
}
pub(super) fn record_locked(
    s: &Session,
    context: &Value,
    txid: &str,
    saved: &mut intents_journal::LockedJournal,
) -> Result<()> {
    let id = context["orderId"].as_str().ok_or_else(invalid)?;
    let wrapper = saved.journal.orders.get_mut(id).ok_or_else(invalid)?;
    if !wrapper["localFunding"].is_null() && wrapper["localFunding"]["transactionId"] != txid {
        return Err(invalid());
    }
    let previous = wrapper["originTransactionHash"].as_str();
    if previous.is_some_and(|hash| hash != txid) {
        return Err(invalid());
    }
    let mut candidates = wrapper["originTransactionHashes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if !candidates.iter().any(|value| value == txid) {
        candidates.push(json!(txid));
    }
    if candidates.len() > 8 {
        return Err(invalid());
    }
    wrapper["originTransactionHash"] = json!(txid);
    wrapper["originTransactionHashes"] = json!(candidates);
    wrapper["localFunding"] = json!({"transactionId":txid,"context":context});
    saved.save(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_empty_transparent_and_mixed_inputs() {
        for pools in [
            vec![],
            vec!["transparent".into()],
            vec!["orchard".into(), "transparent".into()],
            vec!["unknown".into()],
        ] {
            assert!(require_shielded_sources(&pools).is_err());
        }
        for pools in [
            vec!["sapling".into()],
            vec!["orchard".into(), "ironwood".into()],
        ] {
            assert!(require_shielded_sources(&pools).is_ok());
        }
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use std::path::Path;
    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const ID: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    fn call(value: Value) -> Value {
        serde_json::from_str(&call_json(&value.to_string())).unwrap()
    }
    fn open(dir: &Path, network: &str) -> String {
        let result = call(
            json!({"operation":"import","network":network,"mnemonic":WORDS,"databasePath":dir.join(format!("{network}.wallet"))}),
        );
        assert_eq!(result["ok"], true, "{result}");
        result["result"]["sessionId"].as_str().unwrap().into()
    }
    fn fixture(account: &str) -> (Value, Value, BrowserZcashTransferReview) {
        let now = intents::funding_clock().unwrap();
        let deadline = chrono::DateTime::from_timestamp((now + 600) as i64, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let context =
            json!({"orderId":ID,"expiresAt":now+600,"kind":"intents_funding","identityVersion":2});
        let wrapper = json!({"gatewayOrigin":intents::EXECUTION_GATEWAY,"operation":{"version":1,"operationId":ID,"accountId":account,"kind":"fund","mode":"execution","state":"AWAITING_DEPOSIT","request":{"operationId":ID,"accountId":account,"kind":"fund","mode":"execution","originAssetId":"nep141:zec.omft.near","recipientAddress":account,"refundAddress":account},"quote":{"originAsset":{"assetId":"nep141:zec.omft.near","blockchain":"zec"},"amountInAtomic":"100000","depositAddress":"public-fixture-deposit","depositMemo":null,"deadline":deadline,"paymentDeadline":deadline},"createdAtEpochSeconds":now,"updatedAtEpochSeconds":now,"evidence":{"safeToRetry":false}}});
        let review = BrowserZcashTransferReview {
            recipient: "public-fixture-deposit".into(),
            amount_zatoshis: 100000,
            memo: None,
            fee_zatoshis: 10000,
            first_fee_zatoshis: None,
            second_fee_zatoshis: None,
            target_height: 1,
            estimated_size_bytes: None,
            source_pools: vec!["orchard".into()],
            destination_pool: "transparent".into(),
            change_pools: vec!["ironwood".into()],
            send_max: false,
        };
        (wrapper, context, review)
    }
    #[test]
    fn private_deposit_cannot_broadcast_until_exact_registered_hash_is_durable() {
        let _guard = session_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path(), "mainnet");
        let mut all = sessions().lock().unwrap();
        let s = all.get_mut(&session).unwrap();
        let account = intents_journal::account_id_for_version(s, 2).unwrap();
        let (mut wrapper, mut context, review) = fixture(&account);
        wrapper["operation"]["ledger"] = json!("confidential");
        wrapper["operation"]["identityVersion"] = json!(2);
        wrapper["operation"]["request"]["ledger"] = json!("confidential");
        wrapper["operation"]["request"]["identityVersion"] = json!(2);
        context["ledger"] = json!("confidential");
        let other_gateway = if cfg!(feature = "near-intents-testing-pilot") {
            "https://api.zucchinifi.xyz/v1/"
        } else {
            "https://staging.example.invalid/v1/"
        };
        let mut wrong = wrapper.clone();
        wrong["gatewayOrigin"] = json!(other_gateway);
        assert!(validate_binding(&wrong, &context, &review).is_err());
        let txid = "ab".repeat(32);
        let mut saved = intents_journal::LockedJournal::open_profile(s, 2, true).unwrap();
        saved.journal.orders.insert(ID.into(), wrapper);
        saved.save(s).unwrap();
        drop(saved);
        validate_review(s, Some(&context), &review).unwrap();
        parity::record_swap_submission(s, Some(&context), &txid).unwrap();
        s.db.set_native_metadata("submission_context", &context.to_string())
            .unwrap();
        persist(s).unwrap();
        // DB commit survived but the private journal write did not. Reading or
        // deleting the history must reconcile it before permitting removal.
        reconcile_profile(s, 2, true).unwrap();
        assert!(require_registered_private_funding(s, &txid).is_err());
        let mut saved = intents_journal::LockedJournal::open_profile(s, 2, true).unwrap();
        saved.journal.orders.get_mut(ID).unwrap()["operation"]["evidence"]["fundingTransactionHash"] =
            json!("cd".repeat(32));
        saved.save(s).unwrap();
        drop(saved);
        assert!(require_registered_private_funding(s, &txid).is_err());
        let mut saved = intents_journal::LockedJournal::open_profile(s, 2, true).unwrap();
        saved.journal.orders.get_mut(ID).unwrap()["operation"]["evidence"]["fundingTransactionHash"] =
            json!(&txid);
        saved.save(s).unwrap();
        assert!(saved.ensure_removable().is_err());
        drop(saved);
        require_registered_private_funding(s, &txid).unwrap();
        assert!(validate_review(s, Some(&context), &review).is_err());
        let mut saved = intents_journal::LockedJournal::open_profile(s, 2, true).unwrap();
        saved.journal.orders.get_mut(ID).unwrap()["gatewayOrigin"] = json!(other_gateway);
        saved.save(s).unwrap();
        drop(saved);
        assert!(require_registered_private_funding(s, &txid).is_err());
        drop(all);
        assert_eq!(
            call(json!({"operation":"lock","sessionId":session}))["ok"],
            true
        );
    }
    #[test]
    fn funding_boundaries_reject_quote_mutation_and_external_refund() {
        let (wrapper, context, review) = fixture("0x1111111111111111111111111111111111111111");
        validate_binding(&wrapper, &context, &review).unwrap();
        for (field, value) in [
            ("amountInAtomic", json!("200000")),
            ("depositAddress", json!("other")),
            ("depositMemo", json!("memo")),
        ] {
            let mut changed = wrapper.clone();
            changed["operation"]["quote"][field] = value;
            assert!(validate_binding(&changed, &context, &review).is_err());
        }
        let mut changed = wrapper.clone();
        changed["operation"]["request"]["refundAddress"] = json!("public-wallet-address");
        assert!(validate_binding(&changed, &context, &review).is_err());
        let mut changed = context.clone();
        changed["expiresAt"] = json!(1);
        assert!(validate_binding(&wrapper, &changed, &review).is_err());
    }
    #[test]
    fn funding_route_rejects_public_change_memo_max_and_wrong_output_pool() {
        let (_, _, mut review) = fixture("0x1111111111111111111111111111111111111111");
        validate_pool_route(&review).unwrap();
        review.change_pools.push("transparent".into());
        assert!(validate_pool_route(&review).is_err());
        review.change_pools = vec!["unknown".into()];
        assert!(validate_pool_route(&review).is_err());
        review.change_pools.clear();
        validate_pool_route(&review).unwrap();
        review.memo = Some("do not leak a memo".into());
        assert!(validate_pool_route(&review).is_err());
        review.memo = Some(String::new());
        review.send_max = true;
        assert!(validate_pool_route(&review).is_err());
        review.send_max = false;
        for pool in ["orchard", "sapling", "ironwood", "unknown", ""] {
            review.destination_pool = pool.into();
            assert!(validate_pool_route(&review).is_err());
        }
    }
    #[test]
    fn crash_recovery_records_same_hash_before_broadcast_without_touching_legacy() {
        let _guard = session_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let id = open(dir.path(), "mainnet");
        let metadata =
            call(json!({"operation":"intentsSignerMetadata","sessionId":id,"identityVersion":2}));
        let account = metadata["result"]["accountId"].as_str().unwrap();
        let (wrapper, context, _) = fixture(account);
        let txid = "ab".repeat(32);
        assert_eq!(
            call(
                json!({"operation":"saveIntentsOrder","sessionId":id,"identityVersion":2,"value":wrapper.to_string()})
            )["ok"],
            true
        );
        let legacy_path;
        {
            let mut all = sessions().lock().unwrap();
            let s = all.get_mut(&id).unwrap();
            let mut legacy = intents_journal::LockedJournal::open(s).unwrap();
            legacy.save(s).unwrap();
            drop(legacy);
            legacy_path = intents_journal::path(s).unwrap();
            parity::record_swap_submission(s, Some(&context), &txid).unwrap();
            s.db.set_native_metadata("submission_context", &context.to_string())
                .unwrap();
            s.db.set_native_metadata("last_submission", &txid).unwrap();
            s.db.set_native_metadata("submission_status", "submission_unknown")
                .unwrap();
            persist(s).unwrap(); // Simulated crash boundary: DB committed, journal not yet updated.
            assert!(
                parity::swap_submissions(s)
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .is_empty()
            );
        }
        let before = fs::read(&legacy_path).unwrap();
        assert_eq!(call(json!({"operation":"lock","sessionId":id}))["ok"], true);
        // The inactive mainnet cache must protect recovery even when the user
        // restores into testnet before the DB-first crash has been repaired.
        let testnet_first = open(dir.path(), "testnet");
        let repaired = call(
            json!({"operation":"readIntentsJournal","sessionId":testnet_first,"identityVersion":2}),
        );
        assert_eq!(
            repaired["result"]["orders"][0]["originTransactionHash"],
            txid
        );
        assert_eq!(
            call(
                json!({"operation":"removeIntentsOrder","sessionId":testnet_first,"identityVersion":2,"proposalId":ID,"confirm":true})
            )["ok"],
            false
        );
        assert_eq!(
            call(json!({"operation":"lock","sessionId":testnet_first}))["ok"],
            true
        );
        let restored = open(dir.path(), "mainnet");
        {
            let mut all = sessions().lock().unwrap();
            let s = all.get_mut(&restored).unwrap();
            assert!(record_before_broadcast(s, &"cd".repeat(32)).is_err());
            record_before_broadcast(s, &txid).unwrap();
            record_before_broadcast(s, &txid).unwrap();
            let saved = intents_journal::LockedJournal::open_version(s, 2).unwrap();
            assert!(intents_journal::LockedJournal::open_version(s, 2).is_err());
            assert_eq!(saved.journal.orders[ID]["originTransactionHash"], txid);
            assert_eq!(
                saved.journal.orders[ID]["originTransactionHashes"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            assert!(saved.ensure_removable().is_err());
            assert!(parity::check_unused_context(s, &context).is_err());
        }
        assert_eq!(fs::read(legacy_path).unwrap(), before);
        assert_eq!(
            call(json!({"operation":"lock","sessionId":restored}))["ok"],
            true
        );
        let testnet = open(dir.path(), "testnet");
        let saved =
            call(json!({"operation":"readIntentsJournal","sessionId":testnet,"identityVersion":2}));
        assert_eq!(saved["result"]["orders"][0]["originTransactionHash"], txid);
        assert_eq!(
            call(json!({"operation":"lock","sessionId":testnet}))["ok"],
            true
        );
    }
}

#[cfg(test)]
mod cutoff_tests {
    use super::*;
    #[test]
    fn funding_retry_cannot_publish_after_quote_cutoff_and_other_sends_are_unchanged() {
        let now = intents::funding_clock().unwrap();
        assert!(check_broadcast_deadline(Some(now)).is_err());
        assert!(check_broadcast_deadline(Some(now.saturating_sub(1))).is_err());
        assert!(check_broadcast_deadline(Some(now + 600)).is_ok());
        assert!(check_broadcast_deadline(None).is_ok());
    }
}

/// Private funding must reserve its exact transaction remotely before the first
/// broadcast. The private ledger acknowledgement is checked on every retry too.
pub(super) fn require_registered_private_funding(s: &Session, txid: &str) -> Result<()> {
    let Some(raw) =
        s.db.native_metadata("submission_context")
            .map_err(db_error)?
    else {
        return Ok(());
    };
    let context: Value = serde_json::from_str(&raw).map_err(db_error)?;
    if context["kind"] != "intents_funding" || context["ledger"] != "confidential" {
        return Ok(());
    }
    if s.network != Network::Mainnet || context["identityVersion"] != 2 {
        return Err(invalid());
    }
    let saved = intents_journal::LockedJournal::open_profile(s, 2, true)?;
    let wrapper = saved
        .journal
        .orders
        .get(context["orderId"].as_str().ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    if wrapper["gatewayOrigin"] != intents::EXECUTION_GATEWAY {
        return Err(invalid());
    }
    if wrapper["operation"]["evidence"]["fundingTransactionHash"] != txid
        || wrapper["localFunding"]["transactionId"] != txid
    {
        return Err(Failure(
            "intents_funding_registration_required",
            "Register the saved deposit from Intents history before broadcasting it.",
        ));
    }
    Ok(())
}

/// Repair the DB-first/journal-second crash boundary without any network call.
/// The other Zcash cache is checked too because the Intents ledger is global.
pub(super) fn reconcile_profile(s: &Session, version: u32, confidential: bool) -> Result<()> {
    let mut records = parity::intents_funding_submissions(s)?;
    if s.network == Network::Testnet
        && let Some(path) = &s.path
    {
        let other_network = Network::Mainnet;
        if let Some(name) = path.file_name().and_then(|name| name.to_str())
            && let Some(suffix) = name.strip_prefix(network_name(s.network))
        {
            let other = path.with_file_name(format!("{}{suffix}", network_name(other_network)));
            match fs::symlink_metadata(&other) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error(error)),
                Ok(meta) => {
                    if !meta.file_type().is_file() || meta.len() > 513 * 1024 * 1024 {
                        return Err(invalid());
                    }
                    let envelope = fs::read(other).map_err(io_error)?;
                    let snapshot = s
                        .vault
                        .decrypt_zcash_database_snapshot(other_network, 0, &envelope)
                        .map_err(vault_error)?;
                    let db = BrowserWalletDb::restore(other_network, &snapshot.database)
                        .map_err(db_error)?;
                    if let Some(raw) = db
                        .native_metadata("intents_funding_submissions")
                        .map_err(db_error)?
                    {
                        let other: Value = serde_json::from_str(&raw).map_err(db_error)?;
                        for (id, record) in other.as_object().ok_or_else(invalid)? {
                            if records.get(id).is_some_and(|existing| existing != record) {
                                return Err(invalid());
                            }
                            records[id] = record.clone();
                        }
                    }
                }
            }
        }
    }
    let selected: Vec<_> = records
        .as_object()
        .ok_or_else(invalid)?
        .iter()
        .filter(|(_, record)| {
            record["context"]["identityVersion"] == version
                && (record["context"]["ledger"] == "confidential") == confidential
        })
        .collect();
    if selected.is_empty() {
        return Ok(());
    }
    let mut saved = intents_journal::LockedJournal::open_profile(s, version, confidential)?;
    for (id, record) in selected {
        let Some(wrapper) = saved.journal.orders.get(id) else {
            if record["status"] == "submission_unknown" {
                return Err(Failure(
                    "intents_recovery_required",
                    "A saved Zcash deposit still needs recovery. Keep this wallet.",
                ));
            }
            continue;
        };
        let hash = record["txid"].as_str().ok_or_else(invalid)?;
        if wrapper["localFunding"]["transactionId"] != hash {
            record_locked(s, &record["context"], hash, &mut saved)?;
        }
    }
    Ok(())
}

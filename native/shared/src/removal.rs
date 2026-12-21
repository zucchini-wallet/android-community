//! Read-only deletion preflight: both network caches must be safe before either is removed.
use super::*;
fn ensure_resolved(db: &BrowserWalletDb) -> Result<()> {
    if let Some(raw) = db.native_metadata("app:buy-orders-v1").map_err(db_error)? {
        let orders: Vec<Value> = serde_json::from_str(&raw).map_err(db_error)?;
        if orders.iter().any(|order| !matches!(order["state"].as_str(),
            Some("DRAFT" | "QUOTED" | "EXPIRED" | "CANCELLED" | "COMPLETE" | "FAILED"))) {
            return Err(Failure("pending_purchase", "Resolve pending purchases in Buy history before removing this wallet."));
        }
    }
    if db
        .native_metadata("submission_status")
        .map_err(db_error)?
        .as_deref()
        == Some("submission_unknown")
        || bonsai::has_pending(db)?
        || db.native_has_unresolved_transactions().map_err(db_error)?
    {
        return Err(Failure(
            "pending_transaction",
            "Resolve pending or uncertain transactions on both Mainnet and Testnet before removing this wallet.",
        ));
    }
    Ok(())
}
pub(super) fn preflight(s: &Session, all: &HashMap<String, Session>) -> Result<Value> {
    intents::ensure_removable(s)?;
    ensure_resolved(&s.db)?;
    let current = s.path.as_ref().ok_or(Failure(
        "wallet_storage",
        "The wallet storage path is unavailable.",
    ))?;
    let filename = current
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(Failure("wallet_storage", "Invalid wallet storage path."))?;
    let prefix = format!("{}-", network_name(s.network));
    let fingerprint = filename
        .strip_prefix(&prefix)
        .and_then(|v| v.strip_suffix(".wallet"))
        .filter(|v| v.len() == 16 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(Failure(
            "wallet_storage",
            "The wallet filename cannot be checked safely across networks.",
        ))?;
    let parent = current
        .parent()
        .ok_or(Failure("wallet_storage", "Invalid wallet storage path."))?;
    for network in [Network::Mainnet, Network::Testnet] {
        let path = parent.join(format!("{}-{fingerprint}.wallet", network_name(network)));
        if all
            .values()
            .any(|other| other.network != s.network && other.path.as_ref() == Some(&path))
        {
            return Err(Failure(
                "wallet_open",
                "Close the other network wallet session before removing this wallet.",
            ));
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && network != s.network => continue,
            Err(e) => return Err(io_error(e)),
        };
        if !metadata.file_type().is_file() || metadata.len() > 513 * 1024 * 1024 {
            return Err(Failure(
                "wallet_storage",
                "A network wallet file could not be checked safely.",
            ));
        }
        let envelope = fs::read(&path).map_err(io_error)?;
        let saved = s
            .vault
            .decrypt_zcash_database_snapshot(network, 0, &envelope)
            .map_err(vault_error)?;
        let db = BrowserWalletDb::restore(network, &saved.database).map_err(db_error)?;
        ensure_resolved(&db)?;
    }
    Ok(json!({"safeToRemove":true,"networks":["mainnet","testnet"]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn call(value: Value) -> Value {
        serde_json::from_str(&call_json(&value.to_string())).unwrap()
    }
    #[test]
    fn purchase_history_prevents_removal_only_while_money_or_evidence_is_pending() {
        let mut db = BrowserWalletDb::create(Network::Mainnet).unwrap();
        for state in ["INTENT_SIGNALING", "AWAITING_FIAT", "ATTESTING", "CANCEL_PENDING",
                      "BASE_USDC_RECEIVED", "BASE_RECOVERY", "CONVERTING_TO_ZEC", "SHIELDING", "UNRECOGNIZED"] {
            db.set_native_metadata("app:buy-orders-v1", &json!([{"state":state}]).to_string()).unwrap();
            assert!(matches!(ensure_resolved(&db), Err(Failure("pending_purchase", _))), "{state}");
        }
        for state in ["DRAFT", "QUOTED", "EXPIRED", "CANCELLED", "COMPLETE", "FAILED"] {
            db.set_native_metadata("app:buy-orders-v1", &json!([{"state":state}]).to_string()).unwrap();
            assert!(ensure_resolved(&db).is_ok(), "{state}");
        }
    }
    #[test]
    fn inactive_network_pending_state_blocks_all_removal_without_mutating_files() {
        let _test_sessions = session_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let words = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let main = dir.path().join("mainnet-0123456789abcdef.wallet");
        let test = dir.path().join("testnet-0123456789abcdef.wallet");
        let import = |network: &str, path: &PathBuf| {
            call(
                json!({"operation":"import","network":network,"mnemonic":words,"databasePath":path}),
            )
        };
        let secondary = import("testnet", &test);
        let secondary_id = secondary["result"]["sessionId"].as_str().unwrap();
        {
            let mut all = sessions().lock().unwrap();
            let s = all.get_mut(secondary_id).unwrap();
            s.db.set_native_metadata("submission_status", "submission_unknown")
                .unwrap();
            persist(s).unwrap();
        }
        call(json!({"operation":"lock","sessionId":secondary_id}));
        let active = import("mainnet", &main);
        let id = active["result"]["sessionId"].as_str().unwrap();
        let main_before = fs::read(&main).unwrap();
        let test_before = fs::read(&test).unwrap();
        assert_eq!(
            call(json!({"operation":"preflightRemoval","sessionId":id}))["error"]["code"],
            "pending_transaction"
        );
        assert_eq!(fs::read(&main).unwrap(), main_before);
        assert_eq!(fs::read(&test).unwrap(), test_before);
        let secondary = import("testnet", &test);
        let secondary_id = secondary["result"]["sessionId"].as_str().unwrap();
        assert_eq!(
            call(json!({"operation":"preflightRemoval","sessionId":id}))["error"]["code"],
            "wallet_open"
        );
        {
            let mut all = sessions().lock().unwrap();
            let s = all.get_mut(secondary_id).unwrap();
            s.db.set_native_metadata("submission_status", "submitted")
                .unwrap();
            persist(s).unwrap();
        }
        call(json!({"operation":"lock","sessionId":secondary_id}));
        assert_eq!(
            call(json!({"operation":"preflightRemoval","sessionId":id}))["result"]["safeToRemove"],
            true
        );
        let mut corrupt = fs::read(&test).unwrap();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 1;
        fs::write(&test, corrupt).unwrap();
        assert_eq!(
            call(json!({"operation":"preflightRemoval","sessionId":id}))["error"]["code"],
            "wallet_authentication"
        );
        assert!(main.exists() && test.exists());
        call(json!({"operation":"lock","sessionId":id}));
    }
}

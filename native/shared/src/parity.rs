//! Additive native wallet parity. Network lookups accept derived wallet identities only.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use zcash_address::ZcashAddress;
use zcash_client_backend::proto::service::{GetAddressUtxosArg, TransparentAddressBlockFilter};
use zcash_keys::address::Address;
use zcash_protocol::{
    memo::{Memo, MemoBytes},
    value::Zatoshis,
};
use zucchini_wallet_browser_db::{BrowserZcashTransactionSummary, BrowserZcashTransferReview};

pub(super) fn enabled(s: &Session) -> Result<bool> {
    Ok(s.db
        .native_metadata("transparent_enabled")
        .map_err(db_error)?
        .as_deref()
        == Some("true"))
}
pub(super) fn transparent_height(s: &Session) -> Result<Option<u32>> {
    Ok(s.db
        .native_metadata("transparent_height")
        .map_err(db_error)?
        .and_then(|v| v.parse().ok()))
}
fn expiry() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        + 120
}
pub(super) fn transfer_review_json(id: &str, r: &BrowserZcashTransferReview) -> Value {
    json!({"proposalId":id,"kind":"transfer","recipient":r.recipient,"amountZatoshis":r.amount_zatoshis,"feeZatoshis":r.fee_zatoshis,"memo":r.memo,"targetHeight":r.target_height,"expiresInSeconds":120,"expiresAt":expiry(),"sourcePools":r.source_pools,"destinationPool":r.destination_pool,"changePools":r.change_pools,"sendMax":r.send_max})
}
pub(super) fn status_fields(s: &mut Session) -> Result<Value> {
    let summary = s.db.wallet_summary().map_err(db_error)?;
    let account = s.vault.zcash_account(s.network, 0).map_err(vault_error)?;
    let transparent_enabled = enabled(s)?;
    let height = transparent_height(s)?;
    let base = s.vault.evm_account(0).map_err(vault_error)?;
    let solana = s.vault.solana_account(0).map_err(vault_error)?;
    Ok(
        json!({"receivers":{"unified":account.unified_address,"sapling":account.sapling_address,"transparent":account.transparent_address},
            "perPoolZatoshis":{"sapling":summary.map(|v|v.sapling_balance_zatoshis),"orchard":summary.map(|v|v.orchard_balance_zatoshis),"ironwood":summary.map(|v|v.ironwood_balance_zatoshis),"transparent":if transparent_enabled&&height.is_some(){summary.map(|v|v.transparent_balance_zatoshis)}else{None}},
            "transparentDiscovery":{"enabled":transparent_enabled,"height":height,"synchronized":transparent_enabled&&height.is_some()&&height==s.tip&&s.last_sync.is_some_and(|t|t.elapsed()<PROPOSAL_TTL)},
            "publicAccounts":{"base":{"address":base.address,"derivationPath":base.derivation_path},"solana":{"address":solana.address,"derivationPath":solana.derivation_path}}
        }),
    )
}
pub(super) fn require_reviewable(s: &mut Session) -> Result<()> {
    if s.db
        .native_metadata("submission_status")
        .map_err(db_error)?
        .as_deref()
        == Some("submission_unknown")
    {
        return Err(Failure(
            "submission_unknown",
            "Resolve the saved transaction before another payment.",
        ));
    }
    if s.path.is_none() {
        return Err(Failure(
            "wallet_storage",
            "Save this wallet before preparing a transfer.",
        ));
    }
    if public_status(s)?["synchronized"] != true {
        return Err(Failure(
            "sync_required",
            "Finish syncing before preparing a transfer.",
        ));
    }
    Ok(())
}
pub(super) fn verified_address(s: &Session, text: &str) -> Result<ZcashAddress> {
    let address = ZcashAddress::try_from_encoded(text)
        .map_err(|_| Failure("invalid_recipient", "This Zcash address is invalid."))?;
    Address::try_from_zcash_address(&s.network.consensus_parameters(), address.clone()).map_err(
        |_| {
            Failure(
                "invalid_recipient",
                "The address belongs to another network or is unsupported.",
            )
        },
    )?;
    Ok(address)
}
fn text_memo(memo: &MemoBytes) -> Result<String> {
    match Memo::try_from(memo) {
        Ok(Memo::Text(text)) => Ok(String::from(text)),
        Ok(Memo::Empty) => Ok(String::new()),
        _ => Err(Failure(
            "unsupported_memo",
            "Only text memos are supported.",
        )),
    }
}

fn parse_payment(r: &Request, s: &Session) -> Result<Value> {
    let uri = r.uri.as_deref().ok_or(Failure(
        "invalid_request",
        "Provide an address or payment request.",
    ))?;
    if uri.len() > 8192 {
        return Err(Failure("invalid_request", "Payment request is too large."));
    }
    if !uri.starts_with("zcash:") {
        let addr = verified_address(s, uri)?;
        let bonsai = s.db.is_bonsai_recipient(uri);
        return Ok(
            json!({"recipient":addr.to_string(),"amountZatoshis":null,"memo":null,"label":null,"message":null,"transparent":addr.is_transparent_only() || bonsai,"bonsaiDestination":bonsai}),
        );
    }
    let request = zip321::TransactionRequest::from_uri(uri).map_err(|_| {
        Failure(
            "invalid_request",
            "Invalid or ambiguous ZIP-321 payment request.",
        )
    })?;
    if request.payments().len() != 1 {
        return Err(Failure(
            "unsupported_request",
            "Only one recipient is supported per payment request.",
        ));
    }
    let payment = request
        .payments()
        .values()
        .next()
        .ok_or(Failure("invalid_request", "The payment request is empty."))?;
    if !payment.other_params().is_empty() {
        return Err(Failure(
            "unsupported_request",
            "The payment request contains unsupported parameters.",
        ));
    }
    let addr = verified_address(s, &payment.recipient_address().to_string())?;
    let memo = payment.memo().map(text_memo).transpose()?;
    let bonsai = s.db.is_bonsai_recipient(&addr.to_string());
    if (addr.is_transparent_only() || bonsai) && memo.is_some() {
        return Err(Failure(
            "transparent_memo",
            "Transparent addresses cannot receive a memo.",
        ));
    }
    if payment.amount().is_some_and(|a| a == Zatoshis::ZERO) {
        return Err(Failure(
            "invalid_amount",
            "Requested amount must be greater than zero.",
        ));
    }
    Ok(
        json!({"recipient":addr.to_string(),"amountZatoshis":payment.amount().map(|a|a.into_u64()),"memo":memo,"label":payment.label(),"message":payment.message(),"transparent":addr.is_transparent_only() || bonsai,"bonsaiDestination":bonsai}),
    )
}
fn build_payment(r: &Request, s: &Session) -> Result<Value> {
    let addr = verified_address(s, r.recipient.as_deref().unwrap_or(&s.address))?;
    let amount = r
        .amount_zatoshis
        .map(|a| {
            if a == 0 {
                Err(Failure(
                    "invalid_amount",
                    "Amount must be greater than zero.",
                ))
            } else {
                Zatoshis::from_u64(a).map_err(|_| {
                    Failure("invalid_amount", "Amount exceeds the Zcash monetary range.")
                })
            }
        })
        .transpose()?;
    let memo = r
        .memo
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(|m| {
            MemoBytes::from_bytes(m.as_bytes())
                .map_err(|_| Failure("invalid_memo", "Memo must fit within 512 UTF-8 bytes."))
        })
        .transpose()?;
    if r.label.as_ref().is_some_and(|s| s.len() > 256)
        || r.message.as_ref().is_some_and(|s| s.len() > 1024)
    {
        return Err(Failure(
            "invalid_request",
            "Payment description is too long.",
        ));
    }
    let payment = zip321::Payment::new(
        addr,
        amount,
        memo,
        r.label.clone(),
        r.message.clone(),
        vec![],
    )
    .map_err(|_| {
        Failure(
            "invalid_request",
            "This recipient cannot receive the requested memo.",
        )
    })?;
    let request = zip321::TransactionRequest::new(vec![payment])
        .map_err(|_| Failure("invalid_request", "The payment request is invalid."))?;
    Ok(json!({"uri":request.to_uri()}))
}
fn detail(t: BrowserZcashTransactionSummary) -> Value {
    json!({"txid":t.txid,"minedHeight":t.mined_height,"expiryHeight":t.expiry_height,"amountZatoshis":t.account_balance_delta_zatoshis,"feeZatoshis":t.fee_paid_zatoshis,"totalSpentZatoshis":t.total_spent_zatoshis,"totalReceivedZatoshis":t.total_received_zatoshis,"spentNoteCount":t.spent_note_count,"sentNoteCount":t.sent_note_count,"receivedNoteCount":t.received_note_count,"memoCount":t.memo_count,"memos":t.received_memos,"hasChange":t.has_change,"shielding":t.is_shielding,"expired":t.expired_unmined,"status":if t.mined_height.is_some(){"confirmed"}else if t.expired_unmined{"expired"}else{"pending"}})
}

/// Both explicit exchange recovery and public discovery verify mined history before UTXOs.
pub(super) async fn import_history(
    db: &mut BrowserWalletDb, c: &mut CompactTxStreamerClient<tonic::transport::Channel>,
    address: &str, start: u32, end: u32,
) -> Result<()> {
    let mut stream = c
        .get_taddress_transactions(TransparentAddressBlockFilter {
            address: address.to_owned(),
            range: Some(BlockRange {
                start: Some(BlockId {
                    height: u64::from(start),
                    hash: vec![],
                }),
                end: Some(BlockId {
                    height: u64::from(end),
                    hash: vec![],
                }),
                pool_types: vec![],
            }),
        })
        .await
        .map_err(network_error)?
        .into_inner();
    let mut rows = Vec::new();
    let mut total = 0usize;
    while let Some(tx) = stream.message().await.map_err(network_error)? {
        total = total.checked_add(tx.data.len()).ok_or(Failure(
            "response_limit",
            "Transparent history is too large.",
        ))?;
        if rows.len() >= 10_000
            || total > 64 * 1024 * 1024
            || tx.data.len() > 2 * 1024 * 1024
            || tx.height < u64::from(start)
            || tx.height > u64::from(end)
        {
            return Err(Failure(
                "invalid_history",
                "The transparent history response is outside the requested bounds.",
            ));
        }
        rows.push((tx.height as u32, tx.data));
    }
    db.import_transparent_transactions(&rows)
        .map_err(db_error)?;
    Ok(())
}
pub(super) async fn import_utxos(
    db: &mut BrowserWalletDb, c: &mut CompactTxStreamerClient<tonic::transport::Channel>,
    address: &str,
) -> Result<()> {
    let mut stream = c
        .get_address_utxos_stream(GetAddressUtxosArg {
            addresses: vec![address.to_owned()],
            start_height: 0,
            max_entries: 10_001,
        })
        .await
        .map_err(network_error)?
        .into_inner();
    let mut utxos = Vec::new();
    while let Some(utxo) = stream.message().await.map_err(network_error)? {
        if utxos.len() >= 10_000 || utxo.address != address {
            return Err(Failure(
                "invalid_utxos",
                "The server returned an excessive or unrelated UTXO response.",
            ));
        }
        utxos.push(utxo.encode_to_vec());
    }
    db.import_transparent_utxos(&utxos).map_err(db_error)?;
    Ok(())
}
fn sync_transparent(s: &mut Session) -> Result<Value> {
    if !enabled(s)? {
        return Err(Failure(
            "privacy_consent_required",
            "Enable transparent discovery before sharing your public receiver with the lightwallet server.",
        ));
    }
    let scanned =
        s.db.wallet_summary()
            .map_err(db_error)?
            .ok_or(Failure(
                "sync_required",
                "Scan the shielded wallet before transparent discovery.",
            ))?
            .fully_scanned_height;
    let address = s
        .vault
        .zcash_account(s.network, 0)
        .map_err(vault_error)?
        .transparent_address;
    s.proposal = None;
    runtime()?.block_on(async {
        tokio::time::timeout(NETWORK_TIMEOUT, async {
            let mut c = CompactTxStreamerClient::connect(session_endpoint(s)?)
                .await
                .map_err(network_error)?;
            let info = c
                .get_lightd_info(Empty {})
                .await
                .map_err(network_error)?
                .into_inner();
            sync_rpc::verify_server(s.network, &info, &c).await?;
            if info.chain_name
                != match s.network {
                    Network::Mainnet => "main",
                    Network::Testnet => "test",
                }
            {
                return Err(Failure(
                    "network_mismatch",
                    "The server returned another network.",
                ));
            }
            if !info.taddr_support {
                return Err(Failure(
                    "unsupported_server",
                    "The server does not support transparent discovery.",
                ));
            }
            let previous = transparent_height(s)?;
            let start = previous.map_or(s.birthday, |h| h.saturating_add(1));
            let end = start.saturating_add(9_999).min(scanned);
            if start <= scanned {
                import_history(&mut s.db, &mut c, &address, start, end).await?;
            }
            if end == scanned || previous == Some(scanned) {
                import_utxos(&mut s.db, &mut c, &address).await?;
            }
            s.db.set_native_metadata("transparent_height", &end.to_string())
                .map_err(db_error)?;
            persist(s)?;
            Ok(())
        })
        .await
        .map_err(network_error)?
    })?;
    public_status(s)
}
fn enhance_memos(s: &mut Session) -> Result<Value> {
    let height =
        s.db.wallet_summary()
            .map_err(db_error)?
            .ok_or(Failure(
                "sync_required",
                "Sync the wallet before loading transaction memos.",
            ))?
            .fully_scanned_height;
    let ids =
        s.db.transaction_enhancement_requests(10)
            .map_err(db_error)?;
    let count = runtime()?.block_on(async {
        tokio::time::timeout(NETWORK_TIMEOUT, async {
            let mut c = CompactTxStreamerClient::connect(session_endpoint(s)?)
                .await
                .map_err(network_error)?;
            let mut count = 0u32;
            let info = c
                .get_lightd_info(Empty {})
                .await
                .map_err(network_error)?
                .into_inner();
            sync_rpc::verify_server(s.network, &info, &c).await?;
            if info.chain_name
                != match s.network {
                    Network::Mainnet => "main",
                    Network::Testnet => "test",
                }
            {
                return Err(Failure(
                    "network_mismatch",
                    "The server returned another network.",
                ));
            }
            for id in ids {
                let parsed = zcash_protocol::TxId::from_hex(&id)
                    .ok_or(Failure("invalid_transaction", "Invalid transaction ID."))?;
                let tx = c
                    .get_transaction(TxFilter {
                        block: None,
                        index: 0,
                        hash: parsed.as_ref().to_vec(),
                    })
                    .await
                    .map_err(network_error)?
                    .into_inner();
                if tx.height == 0 || tx.height > u64::from(height) {
                    continue;
                }
                s.db.enhance_transaction(&id, tx.height as u32, &tx.data)
                    .map_err(db_error)?;
                count += 1;
            }
            persist(s)?;
            Ok(count)
        })
        .await
        .map_err(network_error)?
    })?;
    Ok(
        json!({"updated":count,"remaining":s.db.transaction_enhancement_requests(100).map_err(db_error)?.len()}),
    )
}
fn rescan(r: &Request, s: &mut Session) -> Result<Value> {
    if r.confirm != Some(true) {
        return Err(Failure(
            "confirmation_required",
            "Confirm rebuilding this wallet's derived scan history.",
        ));
    }
    if s.db
        .native_metadata("submission_status")
        .map_err(db_error)?
        .as_deref()
        == Some("submission_unknown")
        || bonsai::has_pending(&s.db)?
        || s.db
            .native_has_unresolved_transactions()
            .map_err(db_error)?
    {
        return Err(Failure(
            "pending_transaction",
            "Wait until outstanding transactions are resolved before rescanning.",
        ));
    }
    s.proposal = None;
    s.bonsai_proposal = None;
    s.last_sync = None;
    if s.db.wallet_summary().map_err(db_error)?.is_none() {
        return public_status(s);
    }
    let checkpoint = s.birthday.saturating_sub(1);
    runtime()?.block_on(async {
        tokio::time::timeout(NETWORK_TIMEOUT, async {
            let mut c = CompactTxStreamerClient::connect(session_endpoint(s)?)
                .await
                .map_err(network_error)?;
            let info = c
                .get_lightd_info(Empty {})
                .await
                .map_err(network_error)?
                .into_inner();
            sync_rpc::verify_server(s.network, &info, &c).await?;
            if info.chain_name
                != match s.network {
                    Network::Mainnet => "main",
                    Network::Testnet => "test",
                }
            {
                return Err(Failure(
                    "network_mismatch",
                    "The server returned another network.",
                ));
            }
            let tree = tree_state_at(&mut c, s.network, checkpoint).await?;
            if tree.height != u64::from(checkpoint) {
                return Err(Failure(
                    "invalid_checkpoint",
                    "The server returned an unexpected checkpoint.",
                ));
            }
            // Rebuild only derived data. Deep birthday rewinds may lie before retained
            // shard checkpoints; a fresh database avoids pretending such a rewind worked.
            let mut replacement = BrowserWalletDb::create(s.network).map_err(db_error)?;
            let viewing = s
                .vault
                .zcash_unified_full_viewing_key(s.network, 0)
                .map_err(vault_error)?;
            replacement
                .ensure_account("Zucchini", &viewing, &tree.encode_to_vec())
                .map_err(db_error)?;
            for key in [
                "birthday",
                bonsai::KEY,
                "transparent_enabled",
                "rpc_endpoint",
                "last_submission",
                "submission_status",
                "submission_context",
                "swap_submissions",
                "intents_funding_submissions",
                "buy_authorizations",
                "app:swap-orders-v1",
                "app:buy-orders-v1",
                "app:x-binding-v1",
            ] {
                if let Some(value) = s.db.native_metadata(key).map_err(db_error)? {
                    replacement
                        .set_native_metadata(key, &value)
                        .map_err(db_error)?;
                }
            }
            // A process stop can occur between native signing and the UI saving the
            // signature. Keep the native approval for every locally reviewed plan.
            if let Some(raw) = s.db.native_metadata("app:buy-orders-v1").map_err(db_error)? {
                if let Some(orders) = serde_json::from_str::<Value>(&raw).map_err(db_error)?.as_array() {
                    for order in orders {
                        if let Some(id) = order.pointer("/_local/settlement/result/plan/planId").and_then(Value::as_str) {
                            let key = format!("buy_settlement_authorization:{id}");
                            if let Some(value) = s.db.native_metadata(&key).map_err(db_error)? {
                                replacement.set_native_metadata(&key, &value).map_err(db_error)?;
                            }
                        }
                    }
                }
            }
            replacement
                .set_native_metadata("last_hash", &tree.hash.to_ascii_lowercase())
                .map_err(db_error)?;
            let previous = std::mem::replace(&mut s.db, replacement);
            let previous_tip = s.tip.take();
            if let Err(error) = persist(s) {
                s.db = previous;
                s.tip = previous_tip;
                return Err(error);
            }
            Ok(())
        })
        .await
        .map_err(network_error)?
    })?;
    public_status(s)
}
pub(super) fn handle(r: &Request, s: &mut Session) -> Result<Value> {
    match r.operation.as_str() {
        "readAppData" | "writeAppData" => {
            let key = r
                .key
                .as_deref()
                .filter(|k| matches!(*k, "swap-orders-v1" | "buy-orders-v1" | "x-binding-v1"))
                .ok_or(Failure(
                    "invalid_app_data",
                    "Unsupported application record.",
                ))?;
            let key = format!("app:{key}");
            if r.operation == "writeAppData" {
                let value = r
                    .value
                    .as_deref()
                    .ok_or(Failure("invalid_app_data", "Provide a JSON record."))?;
                if value.len() > 65536 || serde_json::from_str::<Value>(value).is_err() {
                    return Err(Failure(
                        "invalid_app_data",
                        "Application record must be JSON within 64 KiB.",
                    ));
                }
                if s.path.is_none() {
                    return Err(Failure(
                        "wallet_storage",
                        "Durable wallet storage is required.",
                    ));
                }
                s.db.set_native_metadata(&key, value).map_err(db_error)?;
                persist(s)?;
            }
            Ok(json!({"value":s.db.native_metadata(&key).map_err(db_error)?}))
        }
        "configureEndpoint" => {
            let text = r.endpoint.as_deref().ok_or(Failure(
                "invalid_endpoint",
                "Provide an HTTPS lightwalletd endpoint.",
            ))?;
            let url = url::Url::parse(text)
                .map_err(|_| Failure("invalid_endpoint", "Provide a valid HTTPS endpoint."))?;
            if text.len() > 2048
                || url.scheme() != "https"
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || url.path() != "/"
            {
                return Err(Failure(
                    "invalid_endpoint",
                    "Use an HTTPS server origin without credentials, paths, query or fragment.",
                ));
            }
            let normalized = url.as_str().trim_end_matches('/');
            latest_tip_at(s.network, normalized)?;
            s.db.set_native_metadata("rpc_endpoint", normalized)
                .map_err(db_error)?;
            s.proposal = None;
            s.sync_connection = None;
            s.last_sync = None;
            s.tip = None;
            persist(s)?;
            public_status(s)
        }
        "parsePaymentRequest" => parse_payment(r, s),
        "buildPaymentRequest" => build_payment(r, s),
        "transactionDetail" => {
            let txid = r
                .txid
                .as_deref()
                .ok_or(Failure("invalid_transaction", "Choose a transaction."))?;
            s.db.native_transaction_detail(txid)
                .map_err(db_error)?
                .map(detail)
                .ok_or(Failure(
                    "transaction_not_found",
                    "This wallet has no matching transaction.",
                ))
        }
        "refreshMemos" => enhance_memos(s),
        "rescan" => rescan(r, s),
        "setTransparentDiscovery" => {
            let enabled = r.enabled.ok_or(Failure(
                "invalid_request",
                "Set the transparent-discovery preference explicitly.",
            ))?;
            s.db.set_native_metadata(
                "transparent_enabled",
                if enabled { "true" } else { "false" },
            )
            .map_err(db_error)?;
            s.proposal = None;
            persist(s)?;
            public_status(s)
        }
        "syncTransparent" => sync_transparent(s),
        "proposeMigration" => {
            require_reviewable(s)?;
            let pool = match r.source_pool.as_deref() {
                Some("sapling") => zcash_protocol::ShieldedPool::Sapling,
                Some("orchard") => zcash_protocol::ShieldedPool::Orchard,
                _ => {
                    return Err(Failure(
                        "invalid_pool",
                        "Choose Sapling or Orchard for explicit migration.",
                    ));
                }
            };
            let value =
                s.db.propose_pool_migration(&s.address, pool)
                    .map_err(db_error)?;
            let id = token();
            let mut result = transfer_review_json(&id, BrowserWalletDb::transfer_review(&value));
            result["kind"] = json!("migration");
            s.proposal = Some(Proposal {
                id,
                value: ProposalValue::Transfer(value),
                created: Instant::now(),
                context: None,
            });
            Ok(result)
        }
        "proposeMax" => {
            require_reviewable(s)?;
            let recipient = r
                .recipient
                .as_deref()
                .ok_or(Failure("invalid_recipient", "Enter a recipient address."))?;
            let value =
                s.db.propose_max_transfer(recipient, r.memo.as_deref().map(str::as_bytes))
                    .map_err(|_| {
                        Failure(
                            "proposal_failed",
                            "Unable to prepare maximum spend for this recipient and balance.",
                        )
                    })?;
            let review = BrowserWalletDb::transfer_review(&value);
            if review.destination_pool == "transparent" && r.allow_transparent != Some(true) {
                return Err(Failure(
                    "transparent_disclosure_required",
                    "Confirm that the recipient address and amount will be public.",
                ));
            }
            let id = token();
            let result = transfer_review_json(&id, review);
            s.proposal = Some(Proposal {
                id,
                value: ProposalValue::Transfer(value),
                created: Instant::now(),
                context: checked_proposal_context(r, s)?,
            });
            Ok(result)
        }
        "proposeShielding" | "proposeTexRefund" => {
            require_reviewable(s)?;
            let source = if r.operation == "proposeTexRefund" {
                tex::refund_address(r, s)?
            } else {
                if !enabled(s)? || transparent_height(s)? != s.tip {
                    return Err(Failure(
                        "transparent_sync_required",
                        "Enable and finish transparent discovery before shielding.",
                    ));
                }
                s.vault.zcash_account(s.network, 0).map_err(vault_error)?.transparent_address
            };
            let value = s.db.propose_shielding(&source).map_err(|_| {
                Failure(
                    "proposal_failed",
                    "No eligible transparent balance can be shielded yet.",
                )
            })?;
            let review = BrowserWalletDb::shielding_review(&value);
            let id = token();
            let result = json!({"proposalId":id,"kind":"shielding","recipient":s.address,"sourceAddress":review.from_address,"amountZatoshis":review.amount_zatoshis,"feeZatoshis":review.fee_zatoshis,"memo":null,"targetHeight":review.target_height,"expiresAt":expiry(),"expiresInSeconds":120,"sourcePools":["transparent"],"destinationPool":review.destination_pool,"changePools":[review.destination_pool],"sendMax":true});
            s.proposal = Some(Proposal {
                id,
                value: ProposalValue::Shielding(value),
                created: Instant::now(),
                context: checked_proposal_context(r, s)?,
            });
            Ok(result)
        }
        _ => Err(Failure(
            "unsupported_operation",
            "Unsupported wallet operation.",
        )),
    }
}

pub(super) fn proposal_context(r: &Request) -> Result<Option<Value>> {
    match (&r.context_order_id, r.context_expires_at, &r.context_kind) {
        (None, None, None) => Ok(None),
        (Some(id), Some(expires), Some(kind))
            if (kind == "swap_deposit"
                || (kind == "intents_funding"
                    && r.operation == "propose"
                    && r.identity_version == Some(2)))
                && id.len() == 36
                && id.bytes().enumerate().all(|(i, b)| {
                    if [8, 13, 18, 23].contains(&i) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                }) =>
        {
            let mut value =
                json!({"orderId":id.to_ascii_lowercase(),"expiresAt":expires,"kind":kind});
            if kind == "intents_funding" {
                value["identityVersion"] = json!(r.identity_version.unwrap_or(1));
                if let Some(ledger) = &r.ledger {
                    if ledger != "confidential" {
                        return Err(Failure("invalid_context", "Invalid Intents ledger."));
                    }
                    value["ledger"] = json!(ledger);
                }
            }
            check_context(Some(&value))?;
            Ok(Some(value))
        }
        _ => Err(Failure(
            "invalid_context",
            "The swap order context is invalid.",
        )),
    }
}
pub(super) fn check_context(context: Option<&Value>) -> Result<()> {
    if let Some(context) = context {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Failure("invalid_clock", "Check the device clock."))?
            .as_secs();
        if context["expiresAt"]
            .as_u64()
            .is_none_or(|expires| expires <= now)
        {
            return Err(Failure(
                "expired_order",
                "The deposit order expired. Create and review a new order.",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod context_tests {
    use super::*;
    #[test]
    fn order_context_is_complete_and_expiry_enforced() {
        let request = |v: Value| serde_json::from_value::<Request>(v).unwrap();
        assert!(
            proposal_context(&request(json!({"operation":"propose"})))
                .unwrap()
                .is_none()
        );
        assert!(
            proposal_context(&request(
                json!({"operation":"propose","contextOrderId":"bad"})
            ))
            .is_err()
        );
        let future = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 600;
        let context=proposal_context(&request(json!({"operation":"propose","contextOrderId":"12345678-1234-1234-1234-123456789abc","contextKind":"swap_deposit","contextExpiresAt":future}))).unwrap();
        assert_eq!(context.as_ref().unwrap()["expiresAt"], future);
        assert!(check_context(Some(&json!({"expiresAt":1}))).is_err());
        for operation in ["proposeShielding", "proposeMax", "proposeMigration"] {
            assert!(proposal_context(&request(json!({"operation":operation,"contextOrderId":"12345678-1234-1234-1234-123456789abc","contextKind":"intents_funding","contextExpiresAt":future,"identityVersion":2}))).is_err());
        }
    }
}

pub(super) fn swap_submissions(s: &Session) -> Result<Value> {
    match s.db.native_metadata("swap_submissions").map_err(db_error)? {
        None => Ok(json!({})),
        Some(raw) => {
            let parsed: Value = serde_json::from_str(&raw).map_err(db_error)?;
            if !parsed.is_object() {
                return Err(Failure(
                    "wallet_storage",
                    "Invalid saved submission records.",
                ));
            }
            Ok(parsed)
        }
    }
}
pub(super) fn checked_proposal_context(r: &Request, s: &Session) -> Result<Option<Value>> {
    let context = proposal_context(r)?;
    if let Some(ref context) = context {
        check_unused_context(s, context)?;
    }
    Ok(context)
}
pub(super) fn check_unused_context(s: &Session, context: &Value) -> Result<()> {
    let map = context_submissions(s, context)?;
    let id = context["orderId"]
        .as_str()
        .ok_or(Failure("invalid_context", "Invalid order context."))?;
    if map
        .as_object()
        .unwrap()
        .keys()
        .any(|saved| saved.eq_ignore_ascii_case(id))
    {
        return Err(Failure(
            "order_already_funded",
            "This order already has a saved transaction. Check its status.",
        ));
    }
    if map.as_object().unwrap().len() >= 256 {
        return Err(Failure(
            "order_limit",
            "The durable swap submission limit has been reached.",
        ));
    }
    Ok(())
}
pub(super) fn record_swap_submission(
    s: &mut Session,
    context: Option<&Value>,
    txid: &str,
) -> Result<()> {
    if let Some(context) = context {
        check_unused_context(s, context)?;
        let mut map = context_submissions(s, context)?;
        let id = context["orderId"].as_str().unwrap();
        map[id] = json!({"txid":txid,"status":"submission_unknown","context":context});
        s.db.set_native_metadata(context_metadata_key(context)?, &map.to_string())
            .map_err(db_error)?;
    }
    Ok(())
}
fn context_metadata_key(context: &Value) -> Result<&'static str> {
    match context["kind"].as_str() {
        Some("swap_deposit") => Ok("swap_submissions"),
        Some("intents_funding") => Ok("intents_funding_submissions"),
        _ => Err(Failure("invalid_context", "Invalid payment context.")),
    }
}
fn context_submissions(s: &Session, context: &Value) -> Result<Value> {
    read_submissions(s, context_metadata_key(context)?)
}
fn read_submissions(s: &Session, key: &str) -> Result<Value> {
    match s.db.native_metadata(key).map_err(db_error)? {
        None => Ok(json!({})),
        Some(raw) => {
            let value: Value = serde_json::from_str(&raw).map_err(db_error)?;
            if !value.is_object() {
                return Err(Failure(
                    "wallet_storage",
                    "Invalid saved submission records.",
                ));
            }
            Ok(value)
        }
    }
}
pub(super) fn intents_funding_submissions(s: &Session) -> Result<Value> {
    read_submissions(s, "intents_funding_submissions")
}
pub(super) fn update_swap_submission(s: &mut Session, txid: &str, status: &str) -> Result<()> {
    for key in ["swap_submissions", "intents_funding_submissions"] {
        let mut map = read_submissions(s, key)?;
        let mut changed = false;
        for record in map.as_object_mut().unwrap().values_mut() {
            if record["txid"] == txid {
                record["status"] = json!(status);
                changed = true;
            }
        }
        if changed {
            s.db.set_native_metadata(key, &map.to_string())
                .map_err(db_error)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod swap_record_tests {
    use super::*;
    #[test]
    fn saved_orders_cannot_be_funded_twice_after_reopen() {
        let _test_sessions = session_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let req = json!({"operation":"import","network":"testnet","mnemonic":"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about","databasePath":dir.path().join("wallet")});
        let opened: Value = serde_json::from_str(&call_json(&req.to_string())).unwrap();
        let id = opened["result"]["sessionId"].as_str().unwrap();
        let context = json!({"orderId":"12345678-1234-1234-1234-123456789abc","kind":"swap_deposit","expiresAt":9999999999u64});
        {
            let mut sessions = sessions().lock().unwrap();
            let s = sessions.get_mut(id).unwrap();
            assert!(check_unused_context(s, &context).is_ok());
            record_swap_submission(s, Some(&context), &"12".repeat(32)).unwrap();
            assert!(check_unused_context(s, &context).is_err());
            let mut upper = context.clone();
            upper["orderId"] = json!(context["orderId"].as_str().unwrap().to_ascii_uppercase());
            assert!(check_unused_context(s, &upper).is_err());
            update_swap_submission(s, &"12".repeat(32), "submitted").unwrap();
            persist(s).unwrap();
        }
        call_json(&json!({"operation":"lock","sessionId":id}).to_string());
        let opened: Value = serde_json::from_str(&call_json(&req.to_string())).unwrap();
        let id = opened["result"]["sessionId"].as_str().unwrap();
        {
            let mut sessions = sessions().lock().unwrap();
            let s = sessions.get_mut(id).unwrap();
            assert!(check_unused_context(s, &context).is_err());
            assert_eq!(
                swap_submissions(s).unwrap()[context["orderId"].as_str().unwrap()]["status"],
                "submitted"
            );
        }
        call_json(&json!({"operation":"lock","sessionId":id}).to_string());
    }
}

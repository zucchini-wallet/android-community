//! Explicit manual legacy-transparent spends and ZIP 320 exchange payments.
//! Neither payment contexts nor the normal shielded-only proposal path opt into these.
use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use zcash_keys::address::Address;

pub(super) const KEY: &str = "tex_last_pair";
pub(super) const REFUND_TIP: &str = "tex_refund_height";
const PRIVATE_ONLY: Failure = Failure("invalid_context", "Choose the funding source in Send.");
const RECOVER: Failure = Failure(
    "submission_unknown",
    "The exchange payment is saved. Resume it in Activity before sending again.",
);

fn require_manual(r: &Request) -> Result<()> {
    if r.context_kind.is_some()
        || r.context_order_id.is_some()
        || r.context_expires_at.is_some()
        || r.buy_order_id.is_some()
        || r.swap_order_id.is_some()
        || r.ledger.is_some()
    {
        return Err(PRIVATE_ONLY);
    }
    Ok(())
}

pub(super) fn propose(r: &Request, s: &mut Session) -> Result<Value> {
    require_manual(r)?;
    let public = match r.source_pool.as_deref() {
        Some("transparent") => true,
        Some("shielded") => false,
        _ => return Err(PRIVATE_ONLY),
    };
    let recipient = r
        .recipient
        .as_deref()
        .ok_or(Failure("invalid_recipient", "Enter a recipient address."))?;
    let addr = parity::verified_address(s, recipient)?;
    let exchange = matches!(
        Address::try_from_zcash_address(&s.network.consensus_parameters(), addr.clone()),
        Ok(Address::Tex(_))
    );
    let bonsai = s.db.is_bonsai_recipient(recipient);
    if bonsai && r.allow_transparent != Some(true) {
        return Err(Failure(
            "transparent_disclosure_required",
            "Confirm that the Bonsai address and amount will be public.",
        ));
    }
    if (public || exchange || addr.is_transparent_only()) && r.allow_transparent != Some(true) {
        return Err(Failure(
            "transparent_disclosure_required",
            "Confirm the public address disclosure before continuing.",
        ));
    }
    let max = r.operation == "proposeManualMax";
    let memo = r.memo.as_deref().filter(|m| !m.is_empty());
    if bonsai && (public || memo.is_some()) {
        return Err(Failure(
            "invalid_request",
            "Choose shielded funds and remove the memo to pay a Bonsai address.",
        ));
    }
    if exchange && (max || memo.is_some()) {
        return Err(Failure(
            "invalid_request",
            "Exchange addresses require an exact amount and no memo.",
        ));
    }
    if (max && r.amount_zatoshis.is_some()) || (!max && r.amount_zatoshis.unwrap_or(0) == 0) {
        return Err(Failure("invalid_amount", "Choose an amount or Max."));
    }
    parity::require_reviewable(s)?;
    if bonsai {
        return propose_bonsai(s, recipient, r.amount_zatoshis, max);
    }
    if public && (!parity::enabled(s)? || parity::transparent_height(s)? != s.tip) {
        return Err(Failure(
            "transparent_sync_required",
            "Enable and sync the public balance before using it.",
        ));
    }
    let value =
        s.db.propose_manual_transfer(
            recipient,
            r.amount_zatoshis,
            memo.map(str::as_bytes),
            max,
            public,
        )
        .map_err(|_| {
            Failure(
                "proposal_failed",
                "Check the recipient, amount, memo and selected balance.",
            )
        })?;
    let review = BrowserWalletDb::transfer_review(&value);
    let both = match (review.first_fee_zatoshis, review.second_fee_zatoshis) {
        (Some(a), Some(b)) if a.checked_add(b) == Some(review.fee_zatoshis) => true,
        (None, None) => false,
        _ => return Err(PRIVATE_ONLY),
    };
    if both != (exchange && !public)
        || review.source_pools.is_empty()
        || review
            .source_pools
            .iter()
            .any(|pool| (pool == "transparent") != public)
        || (review.destination_pool == "transparent" && r.allow_transparent != Some(true))
    {
        return Err(PRIVATE_ONLY);
    }
    let id = token();
    let mut result = parity::transfer_review_json(&id, review);
    result["firstFeeZatoshis"] = json!(review.first_fee_zatoshis);
    result["secondFeeZatoshis"] = json!(review.second_fee_zatoshis);
    if public {
        result["sourceAddress"] = json!(
            s.vault
                .zcash_account(s.network, 0)
                .map_err(vault_error)?
                .transparent_address
        );
    }
    s.proposal = Some(Proposal {
        id,
        value: ProposalValue::Transfer(value),
        created: Instant::now(),
        context: None,
    });
    Ok(result)
}

// This is a shielded spend to a public v7 destination. Never ask a lightwallet
// server to look up the recipient or consume an existing Bonsai balance here.
const BONSAI_REVIEW: Failure = Failure(
    "proposal_failed",
    "Review the Bonsai address, amount and fee again.",
);

fn propose_bonsai(
    s: &mut Session,
    recipient: &str,
    amount: Option<u64>,
    max: bool,
) -> Result<Value> {
    let tip = s.tip.ok_or(BONSAI_REVIEW)?;
    bonsai::require_activated(s.network, tip)?;
    let proposal = s.db.propose_ironwood_bonsai(recipient, amount, max).map_err(|e| {
        if e.to_string().contains("Insufficient spendable Ironwood") {
            Failure("insufficient_funds", "Check your spendable Ironwood balance. Move older shielded funds to Ironwood first.")
        } else {
            BONSAI_REVIEW
        }
    })?;
    let review = proposal.review();
    let change = proposal.change_zatoshis();
    if review.recipient != recipient
        || review.destination_pool != "transparent"
        || review.source_pools != ["ironwood"]
        || review.memo.is_some()
        || review.target_height != next_block_height(tip)?
        || review.send_max != max
        || review.amount_zatoshis == 0
        || amount.is_some_and(|n| n != review.amount_zatoshis)
        || (max && change != 0)
        || if change == 0 {
            !review.change_pools.is_empty()
        } else {
            review.change_pools != ["ironwood"]
        }
    {
        return Err(BONSAI_REVIEW);
    }
    let id = token();
    let mut result = parity::transfer_review_json(&id, review);
    result["bonsaiDestination"] = json!(true);
    result["changeZatoshis"] = json!(change);
    s.proposal = Some(Proposal {
        id,
        value: ProposalValue::IronwoodBonsai(Box::new(proposal)),
        created: Instant::now(),
        context: None,
    });
    Ok(result)
}

// Save the signed bytes and spent-note locks through the normal encrypted
// submission journal. An interrupted approval retries the same v7 transaction.
pub(super) fn sign_bonsai(
    s: &mut Session,
    proposal: &zucchini_wallet_browser_db::BrowserBonsaiFundingProposal,
    tip: u32,
) -> Result<zucchini_wallet_browser_db::BrowserZcashAuthorizedTransaction> {
    bonsai::require_activated(s.network, tip)?;
    if proposal.review().target_height != next_block_height(tip)? {
        return Err(BONSAI_REVIEW);
    }
    let tx =
        s.db.authorize_ironwood_bonsai(proposal, &s.vault)
            .map_err(|_| BONSAI_REVIEW)?;
    verify_saved_transaction(s.network, tip, &tx.raw_transaction)?;
    s.db.set_native_metadata(KEY, "").map_err(db_error)?;
    s.db.set_native_metadata("last_submission", &tx.txid)
        .map_err(db_error)?;
    s.db.set_native_metadata("submission_status", "submission_unknown")
        .map_err(db_error)?;
    s.db.set_native_metadata("submission_context", "null")
        .map_err(db_error)?;
    persist(s)?;
    Ok(tx)
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Funding,
    Delivery,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Pair {
    funding: String,
    delivery: String,
    stage: Stage,
    digest: [u8; 32],
    expiry: u32,
}

// A modern Zcash txid alone does not bind the authorization bytes.
fn pair_digest(first: &[u8], second: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"zucchini:tex:v1")
        .chain_update(Sha256::digest(first))
        .chain_update(Sha256::digest(second))
        .finalize()
        .into()
}

impl Pair {
    fn save(&self, db: &mut BrowserWalletDb) -> Result<()> {
        db.set_native_metadata(KEY, &serde_json::to_string(self).map_err(|_| RECOVER)?)
            .map_err(db_error)
    }
    fn journal(&self, db: &mut BrowserWalletDb) -> Result<()> {
        db.set_native_metadata("submission_status", "submission_unknown")
            .map_err(db_error)?;
        db.set_native_metadata("last_submission", &self.delivery)
            .map_err(db_error)?;
        db.set_native_metadata("submission_context", "null")
            .map_err(db_error)?;
        self.save(db)
    }
}

pub(super) fn pending(db: &BrowserWalletDb) -> Result<Option<Pair>> {
    if db
        .native_metadata("submission_status")
        .map_err(db_error)?
        .as_deref()
        != Some("submission_unknown")
    {
        return Ok(None);
    }
    pair_record(db)
}

fn pair_record(db: &BrowserWalletDb) -> Result<Option<Pair>> {
    let Some(raw) = db
        .native_metadata(KEY)
        .map_err(db_error)?
        .filter(|t| !t.is_empty())
    else {
        return Ok(None);
    };
    let pair: Pair = serde_json::from_str(&raw).map_err(|_| RECOVER)?;
    if pair.expiry == 0
        || pair.delivery == pair.funding
        || zcash_protocol::TxId::from_hex(&pair.funding).is_none()
        || zcash_protocol::TxId::from_hex(&pair.delivery).is_none()
        || db
            .native_metadata("last_submission")
            .map_err(db_error)?
            .as_ref()
            != Some(&pair.delivery)
    {
        return Err(RECOVER);
    }
    Ok(Some(pair))
}

// Purely transparent delivery can be invisible to compact-block history. Do
// not lock every send indefinitely when the child is no longer mineable.
// This never asserts that a past payment failed or did not reach the exchange.
pub(super) fn saved_expiry(db: &BrowserWalletDb) -> Result<Option<u32>> {
    Ok(pair_record(db)?.map(|pair| pair.expiry))
}

pub(super) fn status(s: &mut Session) -> Result<Value> {
    let expired =
        s.db.native_metadata("submission_status")
            .map_err(db_error)?
            .as_deref()
            == Some("expired");
    let pair = if expired {
        pair_record(&s.db)?
    } else {
        pending(&s.db)?
    };
    let stage = if expired && pair.is_some() {
        json!("expired")
    } else {
        json!(pair.as_ref().map(|p| p.stage))
    };
    let height =
        s.db.native_metadata(REFUND_TIP)
            .map_err(db_error)?
            .and_then(|n| n.parse::<u32>().ok());
    let refunds = if height.is_some() {
        s.db.tex_refunds()
            .map_err(db_error)?
            .into_iter()
            .filter(|(_, balance)| *balance > 0)
            .map(|(address, balance)| json!({"address":address,"balanceZatoshis":balance}))
            .collect()
    } else {
        Vec::<Value>::new()
    };
    Ok(
        json!({"funding":pair.as_ref().map(|p|&p.funding),"stage":stage,
              "height":height,"refunds":refunds}),
    )
}

pub(super) fn submit(
    s: &mut Session,
    value: &BrowserZcashTransferProposal,
    tip: u32,
) -> Result<Value> {
    let pair = sign_pair(s, value, tip)?;
    deliver(s, pair, false, relay_step)
}

fn sign_pair(s: &mut Session, value: &BrowserZcashTransferProposal, tip: u32) -> Result<Pair> {
    let (first, second) =
        s.db.authorize_tex_transfer(value, &s.vault)
            .map_err(db_error)?;
    let branch = BranchId::try_from(s.network.consensus_branch_id(next_block_height(tip)?))
        .map_err(network_error)?;
    let tx =
        Transaction::read(&second.raw_transaction[..], branch).map_err(|_| STALE_TRANSACTION)?;
    let expiry = u32::from(tx.expiry_height());
    if expiry == 0 {
        return Err(STALE_TRANSACTION);
    }
    let pair = Pair {
        expiry,
        funding: first.txid,
        delivery: second.txid,
        stage: Stage::Funding,
        digest: pair_digest(&first.raw_transaction, &second.raw_transaction),
    };
    pair.journal(&mut s.db)?;
    verify_saved_transaction(s.network, tip, &first.raw_transaction)?;
    verify_saved_transaction(s.network, tip, &second.raw_transaction)?;
    Ok(pair)
}

fn relay_step(s: &mut Session, txid: &str, bytes: &[u8], check_first: bool) -> Result<()> {
    match relay_saved(s, txid, bytes, true, check_first, None) {
        Ok(response) if response.error_code == 0 => Ok(()),
        Err(e @ Failure("transaction_stale", _)) => Err(e),
        _ => Err(RECOVER),
    }
}

pub(super) fn resume(s: &mut Session, pair: Pair) -> Result<Value> {
    deliver(s, pair, true, relay_step)
}

fn deliver(
    s: &mut Session,
    mut pair: Pair,
    retry: bool,
    mut relay: impl FnMut(&mut Session, &str, &[u8], bool) -> Result<()>,
) -> Result<Value> {
    // Never create fresh transactions on retry. Both signed transactions and their
    // locks must be in the encrypted checkpoint before sending either one.
    let first = s.db.transaction_bytes(&pair.funding).map_err(db_error)?;
    let second = s.db.transaction_bytes(&pair.delivery).map_err(db_error)?;
    if pair_digest(&first, &second) != pair.digest {
        return Err(RECOVER);
    }
    persist(s)?;
    // A previously acknowledged parent may have fallen out of the mempool. Check
    // for that exact tx before replaying it; never advance after a lost response.
    relay(s, &pair.funding, &first, retry)?;
    if pair.stage == Stage::Funding {
        pair.stage = Stage::Delivery;
        pair.save(&mut s.db).map_err(|_| RECOVER)?;
        persist(s).map_err(|_| RECOVER)?;
    }
    relay(s, &pair.delivery, &second, retry)?;
    s.db.set_native_metadata("submission_status", "submitted")
        .map_err(|_| RECOVER)?;
    persist(s).map_err(|_| RECOVER)?;
    Ok(json!({"txid":pair.delivery,"fundingTxid":pair.funding,"status":"submitted"}))
}

pub(super) fn scan_refunds(r: &Request, s: &mut Session) -> Result<Value> {
    require_manual(r)?;
    if r.confirm != Some(true) {
        return Err(Failure(
            "privacy_consent_required",
            "Confirm sharing exchange recovery addresses with the selected server.",
        ));
    }
    // A scan can resolve an interrupted transfer. It is read-only on the network,
    // distinct from ordinary transparent discovery, and never runs in the background.
    if s.path.is_none() || public_status(s)?["synchronized"] != true {
        return Err(Failure(
            "sync_required",
            "Finish syncing before checking exchange refunds.",
        ));
    }
    let tip = s.tip.ok_or_else(|| network_error(()))?;
    s.proposal = None;
    s.db.set_native_metadata(REFUND_TIP, "").map_err(db_error)?;
    runtime()?.block_on(async {
        tokio::time::timeout(Duration::from_secs(120), async {
            let mut c = CompactTxStreamerClient::connect(session_endpoint(s)?)
                .await
                .map_err(network_error)?;
            let info = c
                .get_lightd_info(Empty {})
                .await
                .map_err(network_error)?
                .into_inner();
            sync_rpc::verify_server(s.network, &info, &c).await?;
            if !info.taddr_support || info.block_height < u64::from(tip) {
                return Err(Failure(
                    "unsupported_server",
                    "Choose a synchronized server with transparent history.",
                ));
            }
            let mut checked = std::collections::BTreeSet::new();
            // Re-derive after each batch. A restored seed can reveal used receivers
            // at the end of its gap, extending the next set to inspect.
            loop {
                let receivers = s.db.tex_receivers(true).map_err(db_error)?;
                let addresses = receivers
                    .into_iter()
                    .filter(|a| checked.insert(a.clone()))
                    .collect::<Vec<_>>();
                if addresses.is_empty() {
                    break;
                }
                if checked.len() > 512 {
                    return Err(Failure(
                        "response_limit",
                        "Too many exchange addresses for one scan.",
                    ));
                }
                for address in &addresses {
                    parity::import_history(&mut s.db, &mut c, address, s.birthday, tip).await?;
                }
                for address in &addresses {
                    parity::import_utxos(&mut s.db, &mut c, address).await?;
                }
            }
            Ok(())
        })
        .await
        .map_err(network_error)?
    })?;
    if let Some(pair) = pair_record(&s.db)?
        && s.db
            .native_transaction_detail(&pair.delivery)
            .map_err(db_error)?
            .is_some_and(|d| d.mined_height.is_some())
    {
        s.db.set_native_metadata("submission_status", "submitted")
            .map_err(db_error)?;
    }
    s.db.set_native_metadata(REFUND_TIP, &tip.to_string())
        .map_err(db_error)?;
    persist(s)?;
    public_status(s)
}

pub(super) fn refund_address(r: &Request, s: &mut Session) -> Result<String> {
    require_manual(r)?;
    if r.confirm == Some(true)
        && let Some(tip) = s.tip
        && s.db
            .native_metadata(REFUND_TIP)
            .map_err(db_error)?
            .as_deref()
            == Some(tip.to_string().as_str())
        && let Some((address, _)) =
            s.db.tex_refunds()
                .map_err(db_error)?
                .into_iter()
                .find(|(a, b)| *b > 0 && Some(a) == r.recipient.as_ref())
    {
        return Ok(address);
    }
    Err(Failure(
        "invalid_request",
        "Check for exchange refunds again before shielding.",
    ))
}

#[cfg(test)]
#[path = "tex_tests.rs"]
mod tests;

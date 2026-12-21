//! Native-only, reviewed Intents actions. No general ERC-191 signing endpoint.
use super::*;
use crate::intents_journal::{Authorization, LockedJournal};
use zucchini_wallet_vault::confidential_intents::PendingConfidentialIntentsTransfer;
use zucchini_wallet_vault::near_intents::PendingNearIntentsTransfer;

const PRODUCTION_GATEWAY: &str = "https://api.zucchinifi.xyz/v1/";
const STAGING_GATEWAY: &str = "https://staging.example.invalid/v1/";

// Both environments remain readable for recovery. Only the gateway selected
// at build time may issue new confidential authorizations or funding requests.
pub(super) const EXECUTION_GATEWAY: &str = if cfg!(feature = "near-intents-testing-pilot") {
    STAGING_GATEWAY
} else {
    PRODUCTION_GATEWAY
};

pub(super) struct Proposal {
    pending: Option<PendingNearIntentsTransfer>,
    private_pending: Option<PendingConfidentialIntentsTransfer>,
    review: Value,
    payload: String,
    confidential: bool,
    created: Instant,
    identity_version: u32,
}
pub(super) fn funding_clock() -> Result<u64> {
    now()
}
fn now() -> Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_secs())
        .map_err(|_| Failure("invalid_clock", "Check the device clock."))
}
fn invalid() -> Failure {
    Failure(
        "invalid_intents_review",
        "The Intents request does not match the reviewed payment.",
    )
}
fn recovery() -> Failure {
    Failure(
        "intents_recovery_required",
        "Recover the existing Intents payment before authorizing another.",
    )
}
fn value(r: &Request) -> Result<Value> {
    let text = r
        .value
        .as_deref()
        .filter(|text| text.len() <= 65_536)
        .ok_or_else(invalid)?;
    serde_json::from_str(text).map_err(|_| invalid())
}
fn id(value: &Value) -> Result<&str> {
    value["operationId"]
        .as_str()
        .filter(|value| intents_journal::valid_id(value))
        .ok_or_else(invalid)
}
pub(super) fn effective_payment_deadline(operation: &Value) -> Result<u64> {
    let parse = |value: &Value| {
        value
            .as_str()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            .filter(|date| date.timestamp() >= 0)
            .map(|date| date.timestamp() as u64)
    };
    let created = operation["createdAtEpochSeconds"]
        .as_u64()
        .ok_or_else(invalid)?;
    let quote = &operation["quote"];
    let expiry = parse(&quote["deadline"]).ok_or_else(invalid)?;
    let cutoff = if quote["paymentDeadline"].is_null() {
        created.checked_add(600).ok_or_else(invalid)?.min(expiry)
    } else {
        let cutoff = parse(&quote["paymentDeadline"]).ok_or_else(invalid)?;
        if cutoff > expiry
            || cutoff > created.checked_add(900).ok_or_else(invalid)?
            || (operation["mode"] == "preview" && quote["paymentDeadline"] != quote["deadline"])
        {
            return Err(invalid());
        }
        cutoff
    };
    Ok(cutoff)
}
fn require_open_payment_window(operation: &Value) -> Result<()> {
    let clock = now()?;
    if operation["createdAtEpochSeconds"]
        .as_u64()
        .filter(|created| *created <= clock.saturating_add(30))
        .is_none()
    {
        return Err(invalid());
    }
    if clock >= effective_payment_deadline(operation)? {
        return Err(Failure(
            "intents_payment_window_closed",
            "The payment window has ended. Check this request in history.",
        ));
    }
    Ok(())
}
fn terminal_status(operation: &Value) -> Option<&'static str> {
    let evidence = &operation["evidence"];
    if evidence["safeToRetry"] != true {
        return None;
    }
    let has_hashes = |field: &str| {
        evidence[field].as_array().is_some_and(|list| {
            !list.is_empty()
                && list.iter().all(|hash| {
                    hash.as_str()
                        .is_some_and(|hash| !hash.is_empty() && hash.len() <= 256)
                })
        })
    };
    match operation["state"].as_str()? {
        "COMPLETE"
            if evidence["providerStatus"] == "SUCCESS"
                && (if intents_journal::private_conversion(operation) {
                    intents_journal::private_confirmation(operation, "SUCCESS")
                } else {
                    has_hashes("destinationTransactionHashes")
                }) =>
        {
            Some("success")
        }
        "REFUNDED"
            if evidence["providerStatus"] == "REFUNDED"
                && (if operation["ledger"] == "confidential" {
                    intents_journal::private_confirmation(operation, "REFUNDED")
                } else {
                    has_hashes("refundTransactionHashes")
                }) =>
        {
            Some("refunded")
        }
        // The authenticated gateway only sets this after final-chain nonce/deadline checks.
        "EXPIRED" if operation["ledger"] != "confidential" && evidence["safeToRetry"] == true => {
            Some("inert")
        }
        _ => None,
    }
}
fn validate_order(s: &Session, wrapper: &Value, version: u32, confidential: bool) -> Result<()> {
    let order = &wrapper["operation"];
    let request = &order["request"];
    let account = intents_journal::account_id_for_version(s, version)?;
    let operation_id = id(order)?;
    if wrapper["gatewayOrigin"] != PRODUCTION_GATEWAY && wrapper["gatewayOrigin"] != STAGING_GATEWAY
    {
        return Err(invalid());
    }
    if (order["ledger"] == "confidential") != confidential
        || (request["ledger"] == "confidential") != confidential
        || (confidential
            && (version != 2 || order["identityVersion"] != 2 || request["identityVersion"] != 2))
        || (!confidential && (!order["ledger"].is_null() || !request["ledger"].is_null()))
        || order["version"] != 1
        || order["accountId"] != account
        || request["accountId"] != account
        || request["operationId"] != operation_id
        || request["mode"] != "execution"
        || order["mode"] != "execution"
        || !["fund", "pay"].contains(&order["kind"].as_str().unwrap_or_default())
        || order["kind"] != request["kind"]
        || ![
            "QUOTE_PENDING",
            "QUOTED",
            "AWAITING_DEPOSIT",
            "PREPARED",
            "SUBMITTED",
            "PROCESSING",
            "COMPLETE",
            "REFUNDED",
            "FAILED",
            "RECOVERY_REQUIRED",
            "CANCELLED",
            "EXPIRED",
        ]
        .contains(&order["state"].as_str().unwrap_or_default())
        || order["createdAtEpochSeconds"]
            .as_u64()
            .filter(|created| *created <= now().unwrap_or(0).saturating_add(30))
            .is_none()
        || order["updatedAtEpochSeconds"].as_u64().is_none()
        || order["updatedAtEpochSeconds"].as_u64() < order["createdAtEpochSeconds"].as_u64()
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn ensure_removable(s: &Session) -> Result<()> {
    for (version, confidential) in [(1, false), (2, false), (2, true)] {
        intents_funding::reconcile_profile(s, version, confidential)?;
        match fs::symlink_metadata(intents_journal::path_for_profile(s, version, confidential)?) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
            Ok(_) => LockedJournal::open_profile(s, version, confidential)?.ensure_removable()?,
        }
    }
    Ok(())
}
pub(super) fn handle(r: &Request, s: &mut Session) -> Result<Value> {
    let version = identity_version(r)?;
    let confidential = confidential_ledger(r)?;
    if matches!(
        r.operation.as_str(),
        "prepareIntentsTransfer" | "authorizeIntentsTransfer" | "signIntentsOwnershipProof"
    ) {
        if !confidential || s.network != Network::Mainnet {
            s.intents_proposal = None;
            return Err(execution_unavailable());
        }
        let request_id = if r.operation == "signIntentsOwnershipProof" {
            value(r)?["operationId"]
                .as_str()
                .ok_or_else(invalid)?
                .to_string()
        } else if r.operation == "prepareIntentsTransfer" {
            value(r)?["requestId"]
                .as_str()
                .ok_or_else(invalid)?
                .to_string()
        } else {
            r.proposal_id.clone().ok_or_else(invalid)?
        };
        let saved = LockedJournal::open_profile(s, version, confidential)?;
        let allowed = saved
            .journal
            .orders
            .get(&request_id)
            .is_some_and(|order| order["gatewayOrigin"] == EXECUTION_GATEWAY);
        if !allowed {
            s.intents_proposal = None;
            return Err(execution_unavailable());
        }
    }
    handle_inner(r, s)
}
fn execution_unavailable() -> Failure {
    Failure(
        if cfg!(feature = "near-intents-testing-pilot") {
            "intents_testing_pilot_only"
        } else {
            "intents_payments_unavailable"
        },
        "Use this build’s Mainnet private wallet to authorize this operation.",
    )
}
// Offline journal regressions exercise the legacy public signer without exposing a runtime bypass.
#[cfg(test)]
pub(super) fn exercise_journal_signer_for_test(r: &Request, s: &mut Session) -> Result<Value> {
    handle_inner(r, s)
}
fn identity_version(r: &Request) -> Result<u32> {
    match r.identity_version.unwrap_or(1) {
        version @ (1 | 2) => Ok(version),
        _ => Err(invalid()),
    }
}
fn confidential_ledger(r: &Request) -> Result<bool> {
    match r.ledger.as_deref() {
        None => Ok(false),
        Some("confidential") if r.identity_version == Some(2) => Ok(true),
        _ => Err(invalid()),
    }
}
fn handle_inner(r: &Request, s: &mut Session) -> Result<Value> {
    let version = identity_version(r)?;
    let confidential = confidential_ledger(r)?;
    if [
        "readIntentsJournal",
        "removeIntentsOrder",
        "removeIntentsJournal",
    ]
    .contains(&r.operation.as_str())
    {
        intents_funding::reconcile_profile(s, version, confidential)?;
    }
    match r.operation.as_str() {
        "signConfidentialSessionProof" => {
            if !confidential {
                return Err(invalid());
            }
            let salt = r.message.as_deref().ok_or_else(invalid)?;
            let mut entropy = [0u8; 7];
            OsRng.fill_bytes(&mut entropy);
            let proof = s
                .vault
                .sign_confidential_session_proof(salt, &entropy, now()?)
                .map_err(vault_error)?;
            serde_json::from_str(&proof.to_json().map_err(vault_error)?).map_err(|_| invalid())
        }
        "intentsSignerMetadata" => {
            if version == 1 {
                serde_json::to_value(
                    s.vault
                        .near_intents_signer_metadata()
                        .map_err(vault_error)?,
                )
                .map_err(|_| invalid())
            } else {
                serde_json::to_value(
                    s.vault
                        .near_intents_signer_metadata_v2()
                        .map_err(vault_error)?,
                )
                .map_err(|_| invalid())
            }
        }
        "readIntentsJournal" => {
            let saved = LockedJournal::open_profile(s, version, confidential)?;
            Ok(
                json!({"identityVersion":version,"accountId":saved.journal.account_id,"orders":saved.journal.orders.values().collect::<Vec<_>>(),"authorizations":saved.journal.authorizations.values().collect::<Vec<_>>()}),
            )
        }
        "saveIntentsOrder" => {
            let mut wrapper = value(r)?;
            validate_order(s, &wrapper, version, confidential)?;
            let id = id(&wrapper["operation"])?.to_owned();
            let mut saved = LockedJournal::open_profile(s, version, confidential)?;
            let previous = saved.journal.orders.get(&id);
            // Only native Zcash submission creates this immutable recovery binding.
            wrapper["localFunding"] = previous
                .map(|old| old["localFunding"].clone())
                .unwrap_or(Value::Null);
            let mut candidates: Vec<String> = previous
                .and_then(|old| old["originTransactionHashes"].as_array())
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let old_hash = previous.and_then(|old| old["originTransactionHash"].as_str());
            if let Some(hash) = old_hash
                && !candidates.iter().any(|candidate| candidate == hash)
            {
                candidates.push(hash.to_owned());
            }
            let entered = wrapper["originTransactionHash"].as_str().map(str::to_owned);
            if let Some(hash) = entered.as_deref() {
                if wrapper["operation"]["kind"] != "fund"
                    || hash.is_empty()
                    || hash.len() > 128
                    || !hash.bytes().all(|byte| byte.is_ascii_alphanumeric())
                {
                    return Err(invalid());
                }
                if !candidates.iter().any(|candidate| candidate == hash) {
                    candidates.push(hash.to_owned());
                }
            } else if !wrapper["originTransactionHash"].is_null() {
                return Err(invalid());
            }
            if candidates.len() > 8 {
                return Err(Failure(
                    "intents_deposit_candidates_full",
                    "Eight transaction IDs are already saved. Check status to recover the deposit.",
                ));
            }
            // Candidate evidence is append-only; ordinary status saves cannot erase it.
            wrapper["originTransactionHash"] = json!(entered.as_deref().or(old_hash));
            wrapper["originTransactionHashes"] = json!(candidates);
            if !wrapper["authorizationRequested"].is_null()
                && !wrapper["authorizationRequested"].is_boolean()
            {
                return Err(invalid());
            }
            wrapper["authorizationRequested"] = json!(
                wrapper["authorizationRequested"] == true
                    || previous.is_some_and(|old| old["authorizationRequested"] == true)
            );
            let order = &wrapper["operation"];
            if let Some(previous) = saved.journal.orders.get(&id) {
                let old = &previous["operation"];
                if previous["gatewayOrigin"] != wrapper["gatewayOrigin"]
                    || old["request"] != order["request"]
                    || (old["createdAtEpochSeconds"] != order["createdAtEpochSeconds"]
                        && !(old["createdAtEpochSeconds"] == 0
                            && old["state"] == "QUOTE_PENDING"
                            && old["quote"].is_null()
                            && old["authorization"].is_null()))
                    || old["updatedAtEpochSeconds"].as_u64()
                        > order["updatedAtEpochSeconds"].as_u64()
                    || (!old["quote"].is_null() && old["quote"] != order["quote"])
                    || (!old["authorization"].is_null()
                        && old["authorization"] != order["authorization"])
                    || (["COMPLETE", "REFUNDED"]
                        .contains(&old["state"].as_str().unwrap_or_default())
                        && old["state"] != order["state"])
                {
                    return Err(invalid());
                }
            }
            if let Some(authorization) = saved.journal.authorizations.get_mut(&id) {
                if let Some(terminal) = terminal_status(order) {
                    authorization.status = terminal.into();
                } else if !["success", "refunded", "inert"].contains(&authorization.status.as_str())
                {
                    authorization.status = match order["state"].as_str() {
                        Some("SUBMITTED") => "submitted",
                        Some("PROCESSING") => "processing",
                        _ => &authorization.status,
                    }
                    .into();
                }
                authorization.updated_at = now()?;
            }
            saved.journal.orders.insert(id, wrapper.clone());
            saved.save(s)?;
            Ok(wrapper)
        }
        "signIntentsOwnershipProof" => {
            let request = value(r)?;
            let operation_id = request["operationId"].as_str().ok_or_else(invalid)?;
            let installation = request["installationPublicKey"]
                .as_str()
                .ok_or_else(invalid)?;
            let saved = LockedJournal::open_profile(s, version, confidential)?;
            let wrapper = saved.journal.orders.get(operation_id).ok_or_else(invalid)?;
            let order = &wrapper["operation"];
            if !((order["kind"] == "pay" && order["state"] == "QUOTED")
                || (confidential
                    && order["kind"] == "fund"
                    && ["AWAITING_DEPOSIT", "RECOVERY_REQUIRED"]
                        .contains(&order["state"].as_str().unwrap_or_default())))
                || !order["authorization"].is_null()
                || saved.journal.has_unresolved()
            {
                return Err(invalid());
            }
            require_open_payment_window(order)?;
            // Expected origin is derived from locally allowlisted saved context,
            // never from the remote challenge being signed.
            let origin = wrapper["gatewayOrigin"]
                .as_str()
                .and_then(|value| value.strip_suffix("/v1/"))
                .ok_or_else(invalid)?;
            if confidential
                && request["challenge"]["requestHash"].as_str()
                    != Some(&private_request_hash(&order["request"])?)
            {
                return Err(invalid());
            }
            let challenge_json = request["challenge"].to_string();
            let proof = if version == 1 {
                s.vault.sign_near_intents_ownership(
                    &challenge_json,
                    origin,
                    installation,
                    operation_id,
                    now()?,
                )
            } else {
                s.vault.sign_near_intents_ownership_v2(
                    &challenge_json,
                    origin,
                    installation,
                    operation_id,
                    now()?,
                )
            }
            .map_err(|_| invalid())?;
            serde_json::from_str(&proof.to_json().map_err(|_| invalid())?).map_err(|_| invalid())
        }
        "prepareIntentsTransfer" => {
            s.intents_proposal = None;
            let request = value(r)?;
            let request_id = request["requestId"].as_str().ok_or_else(invalid)?;
            let saved = LockedJournal::open_profile(s, version, confidential)?;
            if saved.journal.has_unresolved()
                || saved.journal.authorizations.contains_key(request_id)
                || saved
                    .journal
                    .authorizations
                    .values()
                    .any(|record| record.review["nonce"] == request["nonce"])
            {
                return Err(recovery());
            }
            let order = &saved.journal.orders.get(request_id).ok_or_else(invalid)?["operation"];
            if order["kind"] != "pay"
                || order["state"] != "PREPARED"
                || order["authorization"] != request
                || request["receiverId"] != order["quote"]["depositAddress"]
                || request["tokenId"].as_str()
                    != Some(
                        &(if confidential {
                            format!(
                                "imt:51e8f94d77b5e90dc9852ca6113771e11e8382ce69473a75e313e41665de7cbe:{}",
                                order["request"]["originAssetId"]
                                    .as_str()
                                    .ok_or_else(invalid)?
                            )
                        } else {
                            order["request"]["originAssetId"]
                                .as_str()
                                .ok_or_else(invalid)?
                                .to_owned()
                        }),
                    )
                || request["amount"] != order["quote"]["amountInAtomic"]
            {
                return Err(invalid());
            }
            require_open_payment_window(order)?;
            let (pending, private_pending, review) = if confidential {
                let quote = &order["quote"];
                let request_body = &order["request"];
                let mut input = json!({"version":1,"identityVersion":2,"ledger":"confidential","requestId":request_id,
                    "requestHash":private_request_hash(request_body)?,"standard":"erc191","payload":request["payload"],
                    "providerSignedQuoteJson":quote["providerSignedQuoteJson"],"providerSignature":quote["providerSignature"],
                    "paymentDeadline":quote["paymentDeadline"],"destinationAssetId":request_body["destinationAssetId"],
                    "recipientAddress":request_body["recipientAddress"],"amount":quote["amountInAtomic"],
                    "minimumAmountOut":quote["minimumAmountOutAtomic"],"slippageBps":request_body["slippageBps"]});
                if request_body["originAssetId"] != "nep141:zec.omft.near" {
                    input["originAssetId"] = request_body["originAssetId"].clone();
                }
                let pending = s
                    .vault
                    .prepare_confidential_intents_transfer(&input.to_string(), now()?)
                    .map_err(|_| invalid())?;
                let review: Value =
                    serde_json::from_str(&pending.review_json().map_err(|_| invalid())?)
                        .map_err(|_| invalid())?;
                (None, Some(pending), review)
            } else {
                let pending = if version == 1 {
                    s.vault.prepare_near_intents_transfer(
                        r.value.as_deref().ok_or_else(invalid)?,
                        now()?,
                    )
                } else {
                    s.vault.prepare_near_intents_transfer_v2(
                        r.value.as_deref().ok_or_else(invalid)?,
                        now()?,
                    )
                }
                .map_err(|_| invalid())?;
                let review: Value =
                    serde_json::from_str(&pending.review_json().map_err(|_| invalid())?)
                        .map_err(|_| invalid())?;
                (Some(pending), None, review)
            };
            if order["evidence"]["intentHash"] != review["intentHash"] {
                return Err(invalid());
            }
            s.intents_proposal = Some(Proposal {
                pending,
                private_pending,
                review: review.clone(),
                payload: request["payload"].as_str().ok_or_else(invalid)?.into(),
                confidential,
                created: Instant::now(),
                identity_version: version,
            });
            Ok(review)
        }
        "authorizeIntentsTransfer" => {
            let mut proposal = s.intents_proposal.take().ok_or_else(invalid)?;
            if proposal.confidential != confidential
                || proposal.identity_version != version
                || r.confirm != Some(true)
                || r.proposal_id.as_deref() != proposal.review["requestId"].as_str()
                || proposal.created.elapsed() > PROPOSAL_TTL
            {
                return Err(invalid());
            }
            let mut saved = LockedJournal::open_profile(s, version, confidential)?;
            let request_id = proposal.review["requestId"]
                .as_str()
                .ok_or_else(invalid)?
                .to_owned();
            if saved.journal.has_unresolved()
                || saved.journal.authorizations.contains_key(&request_id)
                || saved
                    .journal
                    .authorizations
                    .values()
                    .any(|record| record.review["nonce"] == proposal.review["nonce"])
            {
                return Err(recovery());
            }
            let order = &saved.journal.orders.get(&request_id).ok_or_else(invalid)?["operation"];
            if order["state"] != "PREPARED"
                || order["authorization"]["payload"].as_str() != Some(proposal.payload.as_str())
                || order["authorization"]["nonce"] != proposal.review["nonce"]
            {
                return Err(invalid());
            }
            require_open_payment_window(order)?;
            let review = proposal.review;
            let signed_json = if confidential {
                s.vault
                    .sign_confidential_intents_transfer(
                        proposal.private_pending.as_mut().ok_or_else(invalid)?,
                        now()?,
                    )
                    .map_err(|_| invalid())?
                    .to_json()
                    .map_err(|_| invalid())?
            } else {
                let pending = proposal.pending.as_mut().ok_or_else(invalid)?;
                let signed = if version == 1 {
                    s.vault.sign_near_intents_transfer(
                        pending,
                        now()?,
                        r.message.as_deref().ok_or_else(invalid)?,
                    )
                } else {
                    s.vault.sign_near_intents_transfer_v2(
                        pending,
                        now()?,
                        r.message.as_deref().ok_or_else(invalid)?,
                    )
                }
                .map_err(|_| invalid())?;
                signed.to_json().map_err(|_| invalid())?
            };
            let signed_data: Value = serde_json::from_str(&signed_json).map_err(|_| invalid())?;
            let created = now()?;
            saved.journal.authorizations.insert(
                request_id.clone(),
                Authorization {
                    request_id: request_id.clone(),
                    review,
                    signed_data,
                    status: "signed".into(),
                    created_at: created,
                    updated_at: created,
                },
            );
            // This is a spending capability: never return it before durable atomic storage.
            saved.save(s)?;
            serde_json::to_value(saved.journal.authorizations.get(&request_id))
                .map_err(|_| invalid())
        }
        "rejectIntentsTransfer" => {
            s.intents_proposal = None;
            Ok(json!({"rejected":true}))
        }
        "readIntentsAuthorization" => {
            let saved = LockedJournal::open_profile(s, version, confidential)?;
            let request_id = r
                .proposal_id
                .as_deref()
                .filter(|id| intents_journal::valid_id(id))
                .ok_or_else(invalid)?;
            Ok(json!({"authorization":saved.journal.authorizations.get(request_id)}))
        }
        "removeIntentsOrder" => {
            if r.confirm != Some(true) {
                return Err(invalid());
            }
            let id = r
                .proposal_id
                .as_deref()
                .filter(|id| intents_journal::valid_id(id))
                .ok_or_else(invalid)?;
            let mut saved = LockedJournal::open_profile(s, version, confidential)?;
            let wrapper = saved.journal.orders.get(id).ok_or_else(invalid)?;
            let order = &wrapper["operation"];
            let clock = now()?;
            let signed_is_final = saved.journal.authorizations.get(id).is_none_or(|record| {
                ["success", "refunded", "inert"].contains(&record.status.as_str())
            });
            let expired_unfunded = order["kind"] == "fund"
                && wrapper["authorizationRequested"] != true
                && wrapper["localFunding"].is_null()
                && order["authorization"].is_null()
                && !intents_journal::has_origin_transaction(wrapper)
                && ["AWAITING_DEPOSIT", "QUOTED", "EXPIRED"]
                    .contains(&order["state"].as_str().unwrap_or_default())
                && order["evidence"]["providerStatus"]
                    .as_str()
                    .is_none_or(|status| status == "PENDING_DEPOSIT")
                && effective_payment_deadline(order).is_ok_and(|deadline| deadline <= clock);
            if !signed_is_final || !(intents_journal::order_terminal(wrapper) || expired_unfunded) {
                return Err(recovery());
            }
            saved.journal.orders.remove(id);
            saved.journal.authorizations.remove(id);
            saved.save(s)?;
            Ok(json!({"removed":true}))
        }
        "removeIntentsJournal" => {
            LockedJournal::open_profile(s, version, confidential)?.remove()?;
            Ok(json!({"removed":true}))
        }
        _ => Err(invalid()),
    }
}

fn private_request_hash(request: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    let keys = [
        "version",
        "operationId",
        "kind",
        "mode",
        "accountId",
        "publicKey",
        "originAssetId",
        "destinationAssetId",
        "amountAtomic",
        "recipientAddress",
        "refundAddress",
        "slippageBps",
    ];
    let mut fields = Vec::new();
    for key in keys {
        let value = request.get(key).ok_or_else(invalid)?;
        fields.push(format!("\"{key}\":{value}"));
    }
    let text = format!(
        "{{\"version\":1,\"ledger\":\"confidential\",\"identityVersion\":2,\"request\":{{{}}}}}",
        fields.join(",")
    );
    Ok(Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

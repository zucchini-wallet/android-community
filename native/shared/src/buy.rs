//! Fixed-domain Base USDC authorization for explicitly reviewed Buy conversions.
use super::*;
use zucchini_wallet_vault::{
    BASE_MAINNET_CHAIN_ID, BASE_USDC_CONTRACT, BaseUsdcTransferAuthorization,
};
pub(super) struct BuyProposal {
    id: String,
    review: Value,
    authorization: BaseUsdcTransferAuthorization,
    created: Instant,
}
fn now() -> Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|t| t.as_secs())
        .map_err(|_| Failure("invalid_clock", "Check the device clock."))
}
fn uuid(value: Option<&str>) -> Result<String> {
    let v = value.ok_or(Failure(
        "invalid_order",
        "Provide the Buy and conversion order IDs.",
    ))?;
    if v.len() != 36
        || !v.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(Failure("invalid_order", "Invalid order ID."));
    }
    Ok(v.to_ascii_lowercase())
}
fn hex(bytes: &[u8]) -> String {
    format!(
        "0x{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}
fn records(s: &Session) -> Result<Value> {
    let raw =
        s.db.native_metadata("buy_authorizations")
            .map_err(db_error)?;
    match raw {
        None => Ok(json!({})),
        Some(raw) => {
            let value: Value = serde_json::from_str(&raw).map_err(db_error)?;
            if !value.is_object() {
                return Err(Failure("wallet_storage", "Invalid authorization records."));
            }
            Ok(value)
        }
    }
}
fn ensure_unused(s: &Session, buy_id: &str, swap_id: &str) -> Result<()> {
    let saved = records(s)?;
    if saved.get(buy_id).is_some()
        || saved
            .as_object()
            .unwrap()
            .values()
            .any(|r| r["swapOrderId"] == swap_id)
    {
        return Err(Failure(
            "authorization_exists",
            "This order already has a saved authorization. Resume that exact authorization.",
        ));
    }
    if saved.as_object().unwrap().len() >= 256 {
        return Err(Failure(
            "order_limit",
            "The durable Buy authorization limit has been reached.",
        ));
    }
    Ok(())
}
pub(super) fn handle(r: &Request, s: &mut Session) -> Result<Value> {
    if s.network != Network::Mainnet {
        return Err(Failure(
            "unsupported_chain",
            "Base USDC Buy authorizations require the mainnet wallet.",
        ));
    }
    if s.path.is_none() {
        return Err(Failure(
            "wallet_storage",
            "Save this wallet before authorizing a Buy conversion.",
        ));
    }
    match r.operation.as_str() {
        "readBuyAuthorization" => {
            let id = uuid(r.buy_order_id.as_deref())?;
            // A previous save may have failed after signing; never expose an in-memory-only capability.
            persist(s)?;
            Ok(json!({"authorization":records(s)?.get(&id).cloned()}))
        }
        "prepareBuyAuthorization" => {
            s.buy_proposal = None;
            let buy_id = uuid(r.buy_order_id.as_deref())?;
            let swap_id = uuid(r.swap_order_id.as_deref())?;
            ensure_unused(s, &buy_id, &swap_id)?;
            let address = r.recipient.as_deref().ok_or(Failure(
                "invalid_recipient",
                "Provide the Base USDC deposit address.",
            ))?;
            let raw = address
                .strip_prefix("0x")
                .filter(|v| v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or(Failure(
                    "invalid_recipient",
                    "Invalid Base deposit address.",
                ))?;
            let mut to = [0u8; 20];
            for (i, byte) in to.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&raw[i * 2..i * 2 + 2], 16)
                    .map_err(|_| Failure("invalid_recipient", "Invalid Base deposit address."))?;
            }
            if to == [0; 20] {
                return Err(Failure(
                    "invalid_recipient",
                    "The deposit address cannot be zero.",
                ));
            }
            let amount = r.value_microunits.as_deref().ok_or(Failure(
                "invalid_amount",
                "Provide integer USDC microunits.",
            ))?;
            if amount.is_empty()
                || amount.len() > 20
                || amount.starts_with('0')
                || !amount.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(Failure(
                    "invalid_amount",
                    "Use a positive integer USDC amount.",
                ));
            }
            let units = amount.parse::<u64>().map_err(|_| {
                Failure("invalid_amount", "USDC amount exceeds the supported range.")
            })?;
            let mut value = [0u8; 32];
            value[24..].copy_from_slice(&units.to_be_bytes());
            let current = now()?;
            let deadline = r
                .context_expires_at
                .ok_or(Failure("invalid_order", "A deposit deadline is required."))?;
            let before = current.saturating_add(600).min(deadline.saturating_sub(1));
            if before <= current {
                return Err(Failure("expired_order", "The conversion quote expired."));
            }
            let mut nonce = [0u8; 32];
            OsRng.fill_bytes(&mut nonce);
            let auth = BaseUsdcTransferAuthorization {
                to,
                value,
                valid_after: current.saturating_sub(1),
                valid_before: before,
                nonce,
            };
            let id = token();
            let review = json!({"proposalId":id,"buyOrderId":buy_id,"swapOrderId":swap_id,"chainId":BASE_MAINNET_CHAIN_ID,"tokenContract":hex(&BASE_USDC_CONTRACT),"fromAddress":s.vault.evm_account(0).map_err(vault_error)?.address,"toAddress":hex(&to),"valueMicrounits":amount,"nonce":hex(&nonce),"validAfterEpochSeconds":auth.valid_after.to_string(),"validBeforeEpochSeconds":auth.valid_before.to_string(),"expiresAt":before,"kind":"base_usdc_buy","status":"awaiting_authorization"});
            s.buy_proposal = Some(BuyProposal {
                id,
                review: review.clone(),
                authorization: auth,
                created: Instant::now(),
            });
            Ok(review)
        }
        "authorizeBuy" => {
            let p = s.buy_proposal.take().ok_or(Failure(
                "invalid_proposal",
                "Review a Buy authorization first.",
            ))?;
            if r.proposal_id.as_deref() != Some(&p.id)
                || p.created.elapsed() > PROPOSAL_TTL
                || now()? >= p.authorization.valid_before
            {
                return Err(Failure(
                    "expired_proposal",
                    "Prepare and review the Buy conversion again.",
                ));
            }
            let buy_id = p.review["buyOrderId"].as_str().unwrap();
            let swap_id = p.review["swapOrderId"].as_str().unwrap();
            ensure_unused(s, buy_id, swap_id)?;
            let signature = s
                .vault
                .sign_base_usdc_transfer_authorization(0, &p.authorization)
                .map_err(vault_error)?;
            let mut result = p.review.clone();
            result["signature"] = json!(hex(signature.as_bytes()));
            result["status"] = json!("authorization_issued");
            let mut saved = records(s)?;
            saved[buy_id] = result.clone();
            s.db.set_native_metadata("buy_authorizations", &saved.to_string())
                .map_err(db_error)?;
            // Signature is a spending capability: persist exact bytes before releasing to the sponsor client.
            persist(s)?;
            Ok(result)
        }
        _ => Err(Failure(
            "unsupported_operation",
            "Unsupported Buy authorization operation.",
        )),
    }
}

//! Quote-bound private-ledger payments. Public Intents signers remain separate.
//! Only the dedicated v2 key may approve one exact, quote-bound IMT transfer on FAR.

use crate::{RecoverySeedVault, VaultError, near_intents, near_intents_identity::Identity};
use chrono::{DateTime, Timelike};
use ed25519_dalek::{Signature, VerifyingKey};
use secrecy::ExposeSecret;
use serde::{
    Deserialize, Serialize,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Weak},
};
use zeroize::Zeroizing;

/// Versioned private policy, from the documented production FAR deployment.
pub const PRIVATE_VERIFIER: &str = "intents.far";
pub const PRIVATE_SALT: &str = "e110f317";
pub const PRIVATE_TREASURY: &str =
    "51e8f94d77b5e90dc9852ca6113771e11e8382ce69473a75e313e41665de7cbe";
pub const PRIVATE_ZEC_TOKEN: &str =
    "imt:51e8f94d77b5e90dc9852ca6113771e11e8382ce69473a75e313e41665de7cbe:nep141:zec.omft.near";
pub const ZEC_ASSET: &str = "nep141:zec.omft.near";
pub const QUOTE_MANAGER: &str = "reYaWhvwu8Jzo3WUM3zhn6VrhuMEF4eADL17qtRVifc";
const MAX_REQUEST: usize = 64 * 1024;
const MAX_QUOTE: usize = 32 * 1024;
const MAX_PAYLOAD: usize = 8 * 1024;
const MAX_NONCES: usize = 4096;
const MAX_ASSET_ID: usize = 512;
const MAX_OPAQUE_TOKEN_ID: usize = 256;
const SECOND: i128 = 1_000_000_000;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApprovalInput {
    version: u8,
    identity_version: u8,
    ledger: String,
    request_id: String,
    request_hash: String,
    standard: String,
    payload: String,
    provider_signed_quote_json: String,
    provider_signature: String,
    payment_deadline: String,
    #[serde(default = "default_origin_asset")]
    origin_asset_id: String,
    destination_asset_id: String,
    recipient_address: String,
    amount: String,
    minimum_amount_out: String,
    slippage_bps: u16,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    signer_id: String,
    verifying_contract: String,
    deadline: String,
    nonce: String,
    intents: Vec<Transfer>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    intent: String,
    receiver_id: String,
    #[serde(deserialize_with = "near_intents::single_token")]
    tokens: BTreeMap<String, String>,
}

/// Immutable private payment review. Its quote, bytes and context cannot be replaced.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfidentialIntentsReview {
    pub version: u8,
    pub identity_version: u8,
    pub ledger: &'static str,
    pub request_id: String,
    pub request_hash: String,
    pub account_id: String,
    pub network: &'static str,
    pub verifier_contract: &'static str,
    pub standard: &'static str,
    pub receiver_id: String,
    pub token_id: String,
    pub amount: String,
    pub destination_asset_id: String,
    pub recipient_address: String,
    pub refund_address: String,
    pub minimum_amount_out: String,
    pub amount_out: String,
    pub slippage_bps: u16,
    pub nonce: String,
    pub deadline: String,
    pub payment_deadline: String,
    pub current_salt: &'static str,
    pub payload_hash: String,
    pub quote_hash: String,
    pub intent_hash: String,
}

/// Opaque, single-use approval owned by the vault instance that prepared it.
pub struct PendingConfidentialIntentsTransfer {
    review: ConfidentialIntentsReview,
    payload: Option<String>,
    owner: Weak<()>,
    nonce: [u8; 32],
    prepared_at: u64,
    quote_timestamp: i128,
}
impl fmt::Debug for PendingConfidentialIntentsTransfer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingConfidentialIntentsTransfer")
            .field("request_id", &self.review.request_id)
            .field("consumed", &self.consumed())
            .finish_non_exhaustive()
    }
}
impl PendingConfidentialIntentsTransfer {
    #[must_use]
    pub const fn review(&self) -> &ConfidentialIntentsReview {
        &self.review
    }
    /// Serializes the immutable review, never a new signing request.
    /// # Errors
    /// Returns an authorization error if serialization fails.
    pub fn review_json(&self) -> Result<String, VaultError> {
        json(&self.review)
    }
    #[must_use]
    pub fn payload(&self) -> Option<&str> {
        self.payload.as_deref()
    }
    #[must_use]
    pub fn intent_hash(&self) -> &str {
        &self.review.intent_hash
    }
    #[must_use]
    pub const fn consumed(&self) -> bool {
        self.payload.is_none()
    }
    pub fn reject(&mut self) {
        self.payload.take();
    }
}

/// Exact private verifier envelope. Persist before attempting submission.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct SignedConfidentialIntentsTransfer {
    standard: &'static str,
    payload: String,
    signature: String,
}
impl SignedConfidentialIntentsTransfer {
    /// Serializes only standard, exact payload bytes and signature.
    /// # Errors
    /// Returns an authorization error if serialization fails.
    pub fn to_json(&self) -> Result<String, VaultError> {
        json(self)
    }
    #[must_use]
    pub fn payload(&self) -> &str {
        &self.payload
    }
    #[must_use]
    pub fn signature(&self) -> &str {
        &self.signature
    }
}

impl RecoverySeedVault {
    /// Encrypts an independent private-ledger journal using the existing recovery seed.
    /// Requires a fresh 12-byte nonce; legacy public journal keys/bytes are unchanged.
    /// # Errors
    /// Rejects empty or over-256-KiB state and invalid encryption nonces.
    pub fn encrypt_confidential_intents_state(
        &self,
        plaintext: &[u8],
        nonce: &[u8],
    ) -> Result<Vec<u8>, VaultError> {
        crate::near_intents_state::encrypt_confidential(self.seed.expose_secret(), plaintext, nonce)
    }

    /// Decrypts only the authenticated private-ledger domain belonging to this wallet.
    /// # Errors
    /// Rejects legacy/public, wrong-wallet, modified or unsupported envelopes.
    pub fn decrypt_confidential_intents_state(
        &self,
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        crate::near_intents_state::decrypt_confidential(self.seed.expose_secret(), envelope)
    }

    /// Validates one dedicated-key FAR transfer and the independently signed quote.
    /// Trusted local review supplies the request fields and original payment cutoff.
    /// This function does not authorize submission or establish private settlement.
    /// # Errors
    /// Rejects mismatched identities, domains, quotes, amounts, destinations, hashes,
    /// duplicate/unknown fields, nonces, replay, invalid expiry or an elapsed cutoff.
    pub fn prepare_confidential_intents_transfer(
        &self,
        request_json: &str,
        now_seconds: u64,
    ) -> Result<PendingConfidentialIntentsTransfer, VaultError> {
        self.prepare_confidential_for_manager(request_json, now_seconds, QUOTE_MANAGER)
    }

    fn prepare_confidential_for_manager(
        &self,
        raw: &str,
        now: u64,
        manager: &str,
    ) -> Result<PendingConfidentialIntentsTransfer, VaultError> {
        if raw.len() > MAX_REQUEST {
            return invalid();
        }
        let request: ApprovalInput = serde_json::from_str(raw).map_err(|_| error())?;
        if request.version != 1
            || request.identity_version != 2
            || request.ledger != "confidential"
            || request.standard != "erc191"
            || !valid_uuid(&request.request_id)
            || request.request_hash.len() != 64
            || !lower_hex(&request.request_hash)
            || request.payload.len() > MAX_PAYLOAD
            || request.provider_signed_quote_json.len() > MAX_QUOTE
            || !near_intents::valid_amount(&request.amount)
            || !near_intents::valid_amount(&request.minimum_amount_out)
            || request.slippage_bps > 500
            || !valid_origin_asset(&request.origin_asset_id)
        {
            return invalid();
        }
        let metadata = self.near_intents_metadata_for(Identity::DedicatedV2)?;
        if !valid_route(&request, &metadata.account_id) {
            return invalid();
        }
        if request_hash(&request, &metadata.account_id, &metadata.public_key)?
            != request.request_hash
        {
            return invalid();
        }
        let payload: Payload = serde_json::from_str(&request.payload).map_err(|_| error())?;
        let expiry = near_intents::valid_deadline(&payload.deadline, now)?;
        let nonce = private_nonce(&payload.nonce, expiry)?;
        if payload.signer_id != metadata.account_id
            || payload.verifying_contract != PRIVATE_VERIFIER
            || payload.intents.len() != 1
        {
            return invalid();
        }
        let transfer = &payload.intents[0];
        let token_id = format!("imt:{PRIVATE_TREASURY}:{}", request.origin_asset_id);
        if transfer.intent != "transfer"
            || transfer.tokens.get(&token_id) != Some(&request.amount)
            || transfer.receiver_id.len() != 64
            || !lower_hex(&transfer.receiver_id)
        {
            return invalid();
        }
        let quote = verify_quote(&request, manager)?;
        let timestamp = validate_quote(&request, &payload, &quote, &metadata.account_id, now)?;
        if self
            .confidential_intents_signed_nonces
            .lock()
            .map_err(|_| error())?
            .contains(&nonce)
        {
            return Err(VaultError::ConsumedNearIntentsAuthorization);
        }
        let review = ConfidentialIntentsReview {
            version: 1,
            identity_version: 2,
            ledger: "confidential",
            request_id: request.request_id,
            request_hash: request.request_hash,
            account_id: metadata.account_id.clone(),
            network: "mainnet",
            verifier_contract: PRIVATE_VERIFIER,
            standard: "erc191",
            receiver_id: transfer.receiver_id.clone(),
            token_id,
            amount: request.amount,
            destination_asset_id: request.destination_asset_id,
            recipient_address: request.recipient_address,
            refund_address: metadata.account_id,
            minimum_amount_out: request.minimum_amount_out,
            amount_out: text(&quote, "amountOut")?.to_owned(),
            slippage_bps: request.slippage_bps,
            nonce: payload.nonce,
            deadline: payload.deadline,
            payment_deadline: request.payment_deadline,
            current_salt: PRIVATE_SALT,
            payload_hash: near_intents::hex(&Sha256::digest(request.payload.as_bytes())),
            quote_hash: near_intents::hex(&Sha256::digest(
                request.provider_signed_quote_json.as_bytes(),
            )),
            intent_hash: bs58::encode(near_intents::erc191_hash(request.payload.as_bytes()))
                .into_string(),
        };
        Ok(PendingConfidentialIntentsTransfer {
            review,
            payload: Some(request.payload),
            owner: Arc::downgrade(&self.authorization_scope),
            nonce,
            prepared_at: now,
            quote_timestamp: timestamp,
        })
    }

    /// Consumes one private approval and signs only its already reviewed bytes.
    /// The original short payment cutoff is checked again immediately before signing.
    /// # Errors
    /// Rejects cross-session, consumed/reused, expired, clock-rollback or late approvals.
    pub fn sign_confidential_intents_transfer(
        &self,
        pending: &mut PendingConfidentialIntentsTransfer,
        now_seconds: u64,
    ) -> Result<SignedConfidentialIntentsTransfer, VaultError> {
        let payload = pending
            .payload
            .take()
            .ok_or(VaultError::ConsumedNearIntentsAuthorization)?;
        let owner = pending
            .owner
            .upgrade()
            .ok_or(VaultError::ConsumedNearIntentsAuthorization)?;
        if !Arc::ptr_eq(&owner, &self.authorization_scope) {
            return Err(VaultError::ConsumedNearIntentsAuthorization);
        }
        if now_seconds < pending.prepared_at {
            return invalid();
        }
        let expiry = near_intents::valid_deadline(&pending.review.deadline, now_seconds)?;
        private_nonce(&pending.review.nonce, expiry)?;
        validate_cutoff(
            &pending.review.payment_deadline,
            pending.quote_timestamp,
            expiry,
            now_seconds,
        )?;
        let mut used = self
            .confidential_intents_signed_nonces
            .lock()
            .map_err(|_| error())?;
        if used.len() >= MAX_NONCES || !used.insert(pending.nonce) {
            return Err(VaultError::ConsumedNearIntentsAuthorization);
        }
        drop(used);
        let mut signature =
            self.sign_near_intents_bytes(Identity::DedicatedV2, payload.as_bytes())?;
        signature[64] = match signature[64] {
            27 => 0,
            28 => 1,
            _ => return invalid(),
        };
        Ok(SignedConfidentialIntentsTransfer {
            standard: "erc191",
            payload,
            signature: format!("secp256k1:{}", bs58::encode(signature).into_string()),
        })
    }
}

fn verify_quote(request: &ApprovalInput, manager: &str) -> Result<Value, VaultError> {
    let Unique(value): Unique =
        serde_json::from_str(&request.provider_signed_quote_json).map_err(|_| error())?;
    if !value.is_object() || canonical(&value)? != request.provider_signed_quote_json {
        return invalid();
    }
    let public_key: [u8; 32] = bs58::decode(manager)
        .into_vec()
        .map_err(|_| error())?
        .try_into()
        .map_err(|_| error())?;
    let key = VerifyingKey::from_bytes(&public_key).map_err(|_| error())?;
    if key.is_weak() || request.provider_signature.len() > 128 {
        return invalid();
    }
    let raw = request
        .provider_signature
        .strip_prefix("ed25519:")
        .ok_or_else(error)?;
    let signature = Signature::from_slice(&bs58::decode(raw).into_vec().map_err(|_| error())?)
        .map_err(|_| error())?;
    let hash = bs58::encode(Sha256::digest(
        request.provider_signed_quote_json.as_bytes(),
    ))
    .into_string();
    key.verify_strict(hash.as_bytes(), &signature)
        .map_err(|_| error())?;
    Ok(value)
}

fn validate_quote(
    r: &ApprovalInput,
    p: &Payload,
    q: &Value,
    account: &str,
    now: u64,
) -> Result<i128, VaultError> {
    for (key, expected) in [
        ("amount", r.amount.as_str()),
        ("amountIn", &r.amount),
        ("minAmountIn", &r.amount),
        ("minAmountOut", &r.minimum_amount_out),
        ("depositType", "CONFIDENTIAL_INTENTS"),
        (
            "recipientType",
            if internal_conversion(r, account) {
                "CONFIDENTIAL_INTENTS"
            } else {
                "DESTINATION_CHAIN"
            },
        ),
        ("refundType", "CONFIDENTIAL_INTENTS"),
        ("recipient", &r.recipient_address),
        ("refundTo", account),
        ("swapType", "EXACT_INPUT"),
        ("depositAddress", &p.intents[0].receiver_id),
        ("deadline", &p.deadline),
        ("timeWhenInactive", &p.deadline),
    ] {
        if text(q, key)? != expected {
            return invalid();
        }
    }
    if text(q, "originAsset")? != r.origin_asset_id
        || text(q, "destinationAsset")? != r.destination_asset_id
        || q.get("dry").and_then(Value::as_bool) != Some(false)
        || q.get("slippageTolerance").and_then(Value::as_u64) != Some(u64::from(r.slippage_bps))
        || q.get("depositMemo").is_some_and(|v| !v.is_null())
    {
        return invalid();
    }
    let output = text(q, "amountOut")?;
    if !near_intents::valid_amount(output)
        || output.parse::<u128>().map_err(|_| error())?
            < r.minimum_amount_out.parse::<u128>().map_err(|_| error())?
    {
        return invalid();
    }
    let timestamp = parse_time(text(q, "timestamp")?)?;
    let expiry = near_intents::valid_deadline(&p.deadline, now)?;
    validate_cutoff(&r.payment_deadline, timestamp, expiry, now)?;
    Ok(timestamp)
}

fn validate_cutoff(
    cutoff: &str,
    timestamp: i128,
    expiry: i128,
    now: u64,
) -> Result<(), VaultError> {
    let cutoff = parse_time(cutoff)?;
    let now = i128::from(now) * SECOND;
    if now <= 0
        || timestamp > now + 30 * SECOND
        || cutoff <= now
        || cutoff <= timestamp
        || cutoff > timestamp + 900 * SECOND
        || cutoff > expiry
    {
        return invalid();
    }
    Ok(())
}
fn parse_time(text: &str) -> Result<i128, VaultError> {
    if !(20..=30).contains(&text.len()) || !text.ends_with('Z') {
        return invalid();
    }
    let time = DateTime::parse_from_rfc3339(text).map_err(|_| error())?;
    if time.timestamp() <= 0 || time.nanosecond() >= 1_000_000_000 {
        return invalid();
    }
    Ok(i128::from(time.timestamp()) * SECOND + i128::from(time.nanosecond()))
}
fn private_nonce(value: &str, expiry: i128) -> Result<[u8; 32], VaultError> {
    let nonce = near_intents::nonce(value, PRIVATE_SALT, expiry)?;
    if !nonce.starts_with(&[0x56, 0x28, 0xf6, 0xc6, 0]) {
        return invalid();
    }
    Ok(nonce)
}

// Field order is shared with the gateway ownership request. Do not reorder it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HashRequest<'a> {
    version: u8,
    operation_id: &'a str,
    kind: &'static str,
    mode: &'static str,
    account_id: &'a str,
    public_key: &'a str,
    origin_asset_id: &'a str,
    destination_asset_id: &'a str,
    amount_atomic: &'a str,
    recipient_address: &'a str,
    refund_address: &'a str,
    slippage_bps: u16,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HashContext<'a> {
    version: u8,
    ledger: &'static str,
    identity_version: u8,
    request: HashRequest<'a>,
}
fn request_hash(r: &ApprovalInput, account: &str, public_key: &str) -> Result<String, VaultError> {
    let context = HashContext {
        version: 1,
        ledger: "confidential",
        identity_version: 2,
        request: HashRequest {
            version: 1,
            operation_id: &r.request_id,
            kind: "pay",
            mode: "execution",
            account_id: account,
            public_key,
            origin_asset_id: &r.origin_asset_id,
            destination_asset_id: &r.destination_asset_id,
            amount_atomic: &r.amount,
            recipient_address: &r.recipient_address,
            refund_address: account,
            slippage_bps: r.slippage_bps,
        },
    };
    Ok(near_intents::hex(&Sha256::digest(json(&context)?.as_bytes()))[2..].to_owned())
}

fn default_origin_asset() -> String {
    ZEC_ASSET.to_owned()
}

fn internal_conversion(request: &ApprovalInput, account: &str) -> bool {
    request.destination_asset_id == ZEC_ASSET && request.recipient_address == account
}

fn valid_route(request: &ApprovalInput, account: &str) -> bool {
    // Every source remains exactly bound to the reviewed hash, IMT debit and
    // provider-signed quote. Expanding sources does not expand destinations.
    internal_conversion(request, account)
        || valid_destination(&request.destination_asset_id, &request.recipient_address)
}

fn valid_origin_asset(asset: &str) -> bool {
    // Match NEAR's TokenId/NEP-245 split-once semantics: the contract is an
    // AccountId; the entire remainder is opaque, including case and colons.
    // https://github.com/near/intents/blob/main/crates/primitives/token-id/src/nep245.rs
    // The wallet additionally bounds length and forbids empty/control/space or
    // non-ASCII token IDs. Never decode escapes, normalize case, or accept 1cs aliases.
    if asset.len() > MAX_ASSET_ID {
        return false;
    }
    if let Some(contract) = asset.strip_prefix("nep141:") {
        return valid_token_contract(contract);
    }
    asset.strip_prefix("nep245:").is_some_and(|data| {
        data.split_once(':').is_some_and(|(contract, token)| {
            valid_token_contract(contract)
                && (1..=MAX_OPAQUE_TOKEN_ID).contains(&token.len())
                && token.bytes().all(|byte| byte.is_ascii_graphic())
        })
    })
}

fn valid_token_contract(account: &str) -> bool {
    // NEAR AccountId grammar, also used by the existing public signer.
    // https://github.com/near/near-account-id/blob/master/src/validation.rs
    if !(2..=64).contains(&account.len()) {
        return false;
    }
    let mut previous_separator = true;
    for byte in account.bytes() {
        let separator = b"-_.".contains(&byte);
        if !(byte.is_ascii_lowercase() || byte.is_ascii_digit() || separator)
            || (separator && previous_separator)
        {
            return false;
        }
        previous_separator = separator;
    }
    !previous_separator
}

fn valid_destination(asset: &str, address: &str) -> bool {
    const ASSETS: [&str; 10] = [
        ZEC_ASSET,
        "nep141:btc.omft.near",
        "nep141:eth.omft.near",
        "nep141:base.omft.near",
        "nep141:sol.omft.near",
        "nep141:eth-0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48.omft.near",
        "nep141:base-0x833589fcd6edb6e08f4c7c32d4f71b54bda02913.omft.near",
        "nep141:sol-5ce3bf3a31af18be40ba30f721101b4341690186.omft.near",
        "nep141:eth-0xdac17f958d2ee523a2206206994597c13d831ec7.omft.near",
        "nep141:sol-c800a4bd850783ccb82c2b2c7e84175443606352.omft.near",
    ];
    // Wallet/provider chain validation still applies; the signer independently
    // forbids URLs, memos, control characters and unsupported token namespaces.
    ASSETS.contains(&asset)
        && (2..=256).contains(&address.len())
        && address.bytes().all(|b| b.is_ascii_alphanumeric())
}
fn valid_uuid(value: &str) -> bool {
    value.len() == 36
        && value != "00000000-0000-0000-0000-000000000000"
        && value.bytes().enumerate().all(|(index, b)| {
            if [8, 13, 18, 23].contains(&index) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}
fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, VaultError> {
    value.get(key).and_then(Value::as_str).ok_or_else(error)
}
fn json(value: &impl Serialize) -> Result<String, VaultError> {
    serde_json::to_string(value).map_err(|_| error())
}
fn invalid<T>() -> Result<T, VaultError> {
    Err(error())
}
fn error() -> VaultError {
    VaultError::InvalidNearIntentsAuthorization
}

fn canonical(value: &Value) -> Result<String, VaultError> {
    match value {
        Value::Object(map) => Ok(format!(
            "{{{}}}",
            map.iter()
                .map(|(key, value)| Ok((key, format!("{}:{}", json(key)?, canonical(value)?))))
                .collect::<Result<BTreeMap<_, _>, VaultError>>()?
                .into_values()
                .collect::<Vec<_>>()
                .join(",")
        )),
        Value::Array(values) => Ok(format!(
            "[{}]",
            values
                .iter()
                .map(canonical)
                .collect::<Result<Vec<_>, _>>()?
                .join(",")
        )),
        _ => json(value),
    }
}

/// Quote JSON is signature-bound, but duplicate keys must not have parser-dependent meaning.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Unique, M::Error> {
                let mut values = serde_json::Map::new();
                while let Some((key, Unique(value))) = map.next_entry::<String, Unique>()? {
                    if values.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate quote key"));
                    }
                }
                Ok(Unique(Value::Object(values)))
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Unique, S::Error> {
                let mut values = Vec::new();
                while let Some(Unique(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(Unique(Value::Array(values)))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Unique, E> {
                Ok(Unique(Value::String(value.to_owned())))
            }
            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Unique, E> {
                Ok(Unique(Value::Bool(value)))
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Unique, E> {
                Ok(Unique(Value::Number(value.into())))
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Unique, E> {
                Ok(Unique(Value::Number(value.into())))
            }
            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Unique, E> {
                serde_json::Number::from_f64(value)
                    .map(|n| Unique(Value::Number(n)))
                    .ok_or_else(|| de::Error::custom("nonfinite number"))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
        }
        deserializer.deserialize_any(UniqueVisitor)
    }
}

#[cfg(test)]
#[path = "confidential_intents_tests.rs"]
mod tests;

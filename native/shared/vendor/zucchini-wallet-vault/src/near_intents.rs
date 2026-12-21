//! Bounded, locally reviewed NEAR Intents transfers using the existing Base key.
//! This is deliberately not an arbitrary-message or arbitrary-intent signer.

use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Weak},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Timelike};
use secrecy::ExposeSecret;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error as _, MapAccess, Visitor},
};
use sha2::{Digest, Sha256};
use sha3::Keccak256;

use crate::{
    RecoverySeedVault, VaultError, evm,
    near_intents_identity::{self, Identity, NearIntentsSignerMetadataV2},
};

/// This signing policy is fixed to the public mainnet verifier.
pub const VERIFIER_CONTRACT: &str = "intents.near";
/// Maximum remaining lifetime of an exact, locally reviewed provider transfer.
/// This is independent of the shorter application payment/ownership windows.
pub const MAX_TRANSFER_LIFETIME_SECONDS: u64 = 4 * 24 * 60 * 60;
const MAX_PAYLOAD_BYTES: usize = 8 * 1024;
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const MAX_SESSION_NONCES: usize = 4096;
const VERSIONED_NONCE_MAGIC: [u8; 4] = [0x56, 0x28, 0xf6, 0xc6];

/// Public verification metadata, with no private key material.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearIntentsSignerMetadata {
    pub account_id: String,
    pub public_key: String,
    pub public_key_hex: String,
    pub derivation_path: String,
    pub standard: &'static str,
    pub network: &'static str,
    pub verifier_contract: &'static str,
}

impl NearIntentsSignerMetadata {
    /// Serializes public metadata for key-authorization queries.
    /// # Errors
    /// Returns an authorization error if serialization fails.
    pub fn to_json(&self) -> Result<String, VaultError> {
        json(self)
    }
}

/// Fields copied from the trusted local review and checked against exact provider bytes.
/// `currentSalt` must come from a fresh final-state verifier query, not from a website.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TransferRequest {
    version: u8,
    request_id: String,
    standard: String,
    payload: String,
    receiver_id: String,
    token_id: String,
    amount: String,
    nonce: String,
    deadline: String,
    current_salt: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TransferPayload {
    signer_id: String,
    verifying_contract: String,
    deadline: String,
    nonce: String,
    intents: Vec<TransferIntent>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TransferIntent {
    intent: String,
    receiver_id: String,
    #[serde(deserialize_with = "single_token")]
    tokens: BTreeMap<String, String>,
}

pub(crate) fn single_token<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    struct SingleToken;
    impl<'de> Visitor<'de> for SingleToken {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("exactly one token with a decimal string amount")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let pair = map
                .next_entry::<String, String>()?
                .ok_or_else(|| M::Error::custom("missing token"))?;
            // Reject a second entry even when its key duplicates the first.
            if map.next_entry::<String, String>()?.is_some() {
                return Err(M::Error::custom("multiple or duplicate tokens"));
            }
            Ok(BTreeMap::from([pair]))
        }
    }
    deserializer.deserialize_map(SingleToken)
}

/// Immutable public data shown by the wallet's approval UI.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearIntentsTransferReview {
    pub version: u8,
    /// Present only for dedicated v2; absence preserves the legacy JSON contract.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_version: Option<u8>,
    pub request_id: String,
    pub account_id: String,
    pub network: &'static str,
    pub verifier_contract: &'static str,
    pub standard: &'static str,
    pub receiver_id: String,
    pub token_id: String,
    pub amount: String,
    pub nonce: String,
    pub deadline: String,
    pub current_salt: String,
    /// SHA-256 of exact UTF-8 payload bytes, for local review comparison only.
    pub payload_hash: String,
    /// Base58 of the ERC-191 Keccak digest, matching verifier intent hashes.
    pub intent_hash: String,
}

/// One approval owned by the exact vault instance that prepared it.
/// No clone/deserialization API exists. Signing or rejection consumes it.
pub struct PendingNearIntentsTransfer {
    review: NearIntentsTransferReview,
    payload: Option<String>,
    owner: Weak<()>,
    nonce: [u8; 32],
    prepared_at: u64,
    identity: Identity,
}

impl fmt::Debug for PendingNearIntentsTransfer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingNearIntentsTransfer")
            .field("request_id", &self.review.request_id)
            .field("consumed", &self.consumed())
            .finish_non_exhaustive()
    }
}

impl PendingNearIntentsTransfer {
    #[must_use]
    pub const fn review(&self) -> &NearIntentsTransferReview {
        &self.review
    }
    /// Serializes the immutable public review.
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

/// A verifier-ready signature. Retain this exact envelope for submission recovery.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct SignedNearIntentsTransfer {
    standard: &'static str,
    payload: String,
    signature: String,
}

impl SignedNearIntentsTransfer {
    /// Serializes the exact verifier `MultiPayload`, without a `public_key` field.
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
    /// Reads the existing Base account-zero public key for verifier authorization queries.
    /// # Errors
    /// Returns a derivation error. No new key is generated or persisted.
    pub fn near_intents_signer_metadata(&self) -> Result<NearIntentsSignerMetadata, VaultError> {
        self.near_intents_metadata_for(Identity::LegacyBaseV1)
    }

    /// Reads the dedicated Intents identity, without changing the legacy account.
    /// # Errors
    /// Returns a derivation error. No private key or account is persisted.
    pub fn near_intents_signer_metadata_v2(
        &self,
    ) -> Result<NearIntentsSignerMetadataV2, VaultError> {
        Ok(NearIntentsSignerMetadataV2 {
            version: 2,
            chain: "near-intents",
            account_index: 0,
            derivation_scheme: near_intents_identity::DERIVATION_SCHEME_V2,
            signer: self.near_intents_metadata_for(Identity::DedicatedV2)?,
        })
    }

    pub(crate) fn near_intents_metadata_for(
        &self,
        identity: Identity,
    ) -> Result<NearIntentsSignerMetadata, VaultError> {
        let (account_id, derivation_path, public_key) = match identity {
            Identity::LegacyBaseV1 => {
                let account = self.evm_account(0)?;
                (
                    account.address.to_lowercase(),
                    account.derivation_path,
                    evm::public_key(self.seed.expose_secret(), 0)?,
                )
            }
            Identity::DedicatedV2 => {
                let key = near_intents_identity::public_key(self.seed.expose_secret())?;
                let digest = Keccak256::digest(key);
                (
                    hex(&digest[12..]),
                    near_intents_identity::DERIVATION_PATH_V2.to_owned(),
                    key,
                )
            }
        };
        Ok(NearIntentsSignerMetadata {
            account_id,
            public_key: format!("secp256k1:{}", bs58::encode(public_key).into_string()),
            public_key_hex: hex(&public_key),
            derivation_path,
            standard: "erc191",
            network: "mainnet",
            verifier_contract: VERIFIER_CONTRACT,
        })
    }

    /// Validates a single plain transfer against the exact locally reviewed fields.
    /// The platform supplies trusted current time and a fresh verifier salt. It must
    /// also check key authorization, available balance and on-chain nonce state.
    /// # Errors
    /// Rejects unknown/duplicate fields, unsupported actions, malformed data, wrong
    /// signer/verifier, mismatched review fields, stale salt or invalid lifetime.
    pub fn prepare_near_intents_transfer(
        &self,
        request_json: &str,
        now_seconds: u64,
    ) -> Result<PendingNearIntentsTransfer, VaultError> {
        self.prepare_near_intents_transfer_for(Identity::LegacyBaseV1, request_json, now_seconds)
    }

    /// Validates a bounded public-verifier transfer for the dedicated identity.
    /// This does not accept confidential FAR/IMT payment payloads.
    /// # Errors
    /// Rejects unsupported or mismatched transfer requests, including legacy signers.
    pub fn prepare_near_intents_transfer_v2(
        &self,
        request_json: &str,
        now_seconds: u64,
    ) -> Result<PendingNearIntentsTransfer, VaultError> {
        self.prepare_near_intents_transfer_for(Identity::DedicatedV2, request_json, now_seconds)
    }

    fn prepare_near_intents_transfer_for(
        &self,
        identity: Identity,
        request_json: &str,
        now_seconds: u64,
    ) -> Result<PendingNearIntentsTransfer, VaultError> {
        if request_json.len() > MAX_REQUEST_BYTES {
            return invalid();
        }
        let request: TransferRequest = serde_json::from_str(request_json)
            .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?;
        if request.version != 1
            || request.standard != "erc191"
            || request.request_id.is_empty()
            || request.request_id.len() > 128
            || !request
                .request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || request.payload.len() > MAX_PAYLOAD_BYTES
        {
            return invalid();
        }
        let account = self.near_intents_metadata_for(identity)?.account_id;
        let payload: TransferPayload = serde_json::from_str(&request.payload)
            .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?;
        let deadline = valid_deadline(&request.deadline, now_seconds)?;
        let nonce = nonce(&request.nonce, &request.current_salt, deadline)?;
        if payload.signer_id != account
            || payload.verifying_contract != VERIFIER_CONTRACT
            || payload.nonce != request.nonce
            || payload.deadline != request.deadline
            || payload.intents.len() != 1
            || !valid_account_id(&request.receiver_id)
            || request.receiver_id == account
            || !valid_ft_token(&request.token_id)
            || !valid_amount(&request.amount)
        {
            return invalid();
        }
        let transfer = &payload.intents[0];
        if transfer.intent != "transfer"
            || transfer.receiver_id != request.receiver_id
            || transfer.tokens.get(&request.token_id) != Some(&request.amount)
        {
            return invalid();
        }
        if self
            .near_intents_signed_nonces
            .lock()
            .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?
            .contains(&nonce)
        {
            return Err(VaultError::ConsumedNearIntentsAuthorization);
        }
        let review = NearIntentsTransferReview {
            version: 1,
            identity_version: (identity == Identity::DedicatedV2).then_some(2),
            request_id: request.request_id,
            account_id: account,
            network: "mainnet",
            verifier_contract: VERIFIER_CONTRACT,
            standard: "erc191",
            receiver_id: request.receiver_id,
            token_id: request.token_id,
            amount: request.amount,
            nonce: request.nonce,
            deadline: request.deadline,
            current_salt: request.current_salt,
            payload_hash: hex(&Sha256::digest(request.payload.as_bytes())),
            intent_hash: bs58::encode(erc191_hash(request.payload.as_bytes())).into_string(),
        };
        Ok(PendingNearIntentsTransfer {
            review,
            payload: Some(request.payload),
            owner: Arc::downgrade(&self.authorization_scope),
            nonce,
            prepared_at: now_seconds,
            identity,
        })
    }

    /// Consumes and signs one approval using Base account zero. The exact bytes
    /// cannot be replaced after review. Consumption also occurs on any failure.
    /// # Errors
    /// Rejects expired/reused/cross-session approvals, stale salt, or signing errors.
    pub fn sign_near_intents_transfer(
        &self,
        pending: &mut PendingNearIntentsTransfer,
        now_seconds: u64,
        current_salt: &str,
    ) -> Result<SignedNearIntentsTransfer, VaultError> {
        self.sign_near_intents_transfer_for(
            Identity::LegacyBaseV1,
            pending,
            now_seconds,
            current_salt,
        )
    }

    /// Consumes only a dedicated-identity approval; legacy approvals cannot cross identities.
    /// # Errors
    /// Rejects mismatched, expired, reused or cross-session approvals.
    pub fn sign_near_intents_transfer_v2(
        &self,
        pending: &mut PendingNearIntentsTransfer,
        now_seconds: u64,
        current_salt: &str,
    ) -> Result<SignedNearIntentsTransfer, VaultError> {
        self.sign_near_intents_transfer_for(
            Identity::DedicatedV2,
            pending,
            now_seconds,
            current_salt,
        )
    }

    pub(crate) fn sign_near_intents_bytes(
        &self,
        identity: Identity,
        payload: &[u8],
    ) -> Result<[u8; 65], VaultError> {
        match identity {
            Identity::LegacyBaseV1 => Ok(*self.sign_evm_personal_message(0, payload)?.as_bytes()),
            Identity::DedicatedV2 => {
                near_intents_identity::sign(self.seed.expose_secret(), payload)
            }
        }
    }

    fn sign_near_intents_transfer_for(
        &self,
        identity: Identity,
        pending: &mut PendingNearIntentsTransfer,
        now_seconds: u64,
        current_salt: &str,
    ) -> Result<SignedNearIntentsTransfer, VaultError> {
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
        if identity != pending.identity
            || now_seconds < pending.prepared_at
            || current_salt != pending.review.current_salt
        {
            return invalid();
        }
        let deadline = valid_deadline(&pending.review.deadline, now_seconds)?;
        nonce(&pending.review.nonce, current_salt, deadline)?;
        let mut used = self
            .near_intents_signed_nonces
            .lock()
            .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?;
        if used.len() >= MAX_SESSION_NONCES || !used.insert(pending.nonce) {
            return Err(VaultError::ConsumedNearIntentsAuthorization);
        }
        drop(used);
        let mut signature = self.sign_near_intents_bytes(identity, payload.as_bytes())?;
        signature[64] = match signature[64] {
            27 => 0,
            28 => 1,
            _ => return invalid(),
        };
        Ok(SignedNearIntentsTransfer {
            standard: "erc191",
            payload,
            signature: format!("secp256k1:{}", bs58::encode(signature).into_string()),
        })
    }
}

fn json(value: &impl Serialize) -> Result<String, VaultError> {
    serde_json::to_string(value).map_err(|_| VaultError::InvalidNearIntentsAuthorization)
}

fn invalid<T>() -> Result<T, VaultError> {
    Err(VaultError::InvalidNearIntentsAuthorization)
}

pub(crate) fn valid_amount(amount: &str) -> bool {
    !amount.is_empty()
        && amount.len() <= 39
        && !amount.starts_with('0')
        && amount.bytes().all(|b| b.is_ascii_digit())
        && amount.parse::<u128>().is_ok()
}

fn valid_ft_token(token: &str) -> bool {
    token.strip_prefix("nep141:").is_some_and(valid_account_id)
}

fn valid_account_id(account: &str) -> bool {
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

pub(crate) fn nonce(value: &str, salt: &str, deadline_nanos: i128) -> Result<[u8; 32], VaultError> {
    if value.len() != 44
        || salt.len() != 8
        || !salt
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return invalid();
    }
    let bytes: [u8; 32] = STANDARD
        .decode(value)
        .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?
        .try_into()
        .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?;
    if STANDARD.encode(bytes) != value {
        return invalid();
    }
    let (salt_bytes, random_bytes) = if bytes.starts_with(&VERSIONED_NONCE_MAGIC) {
        // Borsh V1 is enum discriminant zero: magic4 || version1 || salt4 ||
        // signed i64 little-endian deadline nanos8 || random15. Unknown versions
        // must never fall back to legacy parsing.
        let expiry = i64::from_le_bytes(
            bytes[9..17]
                .try_into()
                .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?,
        );
        if bytes[4] != 0 || expiry <= 0 || i128::from(expiry) != deadline_nanos {
            return invalid();
        }
        (&bytes[5..9], &bytes[17..])
    } else {
        // Preserve existing legacy review/fixture compatibility.
        (&bytes[..4], &bytes[4..])
    };
    if hex(salt_bytes)[2..] != *salt || random_bytes.iter().all(|b| *b == 0) {
        return invalid();
    }
    Ok(bytes)
}

pub(crate) fn valid_deadline(deadline: &str, now_seconds: u64) -> Result<i128, VaultError> {
    if !(20..=30).contains(&deadline.len()) || !deadline.ends_with('Z') {
        return invalid();
    }
    let parsed = DateTime::parse_from_rfc3339(deadline)
        .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?;
    // Reject leap-second representations and prevent integer truncation/overflow.
    if parsed.nanosecond() >= 1_000_000_000 {
        return invalid();
    }
    let now = i128::from(now_seconds) * 1_000_000_000;
    let deadline = i128::from(parsed.timestamp()) * 1_000_000_000 + i128::from(parsed.nanosecond());
    let remaining = deadline - now;
    if remaining <= 0 || remaining > i128::from(MAX_TRANSFER_LIFETIME_SECONDS) * 1_000_000_000 {
        return invalid();
    }
    Ok(deadline)
}

pub(crate) fn erc191_hash(payload: &[u8]) -> [u8; 32] {
    let mut digest = Keccak256::new();
    digest.update(b"\x19Ethereum Signed Message:\n");
    digest.update(payload.len().to_string().as_bytes());
    digest.update(payload);
    digest.finalize().into()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut value = String::from("0x");
    for byte in bytes {
        write!(value, "{byte:02x}").expect("writing to a String cannot fail");
    }
    value
}

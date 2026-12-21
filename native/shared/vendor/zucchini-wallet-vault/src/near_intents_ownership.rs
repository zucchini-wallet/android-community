//! Domain-separated proof of Base account ownership for one gateway operation.
//! This cannot authorize a verifier action or sign caller-provided message bytes.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

use crate::{RecoverySeedVault, VaultError, near_intents_identity::Identity};

/// Fixed domain prefix; the serialized challenge immediately follows this newline.
pub const OWNERSHIP_MESSAGE_PREFIX: &str = "Zucchini Intents account ownership v1\n";
/// Maximum challenge lifetime, separate from any transfer authorization lifetime.
pub const MAX_OWNERSHIP_LIFETIME_SECONDS: u64 = 300;
const MAX_CHALLENGE_BYTES: usize = 2048;
const GATEWAY_ORIGINS: [&str; 2] = [
    "https://api.zucchinifi.xyz",
    "https://staging.example.invalid",
];

/// Field order is part of the signature wire contract. Never reorder these fields.
#[derive(Debug, Clone, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NearIntentsOwnershipChallenge {
    pub version: u8,
    pub purpose: String,
    pub gateway_origin: String,
    pub installation_public_key: String,
    pub operation_id: String,
    pub account_id: String,
    pub request_hash: String,
    pub issued_at_epoch_seconds: u64,
    pub expires_at_epoch_seconds: u64,
}

/// Authentication proof only: not an Intents `MultiPayload` or payment signature.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct NearIntentsOwnershipProof {
    pub challenge: NearIntentsOwnershipChallenge,
    /// ERC-191 r||s||v, lowercase hex with 0x prefix; v is 27 or 28.
    pub signature: String,
}

impl NearIntentsOwnershipProof {
    /// Serializes the proof for the authenticated gateway preparation endpoint.
    /// # Errors
    /// Returns an invalid-authorization error if serialization fails.
    pub fn to_json(&self) -> Result<String, VaultError> {
        serde_json::to_string(self).map_err(|_| VaultError::InvalidNearIntentsAuthorization)
    }
}

impl RecoverySeedVault {
    /// Proves ownership of Base account zero for one immutable gateway operation.
    /// All expected-context arguments and the clock must come from trusted local
    /// wallet state, never from a dApp or the unvalidated challenge itself.
    /// The request hash is server-bound; payment approval remains a separate step.
    /// # Errors
    /// Rejects malformed/duplicate/unknown fields, unsupported origins, wrong
    /// context or account, and challenges outside the five-minute validity bound.
    pub fn sign_near_intents_ownership(
        &self,
        challenge_json: &str,
        expected_gateway_origin: &str,
        expected_installation_public_key: &str,
        expected_operation_id: &str,
        now_seconds: u64,
    ) -> Result<NearIntentsOwnershipProof, VaultError> {
        self.sign_near_intents_ownership_for(
            Identity::LegacyBaseV1,
            challenge_json,
            expected_gateway_origin,
            expected_installation_public_key,
            expected_operation_id,
            now_seconds,
        )
    }

    /// Proves only the dedicated account's ownership for one trusted operation.
    /// # Errors
    /// Rejects malformed challenges, legacy accounts and untrusted/expired context.
    pub fn sign_near_intents_ownership_v2(
        &self,
        challenge_json: &str,
        expected_gateway_origin: &str,
        expected_installation_public_key: &str,
        expected_operation_id: &str,
        now_seconds: u64,
    ) -> Result<NearIntentsOwnershipProof, VaultError> {
        self.sign_near_intents_ownership_for(
            Identity::DedicatedV2,
            challenge_json,
            expected_gateway_origin,
            expected_installation_public_key,
            expected_operation_id,
            now_seconds,
        )
    }

    fn sign_near_intents_ownership_for(
        &self,
        identity: Identity,
        challenge_json: &str,
        expected_gateway_origin: &str,
        expected_installation_public_key: &str,
        expected_operation_id: &str,
        now_seconds: u64,
    ) -> Result<NearIntentsOwnershipProof, VaultError> {
        if challenge_json.len() > MAX_CHALLENGE_BYTES {
            return Err(VaultError::InvalidNearIntentsAuthorization);
        }
        let challenge: NearIntentsOwnershipChallenge = serde_json::from_str(challenge_json)
            .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?;
        let lifetime = challenge
            .expires_at_epoch_seconds
            .checked_sub(challenge.issued_at_epoch_seconds);
        let latest_issue = now_seconds.checked_add(30);
        let latest_expiry = now_seconds.checked_add(MAX_OWNERSHIP_LIFETIME_SECONDS);
        if challenge.version != 1
            || challenge.purpose != "prepare_intents_payment"
            || !GATEWAY_ORIGINS.contains(&expected_gateway_origin)
            || challenge.gateway_origin != expected_gateway_origin
            || challenge.installation_public_key != expected_installation_public_key
            || !valid_installation_key(&challenge.installation_public_key)
            || challenge.operation_id != expected_operation_id
            || !valid_operation_id(&challenge.operation_id)
            || challenge.account_id != self.near_intents_metadata_for(identity)?.account_id
            || !lower_hex(&challenge.request_hash, 64)
            || !lifetime
                .is_some_and(|seconds| (1..=MAX_OWNERSHIP_LIFETIME_SECONDS).contains(&seconds))
            || latest_issue.is_none_or(|latest| challenge.issued_at_epoch_seconds > latest)
            || challenge.expires_at_epoch_seconds <= now_seconds
            || latest_expiry.is_none_or(|latest| challenge.expires_at_epoch_seconds > latest)
        {
            return Err(VaultError::InvalidNearIntentsAuthorization);
        }
        let canonical = serde_json::to_string(&challenge)
            .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?;
        let message = format!("{OWNERSHIP_MESSAGE_PREFIX}{canonical}");
        let signature = self.sign_near_intents_bytes(identity, message.as_bytes())?;
        let mut encoded = String::with_capacity(132);
        encoded.push_str("0x");
        for byte in signature {
            write!(encoded, "{byte:02x}")
                .map_err(|_| VaultError::InvalidNearIntentsAuthorization)?;
        }
        Ok(NearIntentsOwnershipProof {
            challenge,
            signature: encoded,
        })
    }
}

fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_operation_id(value: &str) -> bool {
    value.len() == 36
        && value != "00000000-0000-0000-0000-000000000000"
        && value.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

fn valid_installation_key(value: &str) -> bool {
    if value.len() != 43 {
        return false;
    }
    let Ok(bytes) = URL_SAFE_NO_PAD.decode(value) else {
        return false;
    };
    let Ok(key_bytes) = <[u8; 32]>::try_from(bytes.as_slice()) else {
        return false;
    };
    URL_SAFE_NO_PAD.encode(key_bytes) == value
        && ed25519_dalek::VerifyingKey::from_bytes(&key_bytes).is_ok_and(|key| !key.is_weak())
}

//! Fixed, empty-intent authentication for the dedicated Confidential Intents account.
//! No caller-supplied payload, recipient, token, action or verifier is accepted.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, SecondsFormat};
use serde::Serialize;

use crate::{
    RecoverySeedVault, VaultError, near_intents::VERIFIER_CONTRACT, near_intents_identity::Identity,
};

/// The provider requires authentication freshness within five minutes.
// Leave room inside the gateway’s 300s limit for device clock skew.
// Only the empty login proof uses this window. Payment deadlines are separate.
pub const MAX_SESSION_PROOF_LIFETIME_SECONDS: u64 = 180;

/// Authentication capability only. The signed intent array is always empty.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct SignedConfidentialSessionProof {
    standard: &'static str,
    payload: String,
    signature: String,
}

impl SignedConfidentialSessionProof {
    /// Serializes the exact ERC-191 envelope for `/v0/auth/authenticate`.
    /// # Errors
    /// Returns an authorization error if serialization fails.
    pub fn to_json(&self) -> Result<String, VaultError> {
        serde_json::to_string(self).map_err(|_| VaultError::InvalidNearIntentsAuthorization)
    }
}

#[derive(Serialize)]
struct EmptyIntent<'a> {
    signer_id: &'a str,
    verifying_contract: &'static str,
    deadline: String,
    nonce: String,
    intents: [(); 0],
}

impl RecoverySeedVault {
    /// Constructs and signs only a three-minute empty-intent user-session proof.
    /// The platform supplies trusted current time, fresh public-verifier salt and
    /// seven CSPRNG bytes. The nonce's timestamp and expiry are constructed here.
    /// This authorizes private balance/history access, never a token transfer.
    /// # Errors
    /// Rejects invalid salt, missing randomness, timestamp overflow or derivation failure.
    pub fn sign_confidential_session_proof(
        &self,
        current_salt: &str,
        random_bytes: &[u8],
        now_seconds: u64,
    ) -> Result<SignedConfidentialSessionProof, VaultError> {
        let invalid = || VaultError::InvalidNearIntentsAuthorization;
        if current_salt.len() != 8
            || !current_salt
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || random_bytes.len() != 7
            || random_bytes.iter().all(|b| *b == 0)
            || now_seconds == 0
        {
            return Err(invalid());
        }
        let expiry_seconds = now_seconds
            .checked_add(MAX_SESSION_PROOF_LIFETIME_SECONDS)
            .ok_or_else(invalid)?;
        let started_nanos = i64::try_from(now_seconds)
            .ok()
            .and_then(|v| v.checked_mul(1_000_000_000))
            .ok_or_else(invalid)?;
        let expiry_nanos = i64::try_from(expiry_seconds)
            .ok()
            .and_then(|v| v.checked_mul(1_000_000_000))
            .ok_or_else(invalid)?;
        let deadline =
            DateTime::from_timestamp(i64::try_from(expiry_seconds).map_err(|_| invalid())?, 0)
                .ok_or_else(invalid)?
                .to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut nonce = [0_u8; 32];
        nonce[..5].copy_from_slice(&[0x56, 0x28, 0xf6, 0xc6, 0]);
        for (i, byte) in nonce[5..9].iter_mut().enumerate() {
            *byte =
                u8::from_str_radix(&current_salt[i * 2..i * 2 + 2], 16).map_err(|_| invalid())?;
        }
        nonce[9..17].copy_from_slice(&expiry_nanos.to_le_bytes());
        nonce[17..25].copy_from_slice(&started_nanos.to_le_bytes());
        nonce[25..].copy_from_slice(random_bytes);
        let account = self
            .near_intents_metadata_for(Identity::DedicatedV2)?
            .account_id;
        let payload = serde_json::to_string(&EmptyIntent {
            signer_id: &account,
            verifying_contract: VERIFIER_CONTRACT,
            deadline,
            nonce: STANDARD.encode(nonce),
            intents: [],
        })
        .map_err(|_| invalid())?;
        let mut signature =
            self.sign_near_intents_bytes(Identity::DedicatedV2, payload.as_bytes())?;
        signature[64] = match signature[64] {
            27 => 0,
            28 => 1,
            _ => return Err(invalid()),
        };
        Ok(SignedConfidentialSessionProof {
            standard: "erc191",
            payload,
            signature: format!("secp256k1:{}", bs58::encode(signature).into_string()),
        })
    }
}

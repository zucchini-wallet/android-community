//! Versioned, dedicated Intents identity. This is a Zucchini derivation convention,
//! not the usual Ed25519 NEAR wallet derivation or an existing Base account.

use bip32::{DerivationPath, XPrv};
use k256::ecdsa::SigningKey;
use serde::Serialize;
use sha3::{Digest, Keccak256};

use crate::{VaultError, near_intents::NearIntentsSignerMetadata};

/// Immutable version-two path. Changing it would select a different account.
pub const DERIVATION_PATH_V2: &str = "m/44'/397'/0'/0/0";
/// Identifies the curve and application-specific path convention on recovery.
pub const DERIVATION_SCHEME_V2: &str = "bip32-secp256k1-near-intents-v2";

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Identity {
    LegacyBaseV1,
    DedicatedV2,
}

/// Public descriptor for the dedicated identity; it contains no private key.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearIntentsSignerMetadataV2 {
    pub version: u8,
    pub chain: &'static str,
    pub account_index: u32,
    pub derivation_scheme: &'static str,
    #[serde(flatten)]
    pub signer: NearIntentsSignerMetadata,
}

impl NearIntentsSignerMetadataV2 {
    /// Serializes the public versioned identity descriptor.
    /// # Errors
    /// Returns an authorization error if serialization fails.
    pub fn to_json(&self) -> Result<String, VaultError> {
        serde_json::to_string(self).map_err(|_| VaultError::InvalidNearIntentsAuthorization)
    }
}

fn signer(seed: &[u8]) -> Result<SigningKey, VaultError> {
    let path = DERIVATION_PATH_V2
        .parse::<DerivationPath>()
        .map_err(VaultError::EvmDerivation)?;
    let private_key = XPrv::derive_from_path(seed, &path).map_err(VaultError::EvmDerivation)?;
    SigningKey::from_slice(&private_key.to_bytes()).map_err(|_| VaultError::InvalidEvmKey)
}

pub(crate) fn public_key(seed: &[u8]) -> Result<[u8; 64], VaultError> {
    signer(seed)?
        .verifying_key()
        .to_encoded_point(false)
        .as_bytes()[1..]
        .try_into()
        .map_err(|_| VaultError::InvalidEvmKey)
}

pub(crate) fn sign(seed: &[u8], message: &[u8]) -> Result<[u8; 65], VaultError> {
    let mut digest = Keccak256::new();
    digest.update(b"\x19Ethereum Signed Message:\n");
    digest.update(message.len().to_string().as_bytes());
    digest.update(message);
    let (signature, recovery_id) = signer(seed)?
        .sign_digest_recoverable(digest)
        .map_err(|_| VaultError::EvmSigning)?;
    let mut bytes = [0; 65];
    bytes[..64].copy_from_slice(&signature.to_bytes());
    bytes[64] = recovery_id.to_byte() + 27;
    Ok(bytes)
}

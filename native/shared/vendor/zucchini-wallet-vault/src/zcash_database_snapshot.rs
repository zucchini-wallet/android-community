use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;
use zucchini_wallet_core::ENGINE_API_VERSION;

use crate::{MAX_ACCOUNT_INDEX, VaultError, ZcashNetwork};

const MAGIC: &[u8; 8] = b"ZUCZDB01";
const FORMAT_VERSION: u8 = 1;
const CIPHER_CHACHA20_POLY1305: u8 = 1;
const RESERVED: u8 = 0;
const AUTH_TAG_LENGTH: usize = 16;
const KEY_LENGTH: usize = 32;
const ACCOUNT_ID_LENGTH: usize = 16;
const HASH_LENGTH: usize = 32;
const HEADER_WITHOUT_NONCE_LENGTH: usize = 112;
const AUTHENTICATED_HEADER_LENGTH: usize =
    HEADER_WITHOUT_NONCE_LENGTH + ZCASH_DATABASE_NONCE_LENGTH;
const MAX_DATABASE_LENGTH: usize = 512 * 1024 * 1024;
const KEY_DOMAIN: &[u8] = b"zucchini/zcash-database-key/v1";
const ACCOUNT_ID_DOMAIN: &[u8] = b"zucchini/zcash-database-account/v1";
const SCHEMA_ID: &[u8] = b"zucchini-native/1;zakura-client-sqlite/0.1.0-rc5;rusqlite/0.37.0";
const COMPATIBLE_ENGINE_API_VERSIONS: &[&str] = &[
    "0.1.0-alpha.23",
    "0.1.0-alpha.22",
    "0.1.0-alpha.21",
    "0.1.0-alpha.20",
    "0.1.0-alpha.19",
    "0.1.0-alpha.18",
    "0.1.0-alpha.17",
    "0.1.0-alpha.16",
    "0.1.0-alpha.15",
    "0.1.0-alpha.14",
    "0.1.0-alpha.13",
    "0.1.0-alpha.12",
    "0.1.0-alpha.11",
    "0.1.0-alpha.10",
    "0.1.0-alpha.9",
    "0.1.0-alpha.8",
];

/// Required unique ChaCha20-Poly1305 nonce length for a database generation.
pub const ZCASH_DATABASE_NONCE_LENGTH: usize = 12;

/// Metadata authenticated with one immutable database generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ZcashDatabaseSnapshotMetadata {
    pub network: ZcashNetwork,
    pub account_index: u32,
    pub generation: u64,
    pub fully_scanned_height: Option<u32>,
}

/// Authenticated database bytes and public restore metadata.
#[derive(Debug)]
pub struct ZcashDatabaseSnapshot {
    pub generation: u64,
    pub fully_scanned_height: Option<u32>,
    pub database: Zeroizing<Vec<u8>>,
}

pub(crate) fn encrypt(
    seed: &[u8],
    metadata: ZcashDatabaseSnapshotMetadata,
    database: &[u8],
    nonce: &[u8],
) -> Result<Vec<u8>, VaultError> {
    encrypt_for_engine_api_version(seed, metadata, database, nonce, ENGINE_API_VERSION)
}

fn encrypt_for_engine_api_version(
    seed: &[u8],
    metadata: ZcashDatabaseSnapshotMetadata,
    database: &[u8],
    nonce: &[u8],
    engine_api_version: &str,
) -> Result<Vec<u8>, VaultError> {
    validate_account_index(metadata.account_index)?;
    if database.is_empty() || database.len() > MAX_DATABASE_LENGTH {
        return Err(VaultError::ZcashDatabaseSnapshotTooLarge);
    }
    let nonce: &[u8; ZCASH_DATABASE_NONCE_LENGTH] = nonce
        .try_into()
        .map_err(|_| VaultError::InvalidZcashDatabaseNonce)?;
    let ciphertext_length = database
        .len()
        .checked_add(AUTH_TAG_LENGTH)
        .and_then(|length| u64::try_from(length).ok())
        .ok_or(VaultError::ZcashDatabaseSnapshotTooLarge)?;
    let key = derive_key(seed, metadata.network, metadata.account_index);
    let mut authenticated_header = Vec::with_capacity(AUTHENTICATED_HEADER_LENGTH);
    write_header(
        &mut authenticated_header,
        metadata,
        ciphertext_length,
        &key,
        engine_api_version,
    );
    authenticated_header.extend_from_slice(nonce);

    let cipher = ChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| VaultError::ZcashDatabaseEncryption)?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: database,
                aad: &authenticated_header,
            },
        )
        .map_err(|_| VaultError::ZcashDatabaseEncryption)?;
    authenticated_header.extend_from_slice(&ciphertext);
    Ok(authenticated_header)
}

pub(crate) fn decrypt(
    seed: &[u8],
    network: ZcashNetwork,
    account_index: u32,
    envelope: &[u8],
) -> Result<ZcashDatabaseSnapshot, VaultError> {
    validate_account_index(account_index)?;
    let parsed = ParsedEnvelope::parse(envelope)?;
    if parsed.network != network {
        return Err(VaultError::ZcashDatabaseAuthentication);
    }
    let key = derive_key(seed, network, account_index);
    if parsed.account_id != account_id(&key) {
        return Err(VaultError::ZcashDatabaseAuthentication);
    }
    let cipher = ChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| VaultError::ZcashDatabaseAuthentication)?;
    let database = cipher
        .decrypt(
            Nonce::from_slice(parsed.nonce),
            Payload {
                msg: parsed.ciphertext,
                aad: parsed.authenticated_header,
            },
        )
        .map_err(|_| VaultError::ZcashDatabaseAuthentication)?;
    if database.is_empty() || database.len() > MAX_DATABASE_LENGTH {
        return Err(VaultError::InvalidZcashDatabaseSnapshot);
    }
    Ok(ZcashDatabaseSnapshot {
        generation: parsed.generation,
        fully_scanned_height: parsed.fully_scanned_height,
        database: Zeroizing::new(database),
    })
}

fn validate_account_index(account_index: u32) -> Result<(), VaultError> {
    if account_index > MAX_ACCOUNT_INDEX {
        return Err(VaultError::InvalidAccountIndex(account_index));
    }
    Ok(())
}

fn derive_key(
    seed: &[u8],
    network: ZcashNetwork,
    account_index: u32,
) -> Zeroizing<[u8; KEY_LENGTH]> {
    let mut digest = Sha256::new();
    digest.update(KEY_DOMAIN);
    digest.update([network_id(network)]);
    digest.update(account_index.to_be_bytes());
    digest.update(seed);
    Zeroizing::new(digest.finalize().into())
}

fn account_id(key: &[u8; KEY_LENGTH]) -> [u8; ACCOUNT_ID_LENGTH] {
    let mut digest = Sha256::new();
    digest.update(ACCOUNT_ID_DOMAIN);
    digest.update(key);
    let hash: [u8; HASH_LENGTH] = digest.finalize().into();
    hash[..ACCOUNT_ID_LENGTH]
        .try_into()
        .expect("fixed slice length")
}

fn content_hash(content: &[u8]) -> [u8; HASH_LENGTH] {
    Sha256::digest(content).into()
}

fn write_header(
    output: &mut Vec<u8>,
    metadata: ZcashDatabaseSnapshotMetadata,
    ciphertext_length: u64,
    key: &[u8; KEY_LENGTH],
    engine_api_version: &str,
) {
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&[
        FORMAT_VERSION,
        CIPHER_CHACHA20_POLY1305,
        network_id(metadata.network),
        RESERVED,
    ]);
    output.extend_from_slice(&metadata.generation.to_be_bytes());
    output.extend_from_slice(
        &metadata
            .fully_scanned_height
            .unwrap_or(u32::MAX)
            .to_be_bytes(),
    );
    output.extend_from_slice(&ciphertext_length.to_be_bytes());
    output.extend_from_slice(&account_id(key));
    output.extend_from_slice(&content_hash(engine_api_version.as_bytes()));
    output.extend_from_slice(&content_hash(SCHEMA_ID));
}

fn network_id(network: ZcashNetwork) -> u8 {
    match network {
        ZcashNetwork::Mainnet => 0,
        ZcashNetwork::Testnet => 1,
    }
}

fn parse_network(value: u8) -> Result<ZcashNetwork, VaultError> {
    match value {
        0 => Ok(ZcashNetwork::Mainnet),
        1 => Ok(ZcashNetwork::Testnet),
        _ => Err(VaultError::InvalidZcashDatabaseSnapshot),
    }
}

struct ParsedEnvelope<'a> {
    network: ZcashNetwork,
    generation: u64,
    fully_scanned_height: Option<u32>,
    account_id: [u8; ACCOUNT_ID_LENGTH],
    authenticated_header: &'a [u8],
    nonce: &'a [u8; ZCASH_DATABASE_NONCE_LENGTH],
    ciphertext: &'a [u8],
}

impl<'a> ParsedEnvelope<'a> {
    fn parse(envelope: &'a [u8]) -> Result<Self, VaultError> {
        if envelope.len() < AUTHENTICATED_HEADER_LENGTH + AUTH_TAG_LENGTH
            || envelope.get(..8) != Some(MAGIC)
            || envelope.get(8) != Some(&FORMAT_VERSION)
            || envelope.get(9) != Some(&CIPHER_CHACHA20_POLY1305)
            || envelope.get(11) != Some(&RESERVED)
            || !supported_engine_api_hash(envelope.get(48..80))
            || envelope.get(80..112) != Some(content_hash(SCHEMA_ID).as_slice())
        {
            return Err(VaultError::InvalidZcashDatabaseSnapshot);
        }
        let ciphertext_length = read_u64(envelope, 24)
            .and_then(|length| usize::try_from(length).ok())
            .ok_or(VaultError::InvalidZcashDatabaseSnapshot)?;
        if !(AUTH_TAG_LENGTH + 1..=MAX_DATABASE_LENGTH + AUTH_TAG_LENGTH)
            .contains(&ciphertext_length)
            || envelope.len() != AUTHENTICATED_HEADER_LENGTH + ciphertext_length
        {
            return Err(VaultError::InvalidZcashDatabaseSnapshot);
        }
        let scanned_height =
            read_u32(envelope, 20).ok_or(VaultError::InvalidZcashDatabaseSnapshot)?;
        Ok(Self {
            network: parse_network(envelope[10])?,
            generation: read_u64(envelope, 12).ok_or(VaultError::InvalidZcashDatabaseSnapshot)?,
            fully_scanned_height: (scanned_height != u32::MAX).then_some(scanned_height),
            account_id: envelope[32..48]
                .try_into()
                .map_err(|_| VaultError::InvalidZcashDatabaseSnapshot)?,
            authenticated_header: &envelope[..AUTHENTICATED_HEADER_LENGTH],
            nonce: envelope[HEADER_WITHOUT_NONCE_LENGTH..AUTHENTICATED_HEADER_LENGTH]
                .try_into()
                .map_err(|_| VaultError::InvalidZcashDatabaseSnapshot)?,
            ciphertext: &envelope[AUTHENTICATED_HEADER_LENGTH..],
        })
    }
}

fn supported_engine_api_hash(value: Option<&[u8]>) -> bool {
    value == Some(content_hash(ENGINE_API_VERSION.as_bytes()).as_slice())
        || COMPATIBLE_ENGINE_API_VERSIONS
            .iter()
            .any(|version| value == Some(content_hash(version.as_bytes()).as_slice()))
}

fn read_u64(input: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        input.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

fn read_u32(input: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        input.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RecoverySeedVault;
    use secrecy::ExposeSecret;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const NONCE: [u8; ZCASH_DATABASE_NONCE_LENGTH] = [0x42; ZCASH_DATABASE_NONCE_LENGTH];

    fn vault() -> RecoverySeedVault {
        RecoverySeedVault::from_mnemonic(MNEMONIC, "").unwrap()
    }

    fn metadata() -> ZcashDatabaseSnapshotMetadata {
        ZcashDatabaseSnapshotMetadata {
            network: ZcashNetwork::Mainnet,
            account_index: 0,
            generation: 7,
            fully_scanned_height: Some(3_500_000),
        }
    }

    #[test]
    fn round_trip_authenticates_generation_and_database() {
        let envelope = vault()
            .encrypt_zcash_database_snapshot(metadata(), b"SQLite format 3\0fixture", &NONCE)
            .unwrap();
        let restored = vault()
            .decrypt_zcash_database_snapshot(ZcashNetwork::Mainnet, 0, &envelope)
            .unwrap();

        assert_eq!(restored.generation, 7);
        assert_eq!(restored.fully_scanned_height, Some(3_500_000));
        assert_eq!(restored.database.as_slice(), b"SQLite format 3\0fixture");
    }

    #[test]
    fn decrypts_every_published_compatible_engine_generation() {
        let published_compatible_versions = [
            "0.1.0-alpha.8",
            "0.1.0-alpha.9",
            "0.1.0-alpha.10",
            "0.1.0-alpha.11",
            "0.1.0-alpha.12",
            "0.1.0-alpha.13",
            "0.1.0-alpha.14",
            "0.1.0-alpha.15",
            "0.1.0-alpha.16",
            "0.1.0-alpha.17",
            "0.1.0-alpha.18",
            "0.1.0-alpha.19",
            "0.1.0-alpha.20",
            "0.1.0-alpha.21",
            "0.1.0-alpha.22",
        ];
        for version in published_compatible_versions {
            let envelope = encrypt_for_engine_api_version(
                vault().seed.expose_secret(),
                metadata(),
                b"SQLite format 3\0 compatible database bytes",
                &NONCE,
                version,
            )
            .unwrap();
            let restored = decrypt(
                vault().seed.expose_secret(),
                ZcashNetwork::Mainnet,
                0,
                &envelope,
            )
            .unwrap();
            assert_eq!(restored.generation, 7);
            assert_eq!(
                restored.database.as_slice(),
                b"SQLite format 3\0 compatible database bytes"
            );
        }
    }

    #[test]
    fn wrong_vault_account_network_and_tampering_share_an_authentication_error() {
        let envelope = vault()
            .encrypt_zcash_database_snapshot(metadata(), b"SQLite format 3\0fixture", &NONCE)
            .unwrap();
        let other_vault = RecoverySeedVault::from_mnemonic(MNEMONIC, "different wallet").unwrap();
        let wrong_vault = other_vault
            .decrypt_zcash_database_snapshot(ZcashNetwork::Mainnet, 0, &envelope)
            .unwrap_err();
        let wrong_account = vault()
            .decrypt_zcash_database_snapshot(ZcashNetwork::Mainnet, 1, &envelope)
            .unwrap_err();
        let wrong_network = vault()
            .decrypt_zcash_database_snapshot(ZcashNetwork::Testnet, 0, &envelope)
            .unwrap_err();
        let mut tampered = envelope;
        *tampered.last_mut().unwrap() ^= 1;
        let modified = vault()
            .decrypt_zcash_database_snapshot(ZcashNetwork::Mainnet, 0, &tampered)
            .unwrap_err();

        assert!(matches!(
            wrong_vault,
            VaultError::ZcashDatabaseAuthentication
        ));
        assert!(matches!(
            wrong_account,
            VaultError::ZcashDatabaseAuthentication
        ));
        assert!(matches!(
            wrong_network,
            VaultError::ZcashDatabaseAuthentication
        ));
        assert!(matches!(modified, VaultError::ZcashDatabaseAuthentication));
        assert_eq!(wrong_vault.to_string(), modified.to_string());
    }

    #[test]
    fn rejects_future_format_and_truncation_before_decryption() {
        let mut future = vault()
            .encrypt_zcash_database_snapshot(metadata(), b"SQLite format 3\0fixture", &NONCE)
            .unwrap();
        future[8] = 2;

        assert!(matches!(
            vault().decrypt_zcash_database_snapshot(ZcashNetwork::Mainnet, 0, &future),
            Err(VaultError::InvalidZcashDatabaseSnapshot)
        ));
        assert!(matches!(
            vault().decrypt_zcash_database_snapshot(ZcashNetwork::Mainnet, 0, b"truncated"),
            Err(VaultError::InvalidZcashDatabaseSnapshot)
        ));
    }
}

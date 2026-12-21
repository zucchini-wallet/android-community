use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{MAX_ACCOUNT_INDEX, VaultError};

const MAGIC: &[u8; 8] = b"ZUCTRX01";
const FORMAT_VERSION: u8 = 1;
const CIPHER_CHACHA20_POLY1305: u8 = 1;
const RESERVED: [u8; 2] = [0; 2];
const AUTH_TAG_LENGTH: usize = 16;
const KEY_LENGTH: usize = 32;
const ACCOUNT_ID_LENGTH: usize = 16;
const HASH_LENGTH: usize = 32;
const HEADER_WITHOUT_NONCE_LENGTH: usize = 64;
const AUTHENTICATED_HEADER_LENGTH: usize =
    HEADER_WITHOUT_NONCE_LENGTH + ZCASH_TRANSFER_STATE_NONCE_LENGTH;
const MAX_PLAINTEXT_LENGTH: usize = 256 * 1024;
const KEY_DOMAIN: &[u8] = b"zucchini/zcash-transfer-state-key/v1";
const ACCOUNT_ID_DOMAIN: &[u8] = b"zucchini/zcash-transfer-state-account/v1";
const SCHEMA_ID: &[u8] = b"zucchini.zcash-transfer-records/v2";

/// Required unique ChaCha20-Poly1305 nonce length for encrypted transfer lifecycle state.
pub const ZCASH_TRANSFER_STATE_NONCE_LENGTH: usize = 12;

pub(crate) fn encrypt(
    seed: &[u8],
    account_index: u32,
    plaintext: &[u8],
    nonce: &[u8],
) -> Result<Vec<u8>, VaultError> {
    validate_account_index(account_index)?;
    if plaintext.is_empty() || plaintext.len() > MAX_PLAINTEXT_LENGTH {
        return Err(VaultError::ZcashTransferStateTooLarge);
    }
    let nonce: &[u8; ZCASH_TRANSFER_STATE_NONCE_LENGTH] = nonce
        .try_into()
        .map_err(|_| VaultError::InvalidZcashTransferStateNonce)?;
    let ciphertext_length = plaintext
        .len()
        .checked_add(AUTH_TAG_LENGTH)
        .and_then(|length| u32::try_from(length).ok())
        .ok_or(VaultError::ZcashTransferStateTooLarge)?;
    let key = derive_key(seed, account_index);
    let mut authenticated_header = Vec::with_capacity(AUTHENTICATED_HEADER_LENGTH);
    authenticated_header.extend_from_slice(MAGIC);
    authenticated_header.extend_from_slice(&[
        FORMAT_VERSION,
        CIPHER_CHACHA20_POLY1305,
        RESERVED[0],
        RESERVED[1],
    ]);
    authenticated_header.extend_from_slice(&ciphertext_length.to_be_bytes());
    authenticated_header.extend_from_slice(&account_id(&key));
    authenticated_header.extend_from_slice(&content_hash(SCHEMA_ID));
    authenticated_header.extend_from_slice(nonce);

    let cipher = ChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| VaultError::ZcashTransferStateEncryption)?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: plaintext,
                aad: &authenticated_header,
            },
        )
        .map_err(|_| VaultError::ZcashTransferStateEncryption)?;
    authenticated_header.extend_from_slice(&ciphertext);
    Ok(authenticated_header)
}

pub(crate) fn decrypt(
    seed: &[u8],
    account_index: u32,
    envelope: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    validate_account_index(account_index)?;
    let parsed = ParsedEnvelope::parse(envelope)?;
    let key = derive_key(seed, account_index);
    if parsed.account_id != account_id(&key) {
        return Err(VaultError::ZcashTransferStateAuthentication);
    }
    let cipher = ChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| VaultError::ZcashTransferStateAuthentication)?;
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(parsed.nonce),
            Payload {
                msg: parsed.ciphertext,
                aad: parsed.authenticated_header,
            },
        )
        .map_err(|_| VaultError::ZcashTransferStateAuthentication)?;
    if plaintext.is_empty() || plaintext.len() > MAX_PLAINTEXT_LENGTH {
        return Err(VaultError::InvalidZcashTransferStateEnvelope);
    }
    Ok(Zeroizing::new(plaintext))
}

fn validate_account_index(account_index: u32) -> Result<(), VaultError> {
    if account_index > MAX_ACCOUNT_INDEX {
        return Err(VaultError::InvalidAccountIndex(account_index));
    }
    Ok(())
}

fn derive_key(seed: &[u8], account_index: u32) -> Zeroizing<[u8; KEY_LENGTH]> {
    let mut digest = Sha256::new();
    digest.update(KEY_DOMAIN);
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

struct ParsedEnvelope<'a> {
    account_id: [u8; ACCOUNT_ID_LENGTH],
    authenticated_header: &'a [u8],
    nonce: &'a [u8; ZCASH_TRANSFER_STATE_NONCE_LENGTH],
    ciphertext: &'a [u8],
}

impl<'a> ParsedEnvelope<'a> {
    fn parse(envelope: &'a [u8]) -> Result<Self, VaultError> {
        if envelope.len() < AUTHENTICATED_HEADER_LENGTH + AUTH_TAG_LENGTH
            || envelope.get(..8) != Some(MAGIC)
            || envelope.get(8) != Some(&FORMAT_VERSION)
            || envelope.get(9) != Some(&CIPHER_CHACHA20_POLY1305)
            || envelope.get(10..12) != Some(RESERVED.as_slice())
            || envelope.get(32..64) != Some(content_hash(SCHEMA_ID).as_slice())
        {
            return Err(VaultError::InvalidZcashTransferStateEnvelope);
        }
        let ciphertext_length = read_u32(envelope, 12)
            .and_then(|length| usize::try_from(length).ok())
            .ok_or(VaultError::InvalidZcashTransferStateEnvelope)?;
        if !(AUTH_TAG_LENGTH + 1..=MAX_PLAINTEXT_LENGTH + AUTH_TAG_LENGTH)
            .contains(&ciphertext_length)
            || envelope.len() != AUTHENTICATED_HEADER_LENGTH + ciphertext_length
        {
            return Err(VaultError::InvalidZcashTransferStateEnvelope);
        }
        Ok(Self {
            account_id: envelope[16..32]
                .try_into()
                .map_err(|_| VaultError::InvalidZcashTransferStateEnvelope)?,
            authenticated_header: &envelope[..AUTHENTICATED_HEADER_LENGTH],
            nonce: envelope[HEADER_WITHOUT_NONCE_LENGTH..AUTHENTICATED_HEADER_LENGTH]
                .try_into()
                .map_err(|_| VaultError::InvalidZcashTransferStateEnvelope)?,
            ciphertext: &envelope[AUTHENTICATED_HEADER_LENGTH..],
        })
    }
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
    const NONCE: [u8; ZCASH_TRANSFER_STATE_NONCE_LENGTH] =
        [0x51; ZCASH_TRANSFER_STATE_NONCE_LENGTH];

    fn vault() -> RecoverySeedVault {
        RecoverySeedVault::from_mnemonic(MNEMONIC, "").unwrap()
    }

    #[test]
    fn round_trip_binds_transfer_state_to_vault_and_account() {
        let plaintext = br#"[{"requestId":"request-a","recipient":"u1private","memo":"hello"}]"#;
        let envelope = vault()
            .encrypt_zcash_transfer_state(0, plaintext, &NONCE)
            .unwrap();
        assert!(!envelope.windows(7).any(|window| window == b"private"));
        assert_eq!(
            vault()
                .decrypt_zcash_transfer_state(0, &envelope)
                .unwrap()
                .as_slice(),
            plaintext
        );
    }

    #[test]
    fn wrong_vault_account_and_tampering_share_an_authentication_error() {
        let envelope = vault()
            .encrypt_zcash_transfer_state(0, b"[{\"state\":\"submitted\"}]", &NONCE)
            .unwrap();
        let different_vault = RecoverySeedVault::from_mnemonic(MNEMONIC, "different").unwrap();
        let wrong_vault = different_vault
            .decrypt_zcash_transfer_state(0, &envelope)
            .unwrap_err();
        let wrong_account = vault()
            .decrypt_zcash_transfer_state(1, &envelope)
            .unwrap_err();
        let mut tampered = envelope;
        *tampered.last_mut().unwrap() ^= 1;
        let modified = vault()
            .decrypt_zcash_transfer_state(0, &tampered)
            .unwrap_err();
        assert!(matches!(
            wrong_vault,
            VaultError::ZcashTransferStateAuthentication
        ));
        assert!(matches!(
            wrong_account,
            VaultError::ZcashTransferStateAuthentication
        ));
        assert!(matches!(
            modified,
            VaultError::ZcashTransferStateAuthentication
        ));
        assert_eq!(wrong_vault.to_string(), modified.to_string());
    }

    #[test]
    fn rejects_invalid_nonce_format_and_length() {
        assert!(matches!(
            vault().encrypt_zcash_transfer_state(0, b"[]", &[0; 11]),
            Err(VaultError::InvalidZcashTransferStateNonce)
        ));
        assert!(matches!(
            vault().decrypt_zcash_transfer_state(0, b"truncated"),
            Err(VaultError::InvalidZcashTransferStateEnvelope)
        ));
        assert!(matches!(
            encrypt(
                vault().seed.expose_secret(),
                0,
                &vec![0; MAX_PLAINTEXT_LENGTH + 1],
                &NONCE,
            ),
            Err(VaultError::ZcashTransferStateTooLarge)
        ));
    }
}

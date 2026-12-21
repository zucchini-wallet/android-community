//! Separate encrypted Intents journal; never changes existing Zcash state formats.

use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::VaultError;

struct Domain {
    magic: &'static [u8; 8],
    version: u8,
    key: &'static [u8],
    account: &'static [u8],
    schema: &'static [u8],
}
const LEGACY: Domain = Domain {
    magic: b"ZUCINT01",
    version: 1,
    key: b"zucchini/near-intents-state-key/v1",
    account: b"zucchini/near-intents-state-account/v1",
    schema: b"zucchini.near-intents-journal/v1",
};
const DEDICATED: Domain = Domain {
    magic: b"ZUCINT02",
    version: 2,
    key: b"zucchini/near-intents-state-key/v2",
    account: b"zucchini/near-intents-state-account/v2",
    schema: b"zucchini.near-intents-journal/v2",
};
// Private ledger state must never be interpreted as legacy or dedicated-public history.
const CONFIDENTIAL: Domain = Domain {
    magic: b"ZUCINT03",
    version: 3,
    key: b"zucchini/confidential-intents-state-key/v1",
    account: b"zucchini/confidential-intents-state-account/v1",
    schema: b"zucchini.confidential-intents-journal/v1",
};
const CIPHER_CHACHA20_POLY1305: u8 = 1;
const RESERVED: [u8; 2] = [0; 2];
const AUTH_TAG_LENGTH: usize = 16;
const KEY_LENGTH: usize = 32;
const ACCOUNT_ID_LENGTH: usize = 16;
const HASH_LENGTH: usize = 32;
const HEADER_WITHOUT_NONCE_LENGTH: usize = 64;
const AUTHENTICATED_HEADER_LENGTH: usize =
    HEADER_WITHOUT_NONCE_LENGTH + NEAR_INTENTS_STATE_NONCE_LENGTH;
const MAX_PLAINTEXT_LENGTH: usize = 256 * 1024;

/// Required unique ChaCha20-Poly1305 nonce length for encrypted transfer lifecycle state.
pub const NEAR_INTENTS_STATE_NONCE_LENGTH: usize = 12;

pub(crate) fn encrypt(seed: &[u8], plaintext: &[u8], nonce: &[u8]) -> Result<Vec<u8>, VaultError> {
    encrypt_for(&LEGACY, seed, plaintext, nonce)
}

pub(crate) fn encrypt_v2(
    seed: &[u8],
    plaintext: &[u8],
    nonce: &[u8],
) -> Result<Vec<u8>, VaultError> {
    encrypt_for(&DEDICATED, seed, plaintext, nonce)
}

pub(crate) fn encrypt_confidential(
    seed: &[u8],
    plaintext: &[u8],
    nonce: &[u8],
) -> Result<Vec<u8>, VaultError> {
    encrypt_for(&CONFIDENTIAL, seed, plaintext, nonce)
}

fn encrypt_for(
    domain: &Domain,
    seed: &[u8],
    plaintext: &[u8],
    nonce: &[u8],
) -> Result<Vec<u8>, VaultError> {
    if plaintext.is_empty() || plaintext.len() > MAX_PLAINTEXT_LENGTH {
        return Err(VaultError::NearIntentsStateTooLarge);
    }
    let nonce: &[u8; NEAR_INTENTS_STATE_NONCE_LENGTH] = nonce
        .try_into()
        .map_err(|_| VaultError::InvalidNearIntentsStateNonce)?;
    let ciphertext_length = plaintext
        .len()
        .checked_add(AUTH_TAG_LENGTH)
        .and_then(|length| u32::try_from(length).ok())
        .ok_or(VaultError::NearIntentsStateTooLarge)?;
    let key = derive_key(domain, seed);
    let mut authenticated_header = Vec::with_capacity(AUTHENTICATED_HEADER_LENGTH);
    authenticated_header.extend_from_slice(domain.magic);
    authenticated_header.extend_from_slice(&[
        domain.version,
        CIPHER_CHACHA20_POLY1305,
        RESERVED[0],
        RESERVED[1],
    ]);
    authenticated_header.extend_from_slice(&ciphertext_length.to_be_bytes());
    authenticated_header.extend_from_slice(&account_id(domain, &key));
    authenticated_header.extend_from_slice(&content_hash(domain.schema));
    authenticated_header.extend_from_slice(nonce);

    let cipher = ChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| VaultError::NearIntentsStateEncryption)?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: plaintext,
                aad: &authenticated_header,
            },
        )
        .map_err(|_| VaultError::NearIntentsStateEncryption)?;
    authenticated_header.extend_from_slice(&ciphertext);
    Ok(authenticated_header)
}

pub(crate) fn decrypt(seed: &[u8], envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    decrypt_for(&LEGACY, seed, envelope)
}

pub(crate) fn decrypt_v2(seed: &[u8], envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    decrypt_for(&DEDICATED, seed, envelope)
}

pub(crate) fn decrypt_confidential(
    seed: &[u8],
    envelope: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    decrypt_for(&CONFIDENTIAL, seed, envelope)
}

fn decrypt_for(
    domain: &Domain,
    seed: &[u8],
    envelope: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let parsed = ParsedEnvelope::parse(domain, envelope)?;
    let key = derive_key(domain, seed);
    if parsed.account_id != account_id(domain, &key) {
        return Err(VaultError::NearIntentsStateAuthentication);
    }
    let cipher = ChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| VaultError::NearIntentsStateAuthentication)?;
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(parsed.nonce),
            Payload {
                msg: parsed.ciphertext,
                aad: parsed.authenticated_header,
            },
        )
        .map_err(|_| VaultError::NearIntentsStateAuthentication)?;
    if plaintext.is_empty() || plaintext.len() > MAX_PLAINTEXT_LENGTH {
        return Err(VaultError::InvalidNearIntentsStateEnvelope);
    }
    Ok(Zeroizing::new(plaintext))
}

fn derive_key(domain: &Domain, seed: &[u8]) -> Zeroizing<[u8; KEY_LENGTH]> {
    let mut digest = Sha256::new();
    digest.update(domain.key);
    digest.update(0_u32.to_be_bytes());
    digest.update(seed);
    Zeroizing::new(digest.finalize().into())
}

fn account_id(domain: &Domain, key: &[u8; KEY_LENGTH]) -> [u8; ACCOUNT_ID_LENGTH] {
    let mut digest = Sha256::new();
    digest.update(domain.account);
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
    nonce: &'a [u8; NEAR_INTENTS_STATE_NONCE_LENGTH],
    ciphertext: &'a [u8],
}

impl<'a> ParsedEnvelope<'a> {
    fn parse(domain: &Domain, envelope: &'a [u8]) -> Result<Self, VaultError> {
        if envelope.len() < AUTHENTICATED_HEADER_LENGTH + AUTH_TAG_LENGTH
            || envelope.get(..8) != Some(domain.magic)
            || envelope.get(8) != Some(&domain.version)
            || envelope.get(9) != Some(&CIPHER_CHACHA20_POLY1305)
            || envelope.get(10..12) != Some(RESERVED.as_slice())
            || envelope.get(32..64) != Some(content_hash(domain.schema).as_slice())
        {
            return Err(VaultError::InvalidNearIntentsStateEnvelope);
        }
        let ciphertext_length = read_u32(envelope, 12)
            .and_then(|length| usize::try_from(length).ok())
            .ok_or(VaultError::InvalidNearIntentsStateEnvelope)?;
        if !(AUTH_TAG_LENGTH + 1..=MAX_PLAINTEXT_LENGTH + AUTH_TAG_LENGTH)
            .contains(&ciphertext_length)
            || envelope.len() != AUTHENTICATED_HEADER_LENGTH + ciphertext_length
        {
            return Err(VaultError::InvalidNearIntentsStateEnvelope);
        }
        Ok(Self {
            account_id: envelope[16..32]
                .try_into()
                .map_err(|_| VaultError::InvalidNearIntentsStateEnvelope)?,
            authenticated_header: &envelope[..AUTHENTICATED_HEADER_LENGTH],
            nonce: envelope[HEADER_WITHOUT_NONCE_LENGTH..AUTHENTICATED_HEADER_LENGTH]
                .try_into()
                .map_err(|_| VaultError::InvalidNearIntentsStateEnvelope)?,
            ciphertext: &envelope[AUTHENTICATED_HEADER_LENGTH..],
        })
    }
}

fn read_u32(input: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        input.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

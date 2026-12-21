use std::str;

use argon2::{Algorithm, Argon2, Params, Version};
use bip39::{Language, Mnemonic};
use chacha20poly1305::{
    ChaCha20Poly1305, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use zeroize::Zeroizing;

use crate::VaultError;

const MAGIC: &[u8; 8] = b"ZUCVAULT";
const ENVELOPE_VERSION: u8 = 1;
const KDF_ARGON2ID: u8 = 1;
const CIPHER_CHACHA20_POLY1305: u8 = 1;
const RESERVED: u8 = 0;
const HEADER_LENGTH: usize = 28;
const AUTH_TAG_LENGTH: usize = 16;
const KEY_LENGTH: usize = 32;
const MAX_MNEMONIC_LENGTH: usize = 512;
const MAX_PASSWORD_LENGTH: usize = 1_024;
const SALT_LENGTH_FIELD: u8 = 16;
const NONCE_LENGTH_FIELD: u8 = 12;
const TWELVE_WORD_ENTROPY_LENGTH: usize = 16;
const TWENTY_FOUR_WORD_ENTROPY_LENGTH: usize = 32;

/// RFC 9106's memory-constrained Argon2id profile, expressed in KiB.
pub const ARGON2_MEMORY_KIB: u32 = 65_536;
/// RFC 9106's memory-constrained Argon2id profile iteration count.
pub const ARGON2_ITERATIONS: u32 = 3;
/// RFC 9106's memory-constrained Argon2id profile lane count.
pub const ARGON2_PARALLELISM: u32 = 4;
/// Required random salt length for a version-one encrypted vault.
pub const VAULT_SALT_LENGTH: usize = 16;
/// Required unique ChaCha20-Poly1305 nonce length.
pub const VAULT_NONCE_LENGTH: usize = 12;

/// Converts caller-supplied CSPRNG entropy into a normalized English BIP-39 phrase.
///
/// Only the 128-bit and 256-bit BIP-39 forms are accepted so application confirmation journeys
/// can promise exactly 12 or 24 words. The returned UTF-8 buffer is zeroized on drop.
///
/// # Errors
///
/// Returns an error when entropy is not exactly 16 or 32 bytes or cannot form a mnemonic.
pub fn generate_mnemonic(entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    if !matches!(
        entropy.len(),
        TWELVE_WORD_ENTROPY_LENGTH | TWENTY_FOUR_WORD_ENTROPY_LENGTH
    ) {
        return Err(VaultError::InvalidMnemonicEntropy);
    }
    let mnemonic = Mnemonic::from_entropy_in(Language::English, entropy)
        .map_err(|_| VaultError::InvalidMnemonicEntropy)?;
    let phrase = Zeroizing::new(mnemonic.to_string());
    Ok(Zeroizing::new(phrase.as_bytes().to_vec()))
}

/// Encrypts a validated English BIP-39 phrase into a self-describing binary vault envelope.
///
/// Randomness is deliberately supplied by the platform so browser and native callers can use
/// their operating-system CSPRNG without adding an ambient randomness dependency to this crate.
/// The complete header, salt, and nonce are authenticated as associated data.
///
/// # Errors
///
/// Returns an error for an invalid phrase, password, salt, nonce, KDF, or encryption failure.
pub fn encrypt_vault(
    mnemonic_utf8: &[u8],
    password: &[u8],
    salt: &[u8],
    nonce: &[u8],
) -> Result<Vec<u8>, VaultError> {
    validate_password(password)?;
    validate_mnemonic(mnemonic_utf8)?;
    let salt: &[u8; VAULT_SALT_LENGTH] =
        salt.try_into().map_err(|_| VaultError::InvalidVaultSalt)?;
    let nonce: &[u8; VAULT_NONCE_LENGTH] = nonce
        .try_into()
        .map_err(|_| VaultError::InvalidVaultNonce)?;
    let ciphertext_length = mnemonic_utf8
        .len()
        .checked_add(AUTH_TAG_LENGTH)
        .and_then(|length| u16::try_from(length).ok())
        .ok_or(VaultError::VaultInputTooLong)?;

    let mut authenticated_header =
        Vec::with_capacity(HEADER_LENGTH + VAULT_SALT_LENGTH + VAULT_NONCE_LENGTH);
    write_header(&mut authenticated_header, ciphertext_length);
    authenticated_header.extend_from_slice(salt);
    authenticated_header.extend_from_slice(nonce);

    let key = derive_key(password, salt)?;
    let cipher =
        ChaCha20Poly1305::new_from_slice(key.as_ref()).map_err(|_| VaultError::VaultEncryption)?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: mnemonic_utf8,
                aad: &authenticated_header,
            },
        )
        .map_err(|_| VaultError::VaultEncryption)?;
    debug_assert_eq!(ciphertext.len(), usize::from(ciphertext_length));

    authenticated_header.extend_from_slice(&ciphertext);
    Ok(authenticated_header)
}

/// Authenticates and decrypts a versioned vault envelope.
///
/// Wrong passwords and modified ciphertext deliberately return the same error. The plaintext is
/// validated as an English BIP-39 phrase and is zeroized when its returned buffer is dropped.
///
/// # Errors
///
/// Returns an error for a malformed envelope, authentication failure, or invalid plaintext.
pub fn decrypt_vault(envelope: &[u8], password: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    validate_password(password)?;
    let parsed = ParsedEnvelope::parse(envelope)?;
    let key = derive_key(password, parsed.salt)?;
    let cipher = ChaCha20Poly1305::new_from_slice(key.as_ref())
        .map_err(|_| VaultError::VaultAuthentication)?;
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(parsed.nonce),
            Payload {
                msg: parsed.ciphertext,
                aad: parsed.authenticated_header,
            },
        )
        .map_err(|_| VaultError::VaultAuthentication)?;
    let plaintext = Zeroizing::new(plaintext);
    validate_mnemonic(&plaintext)?;
    Ok(plaintext)
}

fn validate_password(password: &[u8]) -> Result<(), VaultError> {
    if password.is_empty() || password.len() > MAX_PASSWORD_LENGTH {
        return Err(VaultError::InvalidVaultPassword);
    }
    Ok(())
}

fn validate_mnemonic(mnemonic_utf8: &[u8]) -> Result<(), VaultError> {
    if mnemonic_utf8.len() > MAX_MNEMONIC_LENGTH {
        return Err(VaultError::VaultInputTooLong);
    }
    let mnemonic_utf8 =
        str::from_utf8(mnemonic_utf8).map_err(|_| VaultError::InvalidVaultEnvelope)?;
    Mnemonic::parse_in(Language::English, mnemonic_utf8).map_err(VaultError::InvalidMnemonic)?;
    Ok(())
}

fn derive_key(
    password: &[u8],
    salt: &[u8; VAULT_SALT_LENGTH],
) -> Result<Zeroizing<[u8; KEY_LENGTH]>, VaultError> {
    let params = Params::new(
        ARGON2_MEMORY_KIB,
        ARGON2_ITERATIONS,
        ARGON2_PARALLELISM,
        Some(KEY_LENGTH),
    )
    .map_err(|_| VaultError::VaultKeyDerivation)?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0_u8; KEY_LENGTH]);
    argon2
        .hash_password_into(password, salt, key.as_mut())
        .map_err(|_| VaultError::VaultKeyDerivation)?;
    Ok(key)
}

fn write_header(output: &mut Vec<u8>, ciphertext_length: u16) {
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&[
        ENVELOPE_VERSION,
        KDF_ARGON2ID,
        CIPHER_CHACHA20_POLY1305,
        RESERVED,
    ]);
    output.extend_from_slice(&ARGON2_MEMORY_KIB.to_be_bytes());
    output.extend_from_slice(&ARGON2_ITERATIONS.to_be_bytes());
    output.extend_from_slice(&ARGON2_PARALLELISM.to_be_bytes());
    output.push(SALT_LENGTH_FIELD);
    output.push(NONCE_LENGTH_FIELD);
    output.extend_from_slice(&ciphertext_length.to_be_bytes());
}

struct ParsedEnvelope<'a> {
    authenticated_header: &'a [u8],
    salt: &'a [u8; VAULT_SALT_LENGTH],
    nonce: &'a [u8; VAULT_NONCE_LENGTH],
    ciphertext: &'a [u8],
}

impl<'a> ParsedEnvelope<'a> {
    fn parse(envelope: &'a [u8]) -> Result<Self, VaultError> {
        let authenticated_header_length = HEADER_LENGTH + VAULT_SALT_LENGTH + VAULT_NONCE_LENGTH;
        if envelope.len() < authenticated_header_length + AUTH_TAG_LENGTH
            || envelope.get(..MAGIC.len()) != Some(MAGIC)
            || envelope.get(8) != Some(&ENVELOPE_VERSION)
            || envelope.get(9) != Some(&KDF_ARGON2ID)
            || envelope.get(10) != Some(&CIPHER_CHACHA20_POLY1305)
            || envelope.get(11) != Some(&RESERVED)
            || read_u32(envelope, 12) != Some(ARGON2_MEMORY_KIB)
            || read_u32(envelope, 16) != Some(ARGON2_ITERATIONS)
            || read_u32(envelope, 20) != Some(ARGON2_PARALLELISM)
            || envelope.get(24) != Some(&SALT_LENGTH_FIELD)
            || envelope.get(25) != Some(&NONCE_LENGTH_FIELD)
        {
            return Err(VaultError::InvalidVaultEnvelope);
        }

        let ciphertext_length = read_u16(envelope, 26)
            .map(usize::from)
            .ok_or(VaultError::InvalidVaultEnvelope)?;
        if !(AUTH_TAG_LENGTH..=MAX_MNEMONIC_LENGTH + AUTH_TAG_LENGTH).contains(&ciphertext_length)
            || envelope.len() != authenticated_header_length + ciphertext_length
        {
            return Err(VaultError::InvalidVaultEnvelope);
        }

        let salt = envelope[HEADER_LENGTH..HEADER_LENGTH + VAULT_SALT_LENGTH]
            .try_into()
            .map_err(|_| VaultError::InvalidVaultEnvelope)?;
        let nonce_start = HEADER_LENGTH + VAULT_SALT_LENGTH;
        let nonce = envelope[nonce_start..authenticated_header_length]
            .try_into()
            .map_err(|_| VaultError::InvalidVaultEnvelope)?;
        Ok(Self {
            authenticated_header: &envelope[..authenticated_header_length],
            salt,
            nonce,
            ciphertext: &envelope[authenticated_header_length..],
        })
    }
}

fn read_u32(input: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        input.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn read_u16(input: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        input.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MNEMONIC: &[u8] = b"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const PASSWORD: &[u8] = b"correct horse battery staple";
    const SALT: [u8; VAULT_SALT_LENGTH] = [0x53; VAULT_SALT_LENGTH];
    const NONCE: [u8; VAULT_NONCE_LENGTH] = [0x4e; VAULT_NONCE_LENGTH];

    #[test]
    fn envelope_round_trip_and_header_are_deterministic() {
        let envelope =
            encrypt_vault(MNEMONIC, PASSWORD, &SALT, &NONCE).expect("fixture should encrypt");

        assert_eq!(&envelope[..8], MAGIC);
        assert_eq!(envelope[8], ENVELOPE_VERSION);
        assert_eq!(envelope[9], KDF_ARGON2ID);
        assert_eq!(envelope[10], CIPHER_CHACHA20_POLY1305);
        assert_eq!(
            decrypt_vault(&envelope, PASSWORD).unwrap().as_slice(),
            MNEMONIC
        );
    }

    #[test]
    fn generated_mnemonics_are_limited_to_supported_word_counts() {
        let twelve = generate_mnemonic(&[0; 16]).expect("128-bit entropy should generate");
        let twenty_four = generate_mnemonic(&[0; 32]).expect("256-bit entropy should generate");

        assert_eq!(
            str::from_utf8(&twelve).unwrap().split_whitespace().count(),
            12
        );
        assert_eq!(
            str::from_utf8(&twenty_four)
                .unwrap()
                .split_whitespace()
                .count(),
            24
        );
        assert!(matches!(
            generate_mnemonic(&[0; 24]),
            Err(VaultError::InvalidMnemonicEntropy)
        ));
    }

    #[test]
    fn incorrect_password_and_ciphertext_tampering_are_indistinguishable() {
        let envelope =
            encrypt_vault(MNEMONIC, PASSWORD, &SALT, &NONCE).expect("fixture should encrypt");
        let wrong_password = decrypt_vault(&envelope, b"incorrect password")
            .expect_err("incorrect password must fail");
        let mut modified = envelope;
        let last = modified.last_mut().expect("envelope is not empty");
        *last ^= 1;
        let tampered =
            decrypt_vault(&modified, PASSWORD).expect_err("modified ciphertext must fail");

        assert!(matches!(wrong_password, VaultError::VaultAuthentication));
        assert!(matches!(tampered, VaultError::VaultAuthentication));
        assert_eq!(wrong_password.to_string(), tampered.to_string());
    }

    #[test]
    fn parameter_downgrade_is_rejected_before_decryption() {
        let mut envelope =
            encrypt_vault(MNEMONIC, PASSWORD, &SALT, &NONCE).expect("fixture should encrypt");
        envelope[15] ^= 1;

        assert!(matches!(
            decrypt_vault(&envelope, PASSWORD),
            Err(VaultError::InvalidVaultEnvelope)
        ));
    }

    #[test]
    fn invalid_inputs_are_rejected_without_echoing_secrets() {
        let error =
            encrypt_vault(MNEMONIC, &[], &SALT, &NONCE).expect_err("empty passwords must fail");
        assert!(matches!(error, VaultError::InvalidVaultPassword));
        assert!(!error.to_string().contains("abandon"));

        assert!(matches!(
            encrypt_vault(MNEMONIC, PASSWORD, &[0; 15], &NONCE),
            Err(VaultError::InvalidVaultSalt)
        ));
        assert!(matches!(
            encrypt_vault(MNEMONIC, PASSWORD, &SALT, &[0; 11]),
            Err(VaultError::InvalidVaultNonce)
        ));
    }
}

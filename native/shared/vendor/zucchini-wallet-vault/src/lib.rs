#![forbid(unsafe_code)]

pub mod confidential_intents;

mod evm;
pub mod near_intents;
pub mod near_intents_identity;
pub mod near_intents_ownership;
pub mod near_intents_session;
mod near_intents_state;
mod persistence;
mod solana;
mod bonsai;
mod bonsai_funding;
mod tex;
mod zcash;
mod zcash_database_snapshot;
mod zcash_scan;
mod zcash_transfer_state;

use std::{
    collections::BTreeSet,
    fmt,
    sync::{Arc, Mutex},
};

use bip39::{Language, Mnemonic};
use secrecy::{ExposeSecret, SecretVec};
use thiserror::Error;
use zcash_keys::keys::UnifiedFullViewingKey;
use zeroize::{Zeroize, Zeroizing};

pub use evm::{
    BASE_MAINNET_CHAIN_ID, BASE_USDC_CONTRACT, BASE_USDC_DOMAIN_SEPARATOR,
    BUY_SERVICE_FEE_TREASURY, BaseBuySettlement, BaseUsdcTransferAuthorization,
    BaseUsdcTransferAuthorizationSignature, EvmAccount, EvmPersonalSignature,
    MAX_BASE_USDC_AUTHORIZATION_WINDOW_SECONDS,
};
pub use near_intents_state::NEAR_INTENTS_STATE_NONCE_LENGTH;
pub use persistence::{
    ARGON2_ITERATIONS, ARGON2_MEMORY_KIB, ARGON2_PARALLELISM, VAULT_NONCE_LENGTH,
    VAULT_SALT_LENGTH, decrypt_vault, encrypt_vault, generate_mnemonic,
};
pub use solana::{SolanaAccount, SolanaMessageSignature};
pub use zcash::ZcashAccount;
pub use zcash_database_snapshot::{
    ZCASH_DATABASE_NONCE_LENGTH, ZcashDatabaseSnapshot, ZcashDatabaseSnapshotMetadata,
};
pub use zcash_scan::{MAX_ZCASH_SCAN_BATCH_BLOCKS, ZcashShieldedScanSummary, ZcashShieldedScanner};
pub use zcash_transfer_state::ZCASH_TRANSFER_STATE_NONCE_LENGTH;
pub use zucchini_wallet_core::Network as ZcashNetwork;

/// EVM derivation path used for account `index`.
pub const EVM_DERIVATION_PATH_TEMPLATE: &str = "m/44'/60'/0'/0/{index}";

/// Solana derivation path used for account `index`.
pub const SOLANA_DERIVATION_PATH_TEMPLATE: &str = "m/44'/501'/{index}'/0'";

/// Largest child index representable by BIP-32 without setting its hardened marker bit.
pub const MAX_ACCOUNT_INDEX: u32 = (1 << 31) - 1;

/// Errors returned without including recovery phrases or private keys.
#[derive(Debug, Error)]
pub enum VaultError {
    #[error("invalid BIP-39 recovery phrase")]
    InvalidMnemonic(#[source] bip39::Error),
    #[error("BIP-39 entropy must produce a 12-word or 24-word recovery phrase")]
    InvalidMnemonicEntropy,
    #[error("account index {0} exceeds the BIP-32 maximum")]
    InvalidAccountIndex(u32),
    #[error("EVM key derivation failed")]
    EvmDerivation(#[source] bip32::Error),
    #[error("derived EVM signing key was invalid")]
    InvalidEvmKey,
    #[error("EVM personal-message signing failed")]
    EvmSigning,
    #[error("Base USDC transfer authorization is invalid")]
    InvalidEvmAuthorization,
    #[error("NEAR Intents transfer authorization is invalid")]
    InvalidNearIntentsAuthorization,
    #[error("NEAR Intents approval was consumed or belongs to another session")]
    ConsumedNearIntentsAuthorization,
    #[error("NEAR Intents state nonce must be exactly 12 bytes")]
    InvalidNearIntentsStateNonce,
    #[error("NEAR Intents state envelope is malformed or unsupported")]
    InvalidNearIntentsStateEnvelope,
    #[error("NEAR Intents state exceeds the supported length")]
    NearIntentsStateTooLarge,
    #[error("NEAR Intents state encryption failed")]
    NearIntentsStateEncryption,
    #[error("NEAR Intents state belongs to another vault or was modified")]
    NearIntentsStateAuthentication,
    #[error("Solana key derivation failed")]
    SolanaDerivation,
    #[error("Zcash account derivation failed")]
    ZcashDerivation,
    #[error("Zcash transaction authorization failed")]
    ZcashTransactionAuthorization,
    #[error("Zcash compact-block checkpoint is invalid or belongs to another network")]
    InvalidZcashCheckpoint,
    #[error("Zcash compact-block scan batch must contain between 1 and 100 blocks")]
    InvalidZcashScanBatch,
    #[error("Zcash compact block is malformed")]
    InvalidZcashCompactBlock,
    #[error("Zcash compact-block scanning failed")]
    ZcashScan,
    #[error("vault password must not be empty or exceed the supported length")]
    InvalidVaultPassword,
    #[error("vault input exceeds the supported length")]
    VaultInputTooLong,
    #[error("vault salt must be exactly 16 bytes")]
    InvalidVaultSalt,
    #[error("vault nonce must be exactly 12 bytes")]
    InvalidVaultNonce,
    #[error("vault envelope is malformed or uses an unsupported format")]
    InvalidVaultEnvelope,
    #[error("vault key derivation failed")]
    VaultKeyDerivation,
    #[error("vault encryption failed")]
    VaultEncryption,
    #[error("vault password is incorrect or the envelope was modified")]
    VaultAuthentication,
    #[error("Zcash database nonce must be exactly 12 bytes")]
    InvalidZcashDatabaseNonce,
    #[error("Zcash database snapshot is malformed or uses an unsupported format")]
    InvalidZcashDatabaseSnapshot,
    #[error("Zcash database snapshot exceeds the supported length")]
    ZcashDatabaseSnapshotTooLarge,
    #[error("Zcash database snapshot encryption failed")]
    ZcashDatabaseEncryption,
    #[error("Zcash database snapshot belongs to another vault or was modified")]
    ZcashDatabaseAuthentication,
    #[error("Zcash transfer-state nonce must be exactly 12 bytes")]
    InvalidZcashTransferStateNonce,
    #[error("Zcash transfer-state envelope is malformed or uses an unsupported format")]
    InvalidZcashTransferStateEnvelope,
    #[error("Zcash transfer-state payload exceeds the supported length")]
    ZcashTransferStateTooLarge,
    #[error("Zcash transfer-state encryption failed")]
    ZcashTransferStateEncryption,
    #[error("Zcash transfer state belongs to another vault or was modified")]
    ZcashTransferStateAuthentication,
}

/// Explicit capability report for the current software-vault milestone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VaultCapabilities {
    pub evm_personal_message_signing: CapabilityStatus,
    pub evm_base_usdc_transfer_authorization_signing: CapabilityStatus,
    pub evm_transaction_signing: CapabilityStatus,
    pub solana_message_signing: CapabilityStatus,
    pub solana_transaction_signing: CapabilityStatus,
    pub encrypted_persistence: CapabilityStatus,
    pub zcash_account_derivation: CapabilityStatus,
    pub zcash_transaction_signing: CapabilityStatus,
    pub zcash_shielded_scanning: CapabilityStatus,
}

/// Whether a security-sensitive operation is present in this exact build.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CapabilityStatus {
    Disabled,
    Enabled,
}

impl CapabilityStatus {
    #[must_use]
    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

impl VaultCapabilities {
    /// Reports only operations implemented and covered by deterministic fixtures.
    #[must_use]
    pub const fn current() -> Self {
        Self {
            evm_personal_message_signing: CapabilityStatus::Enabled,
            evm_base_usdc_transfer_authorization_signing: CapabilityStatus::Enabled,
            evm_transaction_signing: CapabilityStatus::Disabled,
            solana_message_signing: CapabilityStatus::Enabled,
            solana_transaction_signing: CapabilityStatus::Disabled,
            encrypted_persistence: CapabilityStatus::Enabled,
            zcash_account_derivation: CapabilityStatus::Enabled,
            zcash_transaction_signing: CapabilityStatus::Enabled,
            zcash_shielded_scanning: CapabilityStatus::Enabled,
        }
    }
}

/// In-memory recovery-seed vault.
///
/// The normalized BIP-39 seed is zeroized on drop. The phrase and passphrase are not retained,
/// and no API exposes the seed or a derived private key. This type deliberately has no clone or
/// serialization implementation.
pub struct RecoverySeedVault {
    seed: SecretVec<u8>,
    authorization_scope: Arc<()>,
    near_intents_signed_nonces: Mutex<BTreeSet<[u8; 32]>>,
    confidential_intents_signed_nonces: Mutex<BTreeSet<[u8; 32]>>,
}

impl RecoverySeedVault {
    /// Validates an English BIP-39 phrase and derives its 64-byte seed.
    ///
    /// A BIP-39 passphrase changes the derived wallet; it does not encrypt the phrase.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::InvalidMnemonic`] when the phrase has invalid words, length, or
    /// checksum.
    pub fn from_mnemonic(phrase: &str, passphrase: &str) -> Result<Self, VaultError> {
        let mnemonic =
            Mnemonic::parse_in(Language::English, phrase).map_err(VaultError::InvalidMnemonic)?;
        let mut seed = mnemonic.to_seed(passphrase);
        let vault = Self {
            seed: SecretVec::new(seed.to_vec()),
            authorization_scope: Arc::new(()),
            near_intents_signed_nonces: Mutex::new(BTreeSet::new()),
            confidential_intents_signed_nonces: Mutex::new(BTreeSet::new()),
        };
        seed.zeroize();
        Ok(vault)
    }

    /// Returns public account metadata without exposing the derived private key.
    ///
    /// # Errors
    ///
    /// Returns an account-index, EVM derivation, or key error if the requested account cannot be
    /// derived.
    pub fn evm_account(&self, index: u32) -> Result<EvmAccount, VaultError> {
        evm::account(self.seed.expose_secret(), index)
    }

    /// Signs an EIP-191 personal message with the requested EVM account.
    ///
    /// # Errors
    ///
    /// Returns an account-index, EVM derivation, key, or signing error when the operation cannot
    /// complete.
    pub fn sign_evm_personal_message(
        &self,
        index: u32,
        message: &[u8],
    ) -> Result<EvmPersonalSignature, VaultError> {
        evm::sign_personal_message(self.seed.expose_secret(), index, message)
    }

    /// Signs one fixed-domain Base USDC EIP-3009 transfer authorization.
    ///
    /// The caller cannot change the chain, token contract, domain name, domain version, or typed
    /// data shape. The derived account is always the `from` address. The authorization is bounded
    /// to one non-zero recipient, amount, nonce, and at most fifteen minutes.
    ///
    /// # Errors
    ///
    /// Returns an account-index, authorization, EVM derivation, key, or signing error.
    pub fn sign_base_usdc_transfer_authorization(
        &self,
        index: u32,
        authorization: &BaseUsdcTransferAuthorization,
    ) -> Result<BaseUsdcTransferAuthorizationSignature, VaultError> {
        evm::sign_base_usdc_transfer_authorization(self.seed.expose_secret(), index, authorization)
    }

    /// Signs the exact reviewed Buy settlement as Base USDC `ReceiveWithAuthorization`.
    /// Does not accept a caller-provided payer, treasury, chain or opaque nonce.
    /// # Errors
    /// Returns an invalid-terms, derivation or signing error.
    pub fn sign_base_buy_settlement(
        &self,
        index: u32,
        terms: &BaseBuySettlement,
    ) -> Result<BaseUsdcTransferAuthorizationSignature, VaultError> {
        evm::sign_base_buy_settlement(self.seed.expose_secret(), index, terms)
    }

    /// Returns public account metadata without exposing the derived private key.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::InvalidAccountIndex`] or [`VaultError::SolanaDerivation`] if the
    /// requested account cannot be derived.
    pub fn solana_account(&self, index: u32) -> Result<SolanaAccount, VaultError> {
        solana::account(self.seed.expose_secret(), index)
    }

    /// Returns public Zcash account metadata for the requested network.
    ///
    /// The Unified Address contains every receiver supported by this build, including the Orchard
    /// receiver that receives Ironwood-pool notes after NU6.3. No spending or viewing key crosses
    /// this boundary.
    ///
    /// # Errors
    ///
    /// Returns an account-index or Zcash derivation error if the account cannot be derived.
    pub fn zcash_account(
        &self,
        network: ZcashNetwork,
        index: u32,
    ) -> Result<ZcashAccount, VaultError> {
        zcash::account(self.seed.expose_secret(), network, index)
    }

    /// Derives the unified full viewing key used by the trusted Zcash wallet database.
    ///
    /// This key can discover received and spent shielded notes but cannot authorize a spend. The
    /// WASM session passes it directly to the Rust database adapter; browser JavaScript must never
    /// receive or persist it separately.
    ///
    /// # Errors
    ///
    /// Returns an account-index or Zcash derivation error if the key cannot be derived.
    pub fn zcash_unified_full_viewing_key(
        &self,
        network: ZcashNetwork,
        index: u32,
    ) -> Result<UnifiedFullViewingKey, VaultError> {
        zcash::unified_full_viewing_key(self.seed.expose_secret(), network, index)
    }

    /// Exports external incoming viewing authority after host-side user authentication.
    /// This reveals incoming payments across this account's receiving addresses, but
    /// cannot spend or recover outgoing payments. Never expose through a dApp RPC.
    ///
    /// # Errors
    /// Returns account-index or key-derivation errors.
    pub fn export_zcash_incoming_viewing_key(
        &self,
        network: ZcashNetwork,
        index: u32,
    ) -> Result<String, VaultError> {
        self.zcash_unified_full_viewing_key(network, index)?
            .to_unified_incoming_viewing_key()
            .encode_revision(&network.consensus_parameters(), zcash_address::unified::Revision::R0)
            .map_err(|_| VaultError::ZcashDerivation)
    }

    /// Adds the Sapling proof-generation key and signs every transparent P2PKH, Sapling, Orchard,
    /// or Ironwood spend
    /// in an already-finalized PCZT that belongs to this account. The unified spending key is
    /// derived and consumed entirely inside the vault crate; only the authorized transaction
    /// container is returned. Transparent authorization is restricted to the account's first
    /// external BIP-44 receiver used by the browser wallet.
    ///
    /// # Errors
    ///
    /// Returns an account-index, key-derivation, PCZT-validation, or signing error.
    pub fn authorize_zcash_pczt(
        &self,
        network: ZcashNetwork,
        index: u32,
        pczt: pczt::Pczt,
    ) -> Result<pczt::Pczt, VaultError> {
        zcash::authorize_zcash_pczt(self.seed.expose_secret(), network, index, pczt)
    }

    /// Starts an Ironwood-aware in-memory shielded scan at a serialized lightwalletd `TreeState`.
    ///
    /// The scanner owns viewing keys derived inside the vault and never exposes them. Its state is
    /// intentionally ephemeral; callers must replay the validated compact-block cache after a
    /// worker restart.
    ///
    /// # Errors
    ///
    /// Returns an account-index, key-derivation, checkpoint, or network-validation error if the
    /// scanner cannot be safely initialized.
    pub fn start_zcash_shielded_scan(
        &self,
        network: ZcashNetwork,
        index: u32,
        checkpoint_message: &[u8],
    ) -> Result<ZcashShieldedScanner, VaultError> {
        ZcashShieldedScanner::from_seed(
            self.seed.expose_secret(),
            network,
            index,
            checkpoint_message,
        )
    }

    /// Encrypts and authenticates a serialized Zcash database with a key bound to this seed,
    /// network, and account. The account index is not written to the envelope.
    ///
    /// # Errors
    ///
    /// Returns an input, account-index, length, key, or encryption error when a versioned snapshot
    /// cannot be produced.
    pub fn encrypt_zcash_database_snapshot(
        &self,
        metadata: ZcashDatabaseSnapshotMetadata,
        database: &[u8],
        nonce: &[u8],
    ) -> Result<Vec<u8>, VaultError> {
        zcash_database_snapshot::encrypt(self.seed.expose_secret(), metadata, database, nonce)
    }

    /// Authenticates and decrypts an encrypted Zcash database without exposing the derived key.
    ///
    /// # Errors
    ///
    /// Returns a format or authentication error for unsupported, modified, wrong-network,
    /// wrong-account, or wrong-vault snapshots.
    pub fn decrypt_zcash_database_snapshot(
        &self,
        network: ZcashNetwork,
        account_index: u32,
        envelope: &[u8],
    ) -> Result<ZcashDatabaseSnapshot, VaultError> {
        zcash_database_snapshot::decrypt(
            self.seed.expose_secret(),
            network,
            account_index,
            envelope,
        )
    }

    /// Encrypts bounded Zcash transfer lifecycle state under a seed- and account-bound key.
    ///
    /// # Errors
    ///
    /// Returns an account-index, length, nonce, or encryption error.
    pub fn encrypt_zcash_transfer_state(
        &self,
        account_index: u32,
        plaintext: &[u8],
        nonce: &[u8],
    ) -> Result<Vec<u8>, VaultError> {
        zcash_transfer_state::encrypt(self.seed.expose_secret(), account_index, plaintext, nonce)
    }

    /// Authenticates and decrypts Zcash transfer lifecycle state without exposing its key.
    ///
    /// # Errors
    ///
    /// Returns a format or authentication error for modified, wrong-account, or wrong-vault data.
    pub fn decrypt_zcash_transfer_state(
        &self,
        account_index: u32,
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        zcash_transfer_state::decrypt(self.seed.expose_secret(), account_index, envelope)
    }

    /// Encrypts a separate Intents journal for this seed's Base account zero.
    /// Requires a fresh 12-byte nonce and 1..=256 KiB plaintext. Its key, magic,
    /// schema and account binding are separate from all existing wallet state.
    /// # Errors
    /// Returns a length, nonce, or encryption error.
    pub fn encrypt_near_intents_state(
        &self,
        plaintext: &[u8],
        nonce: &[u8],
    ) -> Result<Vec<u8>, VaultError> {
        near_intents_state::encrypt(self.seed.expose_secret(), plaintext, nonce)
    }

    /// Authenticates a separate Intents journal without exposing its encryption key.
    /// # Errors
    /// Rejects malformed, cross-domain, altered or wrong-wallet envelopes.
    pub fn decrypt_near_intents_state(
        &self,
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        near_intents_state::decrypt(self.seed.expose_secret(), envelope)
    }

    /// Encrypts the dedicated identity's separate journal. Never rewrites legacy state.
    /// # Errors
    /// Rejects invalid nonces or plaintext outside the bounded envelope size.
    pub fn encrypt_near_intents_state_v2(
        &self,
        plaintext: &[u8],
        nonce: &[u8],
    ) -> Result<Vec<u8>, VaultError> {
        near_intents_state::encrypt_v2(self.seed.expose_secret(), plaintext, nonce)
    }

    /// Decrypts only dedicated v2 journal envelopes for this recovery seed.
    /// # Errors
    /// Rejects legacy, modified, wrong-wallet or otherwise invalid envelopes.
    pub fn decrypt_near_intents_state_v2(
        &self,
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        near_intents_state::decrypt_v2(self.seed.expose_secret(), envelope)
    }

    /// Signs the exact message bytes expected by Solana Wallet Standard `signMessage`.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::InvalidAccountIndex`] or [`VaultError::SolanaDerivation`] if the
    /// requested account cannot be derived.
    pub fn sign_solana_message(
        &self,
        index: u32,
        message: &[u8],
    ) -> Result<SolanaMessageSignature, VaultError> {
        solana::sign_message(self.seed.expose_secret(), index, message)
    }

    /// Returns the capabilities implemented by this vault build.
    #[must_use]
    pub const fn capabilities(&self) -> VaultCapabilities {
        VaultCapabilities::current()
    }
}

impl fmt::Debug for RecoverySeedVault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecoverySeedVault")
            .field("seed", &"[REDACTED]")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{CapabilityStatus, RecoverySeedVault, VaultCapabilities};

    const FIXTURE_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn debug_output_redacts_the_seed() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");

        assert_eq!(
            format!("{vault:?}"),
            "RecoverySeedVault { seed: \"[REDACTED]\" }"
        );
    }

    #[test]
    fn invalid_mnemonic_errors_do_not_echo_input() {
        let invalid_phrase = "this must never appear in an error";
        let error = RecoverySeedVault::from_mnemonic(invalid_phrase, "")
            .expect_err("invalid phrase should be rejected");

        assert!(!error.to_string().contains(invalid_phrase));
    }

    #[test]
    fn capability_report_fails_closed_for_unimplemented_operations() {
        let capabilities = VaultCapabilities::current();

        assert_eq!(
            capabilities.evm_personal_message_signing,
            CapabilityStatus::Enabled
        );
        assert_eq!(
            capabilities.evm_base_usdc_transfer_authorization_signing,
            CapabilityStatus::Enabled
        );
        assert_eq!(
            capabilities.solana_message_signing,
            CapabilityStatus::Enabled
        );
        assert_eq!(
            capabilities.evm_transaction_signing,
            CapabilityStatus::Disabled
        );
        assert_eq!(
            capabilities.solana_transaction_signing,
            CapabilityStatus::Disabled
        );
        assert_eq!(
            capabilities.encrypted_persistence,
            CapabilityStatus::Enabled
        );
        assert_eq!(
            capabilities.zcash_account_derivation,
            CapabilityStatus::Enabled
        );
        assert_eq!(
            capabilities.zcash_transaction_signing,
            CapabilityStatus::Enabled
        );
        assert_eq!(
            capabilities.zcash_shielded_scanning,
            CapabilityStatus::Enabled
        );
    }

    #[test]
    fn account_indexes_cannot_consume_the_hardened_marker_bit() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");
        let invalid_index = 1 << 31;

        assert!(matches!(
            vault.evm_account(invalid_index),
            Err(super::VaultError::InvalidAccountIndex(index)) if index == invalid_index
        ));
        assert!(matches!(
            vault.solana_account(invalid_index),
            Err(super::VaultError::InvalidAccountIndex(index)) if index == invalid_index
        ));
        assert!(matches!(
            vault.zcash_account(super::ZcashNetwork::Mainnet, invalid_index),
            Err(super::VaultError::InvalidAccountIndex(index)) if index == invalid_index
        ));
    }
}

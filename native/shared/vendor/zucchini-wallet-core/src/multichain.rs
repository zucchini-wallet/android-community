use std::{error::Error, fmt, num::NonZeroU64};

use crate::Network;

/// Protocol namespace used to prevent requests from crossing signer boundaries.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChainNamespace {
    Zcash,
    Evm,
    Solana,
}

/// A non-zero EIP-155 chain identifier.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct EvmChainId(NonZeroU64);

impl EvmChainId {
    /// Constructs an EVM chain identifier.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidEvmChainId`] when `chain_id` is zero.
    pub const fn new(chain_id: u64) -> Result<Self, InvalidEvmChainId> {
        match NonZeroU64::new(chain_id) {
            Some(chain_id) => Ok(Self(chain_id)),
            None => Err(InvalidEvmChainId),
        }
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Error returned for an invalid EIP-155 chain identifier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidEvmChainId;

impl fmt::Display for InvalidEvmChainId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("EIP-155 chain IDs must be non-zero")
    }
}

impl Error for InvalidEvmChainId {}

/// Solana clusters supported by the provider contract.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SolanaCluster {
    Mainnet,
    Devnet,
    Testnet,
    Localnet,
}

/// A chain-specific network identifier.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChainId {
    Zcash(Network),
    Evm(EvmChainId),
    Solana(SolanaCluster),
}

impl ChainId {
    #[must_use]
    pub const fn namespace(self) -> ChainNamespace {
        match self {
            Self::Zcash(_) => ChainNamespace::Zcash,
            Self::Evm(_) => ChainNamespace::Evm,
            Self::Solana(_) => ChainNamespace::Solana,
        }
    }
}

/// Dapp-callable methods. A grant permits requesting approval; it never permits silent signing.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WalletMethod {
    ZcashRequestTransaction,
    EvmPersonalSign,
    EvmSignTypedDataV4,
    EvmSendTransaction,
    SolanaSignIn,
    SolanaSignMessage,
    SolanaSignTransaction,
    SolanaSignAndSendTransaction,
}

impl WalletMethod {
    #[must_use]
    pub const fn namespace(self) -> ChainNamespace {
        match self {
            Self::ZcashRequestTransaction => ChainNamespace::Zcash,
            Self::EvmPersonalSign | Self::EvmSignTypedDataV4 | Self::EvmSendTransaction => {
                ChainNamespace::Evm
            }
            Self::SolanaSignIn
            | Self::SolanaSignMessage
            | Self::SolanaSignTransaction
            | Self::SolanaSignAndSendTransaction => ChainNamespace::Solana,
        }
    }
}

/// An internal account identifier bound to one chain.
///
/// This identifier is intentionally not a public address. Provider layers decide when an origin
/// may learn an address; the authorization layer uses an opaque stable identifier.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AccountReference {
    chain: ChainId,
    id: String,
}

impl AccountReference {
    /// Constructs an opaque account reference.
    ///
    /// # Errors
    ///
    /// Returns [`RequestValidationError::EmptyAccountId`] if `id` is empty.
    pub fn new(chain: ChainId, id: impl Into<String>) -> Result<Self, RequestValidationError> {
        let id = id.into();
        if id.is_empty() {
            return Err(RequestValidationError::EmptyAccountId);
        }
        Ok(Self { chain, id })
    }

    #[must_use]
    pub const fn chain(&self) -> ChainId {
        self.chain
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// Metadata authorized before a chain-specific payload reaches an approval screen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DappRequest {
    origin: String,
    account: AccountReference,
    method: WalletMethod,
}

impl DappRequest {
    /// Constructs request metadata and rejects a method from another chain namespace.
    ///
    /// `origin` must come from the browser or native session boundary in canonical origin form; it
    /// must never be accepted from a dapp-supplied payload.
    ///
    /// # Errors
    ///
    /// Returns [`RequestValidationError`] when the origin is empty or the method does not belong
    /// to the account's chain namespace.
    pub fn new(
        origin: impl Into<String>,
        account: AccountReference,
        method: WalletMethod,
    ) -> Result<Self, RequestValidationError> {
        let origin = origin.into();
        if origin.is_empty() {
            return Err(RequestValidationError::EmptyOrigin);
        }
        if account.chain().namespace() != method.namespace() {
            return Err(RequestValidationError::MethodChainMismatch);
        }
        Ok(Self {
            origin,
            account,
            method,
        })
    }

    #[must_use]
    pub fn origin(&self) -> &str {
        &self.origin
    }

    #[must_use]
    pub const fn account(&self) -> &AccountReference {
        &self.account
    }

    #[must_use]
    pub const fn method(&self) -> WalletMethod {
        self.method
    }
}

/// A per-origin allowlist for requesting explicit wallet approvals.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PermissionGrant {
    origin: String,
    chain: ChainId,
    account_ids: Vec<String>,
    methods: Vec<WalletMethod>,
    expires_at_epoch_ms: Option<u64>,
}

impl PermissionGrant {
    /// Creates a permission grant after validating its chain scope.
    ///
    /// # Errors
    ///
    /// Returns [`GrantValidationError`] when the origin, accounts, or methods are empty, or a
    /// method belongs to a different chain namespace.
    pub fn new(
        origin: impl Into<String>,
        chain: ChainId,
        account_ids: Vec<String>,
        methods: Vec<WalletMethod>,
        expires_at_epoch_ms: Option<u64>,
    ) -> Result<Self, GrantValidationError> {
        let origin = origin.into();
        if origin.is_empty() {
            return Err(GrantValidationError::EmptyOrigin);
        }
        if account_ids.is_empty() || account_ids.iter().any(String::is_empty) {
            return Err(GrantValidationError::InvalidAccountIds);
        }
        if methods.is_empty() {
            return Err(GrantValidationError::EmptyMethods);
        }
        if methods
            .iter()
            .any(|method| method.namespace() != chain.namespace())
        {
            return Err(GrantValidationError::MethodChainMismatch);
        }

        Ok(Self {
            origin,
            chain,
            account_ids,
            methods,
            expires_at_epoch_ms,
        })
    }

    /// Verifies whether `request` may be presented to the user for explicit approval.
    ///
    /// Success is not signing authorization. Every signing and transaction request still requires
    /// a separate user approval decision.
    ///
    /// # Errors
    ///
    /// Returns [`AuthorizationError`] for the first scope mismatch or expired grant.
    pub fn authorize(
        &self,
        request: &DappRequest,
        now_epoch_ms: u64,
    ) -> Result<(), AuthorizationError> {
        if self
            .expires_at_epoch_ms
            .is_some_and(|expires_at| now_epoch_ms >= expires_at)
        {
            return Err(AuthorizationError::Expired);
        }
        if self.origin != request.origin {
            return Err(AuthorizationError::OriginMismatch);
        }
        if self.chain != request.account.chain {
            return Err(AuthorizationError::ChainMismatch);
        }
        if !self.account_ids.contains(&request.account.id) {
            return Err(AuthorizationError::AccountNotGranted);
        }
        if !self.methods.contains(&request.method) {
            return Err(AuthorizationError::MethodNotGranted);
        }
        Ok(())
    }
}

/// Invalid request metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestValidationError {
    EmptyOrigin,
    EmptyAccountId,
    MethodChainMismatch,
}

impl fmt::Display for RequestValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::EmptyOrigin => "request origin must not be empty",
            Self::EmptyAccountId => "account ID must not be empty",
            Self::MethodChainMismatch => "wallet method does not belong to the account chain",
        })
    }
}

impl Error for RequestValidationError {}

/// Invalid permission grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrantValidationError {
    EmptyOrigin,
    InvalidAccountIds,
    EmptyMethods,
    MethodChainMismatch,
}

impl fmt::Display for GrantValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::EmptyOrigin => "permission origin must not be empty",
            Self::InvalidAccountIds => "permission account IDs must be non-empty",
            Self::EmptyMethods => "permission methods must not be empty",
            Self::MethodChainMismatch => "permission method does not belong to the grant chain",
        })
    }
}

impl Error for GrantValidationError {}

/// A permission grant does not authorize a dapp request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthorizationError {
    Expired,
    OriginMismatch,
    ChainMismatch,
    AccountNotGranted,
    MethodNotGranted,
}

impl fmt::Display for AuthorizationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Expired => "permission grant has expired",
            Self::OriginMismatch => "request origin is not granted",
            Self::ChainMismatch => "request chain is not granted",
            Self::AccountNotGranted => "request account is not granted",
            Self::MethodNotGranted => "request method is not granted",
        })
    }
}

impl Error for AuthorizationError {}

#[cfg(test)]
mod tests {
    use super::{
        AccountReference, AuthorizationError, ChainId, DappRequest, EvmChainId,
        GrantValidationError, PermissionGrant, RequestValidationError, SolanaCluster, WalletMethod,
    };

    const NOW: u64 = 1_800_000_000_000;

    fn base() -> ChainId {
        ChainId::Evm(EvmChainId::new(8_453).expect("Base chain ID is valid"))
    }

    fn base_account() -> AccountReference {
        AccountReference::new(base(), "account-1").expect("valid account")
    }

    #[test]
    fn exact_origin_account_chain_and_method_are_required() {
        let grant = PermissionGrant::new(
            "https://app.example",
            base(),
            vec!["account-1".to_owned()],
            vec![WalletMethod::EvmPersonalSign],
            Some(NOW + 1_000),
        )
        .expect("valid grant");
        let request = DappRequest::new(
            "https://app.example",
            base_account(),
            WalletMethod::EvmPersonalSign,
        )
        .expect("valid request");

        assert_eq!(grant.authorize(&request, NOW), Ok(()));

        let wrong_origin = DappRequest::new(
            "https://lookalike.example",
            base_account(),
            WalletMethod::EvmPersonalSign,
        )
        .expect("valid request metadata");
        assert_eq!(
            grant.authorize(&wrong_origin, NOW),
            Err(AuthorizationError::OriginMismatch)
        );

        let wrong_method = DappRequest::new(
            "https://app.example",
            base_account(),
            WalletMethod::EvmSendTransaction,
        )
        .expect("valid request metadata");
        assert_eq!(
            grant.authorize(&wrong_method, NOW),
            Err(AuthorizationError::MethodNotGranted)
        );
    }

    #[test]
    fn expired_grants_fail_closed() {
        let grant = PermissionGrant::new(
            "https://app.example",
            base(),
            vec!["account-1".to_owned()],
            vec![WalletMethod::EvmPersonalSign],
            Some(NOW),
        )
        .expect("valid grant");
        let request = DappRequest::new(
            "https://app.example",
            base_account(),
            WalletMethod::EvmPersonalSign,
        )
        .expect("valid request");

        assert_eq!(
            grant.authorize(&request, NOW),
            Err(AuthorizationError::Expired)
        );
    }

    #[test]
    fn cross_chain_methods_are_rejected_before_authorization() {
        let solana_account =
            AccountReference::new(ChainId::Solana(SolanaCluster::Devnet), "solana-account-1")
                .expect("valid account");
        assert_eq!(
            DappRequest::new(
                "https://app.example",
                solana_account,
                WalletMethod::EvmPersonalSign,
            ),
            Err(RequestValidationError::MethodChainMismatch)
        );

        assert_eq!(
            PermissionGrant::new(
                "https://app.example",
                base(),
                vec!["account-1".to_owned()],
                vec![WalletMethod::SolanaSignMessage],
                None,
            ),
            Err(GrantValidationError::MethodChainMismatch)
        );
    }

    #[test]
    fn zero_is_not_a_valid_evm_chain_id() {
        assert!(EvmChainId::new(0).is_err());
    }
}

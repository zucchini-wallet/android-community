#![forbid(unsafe_code)]

mod multichain;

use zcash_protocol::consensus::{
    BlockHeight, BranchId, Network as ZcashNetwork, NetworkUpgrade, Parameters,
};

pub use multichain::{
    AccountReference, AuthorizationError, ChainId, ChainNamespace, DappRequest, EvmChainId,
    GrantValidationError, InvalidEvmChainId, PermissionGrant, RequestValidationError,
    SolanaCluster, WalletMethod,
};

/// Version of the platform-neutral wallet engine contract.
pub const ENGINE_API_VERSION: &str = "0.1.0-alpha.24";

/// NU6.3 consensus branch identifier used after Ironwood activation.
pub const IRONWOOD_BRANCH_ID: u32 = 0x37a5_165b;

/// Networks supported by the wallet engine contract.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Network {
    Mainnet,
    Testnet,
}

impl Network {
    /// Returns the upstream consensus parameters used by storage and key adapters.
    #[must_use]
    pub const fn consensus_parameters(self) -> ZcashNetwork {
        match self {
            Self::Mainnet => ZcashNetwork::MainNetwork,
            Self::Testnet => ZcashNetwork::TestNetwork,
        }
    }

    /// Returns the canonical NU6.3 activation height published by librustzcash.
    ///
    /// # Panics
    ///
    /// Panics if an upstream production-network definition omits NU6.3. This would indicate an
    /// incompatible `zcash_protocol` release and must fail during testing instead of silently
    /// selecting a height.
    #[must_use]
    pub fn ironwood_activation_height(self) -> u32 {
        self.consensus_parameters()
            .activation_height(NetworkUpgrade::Nu6_3)
            .map(u32::from)
            .expect("production Zcash networks define an NU6.3 activation height")
    }

    /// Returns whether Ironwood consensus rules are active at `height`.
    #[must_use]
    pub fn is_ironwood_active(self, height: u32) -> bool {
        self.consensus_parameters()
            .is_nu_active(NetworkUpgrade::Nu6_3, BlockHeight::from_u32(height))
    }

    /// Returns the consensus branch identifier active at `height`.
    #[must_use]
    pub fn consensus_branch_id(self, height: u32) -> u32 {
        BranchId::for_height(&self.consensus_parameters(), BlockHeight::from_u32(height)).into()
    }
}

/// Shielded and transparent value pools exposed to applications.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValuePool {
    Transparent,
    Sapling,
    Orchard,
    Ironwood,
}

/// Capabilities reported by a concrete engine build.
///
/// `ironwood` means that both the upstream consensus rules and an Ironwood-aware wallet schema are
/// present. Synchronization and transaction creation remain separate gates so an incomplete engine
/// cannot accidentally advertise itself as a usable wallet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EngineCapabilities {
    pub api_version: &'static str,
    pub ironwood: bool,
    pub network: Network,
    pub synchronization: bool,
    pub transaction_creation: bool,
}

impl EngineCapabilities {
    #[must_use]
    pub const fn interface_only(network: Network) -> Self {
        Self {
            api_version: ENGINE_API_VERSION,
            ironwood: false,
            network,
            synchronization: false,
            transaction_creation: false,
        }
    }

    /// Reports the capabilities of the native database milestone.
    #[must_use]
    pub const fn native_storage(network: Network, ironwood_schema_present: bool) -> Self {
        Self {
            api_version: ENGINE_API_VERSION,
            ironwood: ironwood_schema_present,
            network,
            synchronization: false,
            transaction_creation: false,
        }
    }

    /// Returns whether this engine can currently operate as an end-user wallet.
    #[must_use]
    pub const fn is_wallet_usable(&self) -> bool {
        self.ironwood && self.synchronization && self.transaction_creation
    }
}

#[cfg(test)]
mod tests {
    use super::{ENGINE_API_VERSION, EngineCapabilities, IRONWOOD_BRANCH_ID, Network};

    #[test]
    fn mainnet_ironwood_activation_boundary_matches_upstream() {
        let network = Network::Mainnet;

        assert_eq!(network.ironwood_activation_height(), 3_428_143);
        assert!(!network.is_ironwood_active(3_428_142));
        assert!(network.is_ironwood_active(3_428_143));
        assert_eq!(network.consensus_branch_id(3_428_143), IRONWOOD_BRANCH_ID);
    }

    #[test]
    fn testnet_ironwood_activation_boundary_matches_upstream() {
        let network = Network::Testnet;

        assert_eq!(network.ironwood_activation_height(), 4_134_000);
        assert!(!network.is_ironwood_active(4_133_999));
        assert!(network.is_ironwood_active(4_134_000));
        assert_eq!(network.consensus_branch_id(4_134_000), IRONWOOD_BRANCH_ID);
    }

    #[test]
    fn nu7_boundaries_keep_ironwood_before_activation_on_each_network() {
        assert_eq!(Network::Testnet.consensus_branch_id(4_465_025), IRONWOOD_BRANCH_ID);
        assert_eq!(Network::Testnet.consensus_branch_id(4_465_026), 0x7719_0ad9);
        assert_eq!(Network::Testnet.consensus_branch_id(4_600_000), 0x7719_0ad9);
        assert_eq!(Network::Mainnet.consensus_branch_id(3_543_404), IRONWOOD_BRANCH_ID);
        assert_eq!(Network::Mainnet.consensus_branch_id(3_543_405), 0x7719_0ad9);
        assert_eq!(Network::Mainnet.consensus_branch_id(3_543_406), 0x7719_0ad9);
    }

    #[test]
    fn zip280_uses_the_official_activation_height_on_each_network() {
        for (network, height) in [(Network::Mainnet, 3_685_000), (Network::Testnet, 4_726_000)] {
            assert_eq!(network.consensus_branch_id(height - 1), 0x7719_0ad9);
            assert_eq!(network.consensus_branch_id(height), 0x42e1_3092);
            assert_eq!(network.consensus_branch_id(height + 1), 0x42e1_3092);
        }
    }

    #[test]
    fn storage_milestone_does_not_claim_sync_or_spending() {
        let capabilities = EngineCapabilities::native_storage(Network::Testnet, true);

        assert_eq!(capabilities.api_version, ENGINE_API_VERSION);
        assert!(capabilities.ironwood);
        assert!(!capabilities.synchronization);
        assert!(!capabilities.transaction_creation);
        assert!(!capabilities.is_wallet_usable());
    }
}

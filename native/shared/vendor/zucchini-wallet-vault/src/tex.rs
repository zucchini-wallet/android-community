//! ZIP 320 authorization. The seed and derived spending key never leave the vault.
use super::{ExposeSecret, RecoverySeedVault, VaultError, ZcashNetwork, zcash};
use std::convert::Infallible;
use zcash_client_backend::{
    data_api::{
        WalletCommitmentTrees, WalletWrite,
        wallet::{SpendingKeys, create_proposed_transactions},
    },
    fees::StandardFeeRule,
    proposal::Proposal,
    wallet::OvkPolicy,
};
use zcash_primitives::transaction::TxId;
use zcash_proofs::prover::LocalTxProver;

impl RecoverySeedVault {
    /// Authorize a single-address shielding proposal for a wallet-owned ZIP 320 return.
    ///
    /// # Errors
    /// Fails if the child is hardened or the inputs do not belong to this key.
    pub fn authorize_tex_refund_pczt(
        &self,
        network: ZcashNetwork,
        index: u32,
        child: u32,
        pczt: pczt::Pczt,
    ) -> Result<pczt::Pczt, VaultError> {
        if pczt.transparent().inputs().is_empty() || !pczt.transparent().outputs().is_empty() {
            return Err(VaultError::ZcashTransactionAuthorization);
        }
        zcash::authorize_scoped_pczt(self.seed.expose_secret(), network, index, pczt, Some(child))
    }
    /// Build and persist both dependent ZIP 320 transactions in one wallet operation.
    ///
    /// # Errors
    /// Rejects other shapes, stale proposals, or signing and persistence failures.
    pub fn authorize_tex_exchange<DbT: WalletWrite + WalletCommitmentTrees, N>(
        &self,
        network: ZcashNetwork,
        index: u32,
        db: &mut DbT,
        proposal: &Proposal<StandardFeeRule, N>,
    ) -> Result<[TxId; 2], VaultError> {
        let first = proposal.steps().first();
        let last = proposal.steps().last();
        if proposal.steps().len() != 2
            || first.shielded_inputs().is_none()
            || !first.transparent_inputs().is_empty()
            || !first.payment_pools().is_empty()
            || first
                .balance()
                .proposed_change()
                .iter()
                .filter(|c| c.is_ephemeral())
                .count()
                != 1
            || last.shielded_inputs().is_some()
            || !last.transparent_inputs().is_empty()
            || last.prior_step_inputs().len() != 1
            || last.payment_pools().len() != 1
            || !last.balance().proposed_change().is_empty()
        {
            return Err(VaultError::ZcashTransactionAuthorization);
        }
        let usk = zcash::unified_spending_key(self.seed.expose_secret(), network, index)?;
        let prover = LocalTxProver::bundled();
        let ids = create_proposed_transactions::<_, _, Infallible, _, Infallible, _>(
            db,
            &network.consensus_parameters(),
            &prover,
            &prover,
            &SpendingKeys::from_unified_spending_key(usk),
            OvkPolicy::Sender,
            proposal,
            None,
        )
        .map_err(|_| VaultError::ZcashTransactionAuthorization)?;
        Ok([*ids.first(), *ids.last()])
    }
}

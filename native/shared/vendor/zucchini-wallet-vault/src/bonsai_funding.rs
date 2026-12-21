//! Sign only a wallet-created v7 unshielding. No spending keys cross the vault boundary.
use super::{RecoverySeedVault, VaultError, ZcashNetwork, zcash};
use orchard::keys::{FullViewingKey, Scope, SpendAuthorizingKey};
use secrecy::ExposeSecret;
use zcash_address::unified::PQ_FORMAT_0;
use zcash_client_backend::pq_transparent::payment::{Destination, QuotedPayment};
use zcash_primitives::transaction::{
    Transaction, TxVersion, builder::cached_orchard_proving_key,
    components::orchard::bundle_version_for_branch,
};
use zcash_protocol::{
    consensus::{BlockHeight, BranchId},
    value::{BalanceError, Zatoshis},
};

const INVALID: VaultError = VaultError::ZcashTransactionAuthorization;

impl RecoverySeedVault {
    /// Prove and authorize a local Ironwood spend to exactly one reviewed PQ output.
    ///
    /// # Errors
    /// Rejects foreign change, mixed sources, an incorrect fee, or an incomplete signature.
    pub fn sign_ironwood_bonsai(
        &self,
        network: ZcashNetwork,
        target: BlockHeight,
        recipient: &str,
        quote: QuotedPayment,
    ) -> Result<Transaction, VaultError> {
        let params = network.consensus_parameters();
        let Some(Destination::PqTransparent(to)) =
            Destination::from_payment_address(&params, target, recipient).map_err(|_| INVALID)?
        else {
            return Err(INVALID);
        };
        let usk = zcash::unified_spending_key(self.seed.expose_secret(), network, 0)?;
        let change = FullViewingKey::from(usk.orchard()).address_at(0u32, Scope::Internal);
        let mut request = quote.pczt;
        let outputs = request.ironwood_outputs().map_err(|_| INVALID)?;
        let spends = request
            .ironwood_spend_nullifiers()
            .map_err(|_| INVALID)?
            .len();
        let [pq] = request.pq_transparent().outputs() else {
            return Err(INVALID);
        };
        let valid = |out: &zcash_primitives::transaction::v7::PqTxOut| {
            out.value() == quote.recipient_value
                && out.format() == PQ_FORMAT_0
                && out.scheme() == to.scheme().byte()
                && out.commitment() == to.commitment()
        };
        if !valid(pq.txout())
            || spends == 0
            || request.has_sapling_or_orchard()
            || !request.transparent().inputs().is_empty()
            || !request.transparent().outputs().is_empty()
            || !request.pq_transparent().inputs().is_empty()
            || request.zip233_amount().map_err(|_| INVALID)? != Zatoshis::ZERO
            || request.expiry_height() < target
            || request.fee().map_err(|_| INVALID)? != quote.fee
            || outputs.len() != usize::from(quote.change_value != Zatoshis::ZERO)
            || outputs
                .iter()
                .any(|o| o.recipient != change || o.value != quote.change_value)
        {
            return Err(INVALID);
        }
        request.check_value_balance().map_err(|_| INVALID)?;
        request.finalize_io().map_err(|_| INVALID)?;
        let version = bundle_version_for_branch(BranchId::Nu8, orchard::ValuePool::Ironwood)
            .ok_or(INVALID)?;
        request
            .prove(cached_orchard_proving_key(version.circuit_version()).map_err(|_| INVALID)?)
            .map_err(|_| INVALID)?;
        if request
            .sign_ironwood(&SpendAuthorizingKey::from(usk.orchard()))
            .map_err(|_| INVALID)?
            != spends
        {
            return Err(INVALID);
        }
        let expiry = request.expiry_height();
        let tx = request
            .finalize()
            .map_err(|_| INVALID)?
            .extract()
            .map_err(|_| INVALID)?;
        // ZIP 2002: for v7 this reads the fee bundle with no previous-output lookup.
        let fee = tx
            .fee_paid(|_| Err(BalanceError::Underflow))
            .map_err(|_| INVALID)?;
        if tx.version() != TxVersion::V7
            || tx.consensus_branch_id() != BranchId::Nu8
            || tx.expiry_height() != expiry
            || fee != Some(quote.fee)
            || !matches!(tx.pq_parts().map(zcash_primitives::transaction::v7::PqParts::outputs),Some([coin]) if valid(coin))
        {
            return Err(INVALID);
        }
        Ok(tx)
    }
}

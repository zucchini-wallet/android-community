use orchard::note::Nullifier as OrchardNullifier;
use prost::Message;
use sapling::Nullifier as SaplingNullifier;
use zcash_client_backend::{
    data_api::BlockMetadata,
    proto::{compact_formats::CompactBlock, service::TreeState},
    scanning::{Nullifiers, ScanningKeys, scan_block},
};
use zcash_keys::keys::UnifiedSpendingKey;
use zip32::AccountId;

use crate::{MAX_ACCOUNT_INDEX, VaultError, ZcashNetwork};

/// Maximum number of compact blocks accepted by one scanner call.
pub const MAX_ZCASH_SCAN_BATCH_BLOCKS: usize = 100;

/// A shielded balance and activity summary derived by replaying validated compact blocks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ZcashShieldedScanSummary {
    pub account_index: u32,
    pub network: ZcashNetwork,
    pub scanned_height: u32,
    pub sapling_balance_zatoshis: u64,
    pub orchard_balance_zatoshis: u64,
    pub ironwood_balance_zatoshis: u64,
    pub relevant_transactions: u32,
    pub received_notes: u32,
    pub spent_notes: u32,
}

impl ZcashShieldedScanSummary {
    /// Returns the total shielded balance with overflow checking.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::ZcashScan`] if the pool totals exceed the supported range.
    pub fn shielded_balance_zatoshis(&self) -> Result<u64, VaultError> {
        self.sapling_balance_zatoshis
            .checked_add(self.orchard_balance_zatoshis)
            .and_then(|value| value.checked_add(self.ironwood_balance_zatoshis))
            .ok_or(VaultError::ZcashScan)
    }
}

/// In-memory Zcash compact-block replay state.
///
/// Viewing keys and unspent nullifiers never cross the vault boundary. The scanner is intentionally
/// not serializable: a browser worker restart must replay the validated cache from its checkpoint.
pub struct ZcashShieldedScanner {
    account_index: u32,
    network: ZcashNetwork,
    scanning_keys: ScanningKeys<u32, (u32, zip32::Scope)>,
    nullifiers: Nullifiers<u32>,
    prior_block: BlockMetadata,
    sapling_notes: Vec<(SaplingNullifier, u64)>,
    orchard_notes: Vec<(OrchardNullifier, u64)>,
    ironwood_notes: Vec<(OrchardNullifier, u64)>,
    relevant_transactions: u32,
    received_notes: u32,
    spent_notes: u32,
}

impl ZcashShieldedScanner {
    pub(crate) fn from_seed(
        seed: &[u8],
        network: ZcashNetwork,
        account_index: u32,
        checkpoint_message: &[u8],
    ) -> Result<Self, VaultError> {
        if account_index > MAX_ACCOUNT_INDEX {
            return Err(VaultError::InvalidAccountIndex(account_index));
        }
        let account_id = AccountId::try_from(account_index)
            .map_err(|_| VaultError::InvalidAccountIndex(account_index))?;
        let parameters = network.consensus_parameters();
        let spending_key = UnifiedSpendingKey::from_seed(&parameters, seed, account_id)
            .map_err(|_| VaultError::ZcashDerivation)?;
        let tree_state = TreeState::decode(checkpoint_message)
            .map_err(|_| VaultError::InvalidZcashCheckpoint)?;
        validate_tree_state_network(&tree_state, network)?;
        let chain_state = tree_state
            .to_chain_state()
            .map_err(|_| VaultError::InvalidZcashCheckpoint)?;
        let prior_block = BlockMetadata::from_parts(
            chain_state.block_height(),
            chain_state.block_hash(),
            tree_size(chain_state.final_sapling_tree().tree_size())?,
            tree_size(chain_state.final_orchard_tree().tree_size())?,
            tree_size(chain_state.final_ironwood_tree().tree_size())?,
        );

        Ok(Self {
            account_index,
            network,
            scanning_keys: ScanningKeys::from_account_ufvks([(
                account_index,
                spending_key.to_unified_full_viewing_key(),
            )]),
            nullifiers: Nullifiers::empty(),
            prior_block,
            sapling_notes: vec![],
            orchard_notes: vec![],
            ironwood_notes: vec![],
            relevant_transactions: 0,
            received_notes: 0,
            spent_notes: 0,
        })
    }

    /// Trial-decrypts one contiguous compact-block batch and advances the in-memory summary.
    ///
    /// # Errors
    ///
    /// Returns a bounded-input, protobuf, chain-continuity, tree-size, or arithmetic error if the
    /// batch cannot be safely scanned.
    pub fn scan_compact_blocks(
        &mut self,
        compact_block_messages: &[Vec<u8>],
    ) -> Result<ZcashShieldedScanSummary, VaultError> {
        if compact_block_messages.is_empty()
            || compact_block_messages.len() > MAX_ZCASH_SCAN_BATCH_BLOCKS
        {
            return Err(VaultError::InvalidZcashScanBatch);
        }

        for message in compact_block_messages {
            let compact_block = CompactBlock::decode(message.as_slice())
                .map_err(|_| VaultError::InvalidZcashCompactBlock)?;
            let scanned = scan_block(
                &self.network.consensus_parameters(),
                compact_block,
                &self.scanning_keys,
                &self.nullifiers,
                Some(&self.prior_block),
            )
            .map_err(|_| VaultError::ZcashScan)?;

            for transaction in scanned.transactions() {
                self.relevant_transactions = self
                    .relevant_transactions
                    .checked_add(1)
                    .ok_or(VaultError::ZcashScan)?;

                for spend in transaction.sapling_spends() {
                    remove_note(&mut self.sapling_notes, spend.nf())?;
                    self.spent_notes = self
                        .spent_notes
                        .checked_add(1)
                        .ok_or(VaultError::ZcashScan)?;
                }
                for spend in transaction.orchard_spends() {
                    remove_note(&mut self.orchard_notes, spend.nf())?;
                    self.spent_notes = self
                        .spent_notes
                        .checked_add(1)
                        .ok_or(VaultError::ZcashScan)?;
                }
                for spend in transaction.ironwood_spends() {
                    remove_note(&mut self.ironwood_notes, spend.nf())?;
                    self.spent_notes = self
                        .spent_notes
                        .checked_add(1)
                        .ok_or(VaultError::ZcashScan)?;
                }

                for output in transaction.sapling_outputs() {
                    let nf = output.nf().copied().ok_or(VaultError::ZcashScan)?;
                    self.sapling_notes.push((nf, output.note().value().inner()));
                    self.received_notes = self
                        .received_notes
                        .checked_add(1)
                        .ok_or(VaultError::ZcashScan)?;
                }
                for output in transaction.orchard_outputs() {
                    let nf = output.nf().copied().ok_or(VaultError::ZcashScan)?;
                    self.orchard_notes
                        .push((nf, output.note().0.value().inner()));
                    self.received_notes = self
                        .received_notes
                        .checked_add(1)
                        .ok_or(VaultError::ZcashScan)?;
                }
                for output in transaction.ironwood_outputs() {
                    let nf = output.nf().copied().ok_or(VaultError::ZcashScan)?;
                    self.ironwood_notes
                        .push((nf, output.note().0.value().inner()));
                    self.received_notes = self
                        .received_notes
                        .checked_add(1)
                        .ok_or(VaultError::ZcashScan)?;
                }
            }

            self.nullifiers.update_with(&scanned);
            self.prior_block = scanned.to_block_metadata();
        }

        self.summary()
    }

    /// Returns the current in-memory summary without advancing the scanner.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::ZcashScan`] if a pool balance exceeds the supported range.
    pub fn summary(&self) -> Result<ZcashShieldedScanSummary, VaultError> {
        Ok(ZcashShieldedScanSummary {
            account_index: self.account_index,
            network: self.network,
            scanned_height: self.prior_block.block_height().into(),
            sapling_balance_zatoshis: note_balance(&self.sapling_notes)?,
            orchard_balance_zatoshis: note_balance(&self.orchard_notes)?,
            ironwood_balance_zatoshis: note_balance(&self.ironwood_notes)?,
            relevant_transactions: self.relevant_transactions,
            received_notes: self.received_notes,
            spent_notes: self.spent_notes,
        })
    }
}

impl core::fmt::Debug for ZcashShieldedScanner {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("ZcashShieldedScanner")
            .field("account_index", &self.account_index)
            .field("network", &self.network)
            .field("scanned_height", &self.prior_block.block_height())
            .field("scanning_keys", &"[REDACTED]")
            .field("nullifiers", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

fn validate_tree_state_network(
    tree_state: &TreeState,
    expected: ZcashNetwork,
) -> Result<(), VaultError> {
    let valid = match expected {
        ZcashNetwork::Mainnet => matches!(tree_state.network.as_str(), "main" | "mainnet"),
        ZcashNetwork::Testnet => matches!(tree_state.network.as_str(), "test" | "testnet"),
    };
    if valid {
        Ok(())
    } else {
        Err(VaultError::InvalidZcashCheckpoint)
    }
}

fn tree_size(value: u64) -> Result<Option<u32>, VaultError> {
    u32::try_from(value)
        .map(Some)
        .map_err(|_| VaultError::InvalidZcashCheckpoint)
}

fn note_balance<Nf>(notes: &[(Nf, u64)]) -> Result<u64, VaultError> {
    notes.iter().try_fold(0_u64, |total, (_, value)| {
        total.checked_add(*value).ok_or(VaultError::ZcashScan)
    })
}

fn remove_note<Nf: Eq>(notes: &mut Vec<(Nf, u64)>, nullifier: &Nf) -> Result<(), VaultError> {
    let index = notes
        .iter()
        .position(|(candidate, _)| candidate == nullifier)
        .ok_or(VaultError::ZcashScan)?;
    notes.swap_remove(index);
    Ok(())
}

#[cfg(test)]
mod tests {
    use prost::Message;
    use sapling::Nullifier;
    use zcash_client_backend::{proto::service::TreeState, scanning::testing::fake_compact_block};
    use zcash_keys::keys::UnifiedSpendingKey;
    use zcash_protocol::{
        consensus::{BlockHeight, Network},
        value::Zatoshis,
    };
    use zip32::AccountId;

    use super::ZcashShieldedScanner;

    const FIXTURE_SEED: [u8; 64] = [7; 64];

    #[test]
    fn trial_decrypts_a_received_sapling_note() {
        let checkpoint = TreeState {
            network: "test".to_owned(),
            height: 279_999,
            hash: "00".repeat(32),
            ..TreeState::default()
        };
        let usk =
            UnifiedSpendingKey::from_seed(&Network::TestNetwork, &FIXTURE_SEED, AccountId::ZERO)
                .expect("fixture key should derive");
        let dfvk = usk
            .to_unified_full_viewing_key()
            .sapling()
            .expect("Sapling component should exist")
            .clone();
        let block = fake_compact_block(
            BlockHeight::from_u32(280_000),
            zcash_primitives::block::BlockHash([0; 32]),
            Nullifier([9; 32]),
            &dfvk,
            Zatoshis::const_from_u64(123_456),
            false,
            Some((0, 0)),
        );
        let mut scanner = ZcashShieldedScanner::from_seed(
            &FIXTURE_SEED,
            crate::ZcashNetwork::Testnet,
            0,
            &checkpoint.encode_to_vec(),
        )
        .expect("scanner should initialize");

        let summary = scanner
            .scan_compact_blocks(&[block.encode_to_vec()])
            .expect("fixture block should scan");

        assert_eq!(summary.scanned_height, 280_000);
        assert_eq!(summary.sapling_balance_zatoshis, 123_456);
        assert_eq!(summary.shielded_balance_zatoshis().unwrap(), 123_456);
        assert_eq!(summary.received_notes, 1);
        assert_eq!(summary.relevant_transactions, 1);
    }

    #[test]
    fn rejects_a_checkpoint_for_another_network() {
        let checkpoint = TreeState {
            network: "main".to_owned(),
            height: 1,
            hash: "00".repeat(32),
            ..TreeState::default()
        };

        assert!(
            ZcashShieldedScanner::from_seed(
                &FIXTURE_SEED,
                crate::ZcashNetwork::Testnet,
                0,
                &checkpoint.encode_to_vec(),
            )
            .is_err()
        );
    }
}

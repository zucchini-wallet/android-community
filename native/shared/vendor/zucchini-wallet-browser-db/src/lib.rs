#![forbid(unsafe_code)]
mod bonsai_funding;
pub use bonsai_funding::BrowserBonsaiFundingProposal;
mod manual;

use std::{
    collections::BTreeSet, convert::Infallible, error::Error, fmt, io::Cursor, time::SystemTime,
};

#[cfg(target_arch = "wasm32")]
use std::time::{Duration, UNIX_EPOCH};

use prost::Message;
use rand::rngs::ThreadRng;
fn native_rng() -> ThreadRng {
    rand::rng()
}
use rusqlite::{Connection, MAIN_DB, vtab::array};
use transparent::{
    address::{Script, TransparentAddress},
    bundle::{OutPoint, TxOut},
};
use zcash_client_backend::{
    data_api::{
        Account, AccountBirthday, AccountPurpose, CoinbaseFilter, MaxSpendMode,
        enhance_pir::{EnhancePirRead, EnhancementMode, TransactionEnhancementWork},
        transparent_ledger::TransparentLedgerMode, WalletRead, WalletWrite,
        chain::{BlockSource, error::Error as ChainError},
        wallet::{
            ConfirmationsPolicy, create_pczt_from_proposal, decrypt_and_store_transaction,
            extract_and_store_transaction_from_pczt,
            input_selection::{GreedyInputSelector, LockedInputPolicy},
            propose_send_max_transfer, propose_shielding, propose_standard_transfer_to_address,
        },
    },
    fees::{DustOutputPolicy, StandardFeeRule, standard::SingleOutputChangeStrategy},
    proposal::Proposal,
    proto::{
        compact_formats::CompactBlock,
        service::{GetAddressUtxosReply, TreeState},
    },
    scanning::{Nullifiers, ScanningKeys, scan_block},
    wallet::OvkPolicy,
    wallet::WalletTransparentOutput,
};
use zcash_client_sqlite::{ReceivedNoteId, WalletDb, util::Clock, wallet::init::init_wallet_db};
use zcash_keys::{address::Address, encoding::AddressCodec as _, keys::UnifiedFullViewingKey};
use zcash_primitives::transaction::{
    Transaction, TxId,
    builder::{BundlePadding, cached_orchard_proving_key},
    components::orchard::bundle_version_for_branch,
};
use zcash_proofs::prover::LocalTxProver;
use zcash_protocol::{
    PoolType, ShieldedPool,
    consensus::{BlockHeight, BranchId, Network as ZcashNetwork},
    memo::{Memo, MemoBytes},
    value::Zatoshis,
};
use zcash_script::script;
use zeroize::Zeroizing;
use zip321::TransactionRequest;
use zucchini_wallet_core::Network;

/// Errors emitted while opening, restoring, or snapshotting the browser wallet database.
#[derive(Debug)]
pub enum BrowserWalletDbError {
    Database(rusqlite::Error),
    InvalidSnapshot(&'static str),
    Migration(String),
    Protocol(String),
}

impl fmt::Display for BrowserWalletDbError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "browser wallet database error: {error}"),
            Self::InvalidSnapshot(error) => {
                write!(formatter, "invalid browser wallet snapshot: {error}")
            }
            Self::Migration(error) => write!(formatter, "browser wallet migration error: {error}"),
            Self::Protocol(error) => write!(formatter, "browser wallet protocol error: {error}"),
        }
    }
}

impl Error for BrowserWalletDbError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::InvalidSnapshot(_) | Self::Migration(_) | Self::Protocol(_) => None,
        }
    }
}

impl From<rusqlite::Error> for BrowserWalletDbError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

fn validate_shielded_action_limits(pczt: &pczt::Pczt) -> Result<(), BrowserWalletDbError> {
    if matches!(BranchId::try_from(*pczt.global().consensus_branch_id()), Ok(BranchId::Nu7 | BranchId::Nu8))
        && !nu7_shielded_action_counts_fit(
            pczt.sapling().spends().len(),
            pczt.sapling().outputs().len(),
            pczt.orchard().actions().len(),
            pczt.ironwood().actions().len(),
        )
    {
        return Err(BrowserWalletDbError::Protocol(
            "transaction exceeds the NU7 shielded action limits".to_owned(),
        ));
    }
    Ok(())
}

fn nu7_shielded_action_counts_fit(
    sapling_spends: usize,
    sapling_outputs: usize,
    orchard_actions: usize,
    ironwood_actions: usize,
) -> bool {
    let sapling_items = sapling_spends.saturating_add(sapling_outputs);
    sapling_items <= 300
        && sapling_items.saturating_add(orchard_actions).saturating_add(ironwood_actions) <= 330
}

/// An upstream Zcash wallet database whose `SQLite` connection lives only in Rust/WASM memory.
pub struct BrowserWalletDb {
    connection: Connection,
    network: Network,
}

/// An exact, database-backed transfer proposal retained inside Rust until approval or rejection.
#[derive(Clone)]
pub struct BrowserZcashTransferProposal {
    proposal: Proposal<StandardFeeRule, ReceivedNoteId>,
    review: BrowserZcashTransferReview,
}

/// An exact, database-backed transparent-to-Ironwood proposal retained until approval.
#[derive(Clone)]
pub struct BrowserZcashShieldingProposal {
    proposal: Proposal<StandardFeeRule, Infallible>,
    review: BrowserZcashShieldingReview,
}

/// A fully proved transfer plus any verification keys needed for canonical extraction.
pub struct BrowserProvenZcashTransfer {
    pczt: pczt::Pczt,
    sapling_verifying_keys: Option<(
        sapling::circuit::SpendVerifyingKey,
        sapling::circuit::OutputVerifyingKey,
    )>,
}

impl fmt::Debug for BrowserProvenZcashTransfer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BrowserProvenZcashTransfer")
            .field(
                "has_sapling_verifying_keys",
                &self.sapling_verifying_keys.is_some(),
            )
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for BrowserZcashTransferProposal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BrowserZcashTransferProposal")
            .field("review", &self.review)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for BrowserZcashShieldingProposal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BrowserZcashShieldingProposal")
            .field("review", &self.review)
            .finish_non_exhaustive()
    }
}

/// Public fields that the approval UI must display before authorizing a transfer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrowserZcashTransferReview {
    pub first_fee_zatoshis: Option<u64>,
    pub second_fee_zatoshis: Option<u64>,
    pub recipient: String,
    pub amount_zatoshis: u64,
    pub memo: Option<String>,
    pub fee_zatoshis: u64,
    pub target_height: u32,
    pub estimated_size_bytes: Option<u32>,
    pub source_pools: Vec<String>,
    pub destination_pool: String,
    pub change_pools: Vec<String>,
    pub send_max: bool,
}

/// Public fields that an explicit shielding approval must display.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrowserZcashShieldingReview {
    pub from_address: String,
    pub amount_zatoshis: u64,
    pub fee_zatoshis: u64,
    pub target_height: u32,
    pub estimated_size_bytes: Option<u32>,
    pub destination_pool: String,
}

/// A fully authorized transaction stored in the upstream wallet database and ready to submit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrowserZcashAuthorizedTransaction {
    pub txid: String,
    pub raw_transaction: Vec<u8>,
}

/// Result of binding the encrypted wallet database to one recovery account and checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrowserZcashAccountMetadata {
    pub checkpoint_height: u32,
    pub created: bool,
}

/// Database-derived result after one bounded compact-block scan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrowserZcashScanSummary {
    pub fully_scanned_height: u32,
    pub transparent_balance_zatoshis: u64,
    pub shielded_spendable_balance_zatoshis: u64,
    pub sapling_balance_zatoshis: u64,
    pub orchard_balance_zatoshis: u64,
    pub ironwood_balance_zatoshis: u64,
}

/// Database-derived state after truncating the wallet to an exact chain checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrowserZcashRewindResult {
    pub rewound_height: u32,
    pub summary: Option<BrowserZcashScanSummary>,
}

/// One account-scoped transaction row derived from upstream's public `v_transactions` view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrowserZcashTransactionSummary {
    pub txid: String,
    pub expiry_height: Option<u32>,
    pub mined_height: Option<u32>,
    pub account_balance_delta_zatoshis: i64,
    pub total_spent_zatoshis: u64,
    pub total_received_zatoshis: u64,
    pub fee_paid_zatoshis: Option<u64>,
    pub spent_note_count: u32,
    pub sent_note_count: u32,
    pub received_note_count: u32,
    pub memo_count: u32,
    pub received_memos: Vec<String>,
    pub has_change: bool,
    pub expired_unmined: bool,
    pub is_shielding: bool,
    pub pool_crossing_value_zatoshis: Option<u64>,
}

/// Clock implementation that obtains browser time without calling unsupported WASM `SystemTime`.
#[derive(Clone, Copy, Debug)]
struct BrowserClock;

impl Clock for BrowserClock {
    fn now(&self) -> SystemTime {
        #[cfg(target_arch = "wasm32")]
        {
            let milliseconds = js_sys::Date::now();
            let milliseconds = if milliseconds.is_finite() && milliseconds >= 0.0 {
                milliseconds as u64
            } else {
                0
            };
            UNIX_EPOCH + Duration::from_millis(milliseconds)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            SystemTime::now()
        }
    }
}

impl fmt::Debug for BrowserWalletDb {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BrowserWalletDb")
            .field("network", &self.network)
            .finish_non_exhaustive()
    }
}

impl BrowserWalletDb {
    /// Creates an empty database and applies the real `zcash_client_sqlite` migrations.
    ///
    /// # Errors
    ///
    /// Returns a database or migration error if the connection or upstream schema cannot be
    /// initialized.
    pub fn create(network: Network) -> Result<Self, BrowserWalletDbError> {
        let connection = Connection::open_in_memory()?;
        Self::initialize(connection, network)
    }

    /// Restores serialized `SQLite` bytes and applies any newer upstream migrations atomically.
    ///
    /// # Errors
    ///
    /// Returns a snapshot, database, or migration error when the bytes cannot be restored.
    pub fn restore(network: Network, snapshot: &[u8]) -> Result<Self, BrowserWalletDbError> {
        if snapshot.len() < 100 || !snapshot.starts_with(b"SQLite format 3\0") {
            return Err(BrowserWalletDbError::InvalidSnapshot(
                "missing or truncated SQLite header",
            ));
        }
        let mut connection = Connection::open_in_memory()?;
        connection.deserialize_read_exact(MAIN_DB, Cursor::new(snapshot), snapshot.len(), false)?;
        Self::initialize(connection, network)
    }

    #[must_use]
    pub const fn network(&self) -> Network {
        self.network
    }

    /// Serializes the live database into an opaque byte vector owned by Rust.
    ///
    /// The caller must encrypt and authenticate this result before persistence. The eventual WASM
    /// API will combine serialization and encryption so these bytes never cross into JavaScript.
    ///
    /// # Errors
    ///
    /// Returns a database error when the live connection cannot be serialized.
    pub fn snapshot(&mut self) -> Result<Zeroizing<Vec<u8>>, BrowserWalletDbError> {
        Ok(Zeroizing::new(self.connection.serialize(MAIN_DB)?.to_vec()))
    }

    /// Returns the hash that this wallet actually scanned, in RPC display order.
    pub fn scanned_block_hash(&self, height: u32) -> Result<Option<String>, BrowserWalletDbError> {
        let db = wallet_database(&self.connection, zcash_network(self.network));
        db.get_block_hash(height.into())
            .map(|hash| hash.map(|h| h.to_string()))
            .map_err(|e| BrowserWalletDbError::Protocol(e.to_string()))
    }

    /// Rewind a separate in-memory snapshot. Require that saved canonical transaction
    /// bytes survive, including previously mined transactions that became uncertain.
    pub fn checked_fork_rewind(&mut self, checkpoint: &[u8]) -> Result<Self, BrowserWalletDbError> {
        use rusqlite::OptionalExtension;
        let mut updated = Self::restore(self.network, &self.snapshot()?)?;
        let rewind = updated.rewind_to_checkpoint(checkpoint)?;
        let mut before = self.connection.prepare(
            "SELECT txid, raw FROM transactions WHERE raw IS NOT NULL AND (mined_height IS NULL OR mined_height > ?)",
        )?;
        let mut rows = before.query([rewind.rewound_height])?;
        {
            let mut after = updated.connection.prepare(
                "SELECT 1 FROM transactions WHERE txid = ? AND raw = ?",
            )?;
            while let Some(row) = rows.next()? {
                let txid: Vec<u8> = row.get(0)?;
                let raw: Vec<u8> = row.get(1)?;
                if after.query_row([txid, raw], |_| Ok(())).optional()?.is_none() {
                    return Err(BrowserWalletDbError::Protocol(
                        "the rewind would lose a saved transaction".into(),
                    ));
                }
            }
        }
        Ok(updated)
    }

    /// In-memory mutation counter for the native adapter's persistence decision.
    /// This includes all row writes on this connection (even rolled-back writes),
    /// so equality after a successful encrypted checkpoint is conservative.
    /// It is never persisted, compared across connections, or used as scan progress.
    pub fn native_change_count(&self) -> u64 {
        self.connection.total_changes()
    }

    /// Native adapter metadata is included in the authenticated encrypted database snapshot.
    pub fn native_metadata(&self, key: &str) -> Result<Option<String>, BrowserWalletDbError> {
        use rusqlite::OptionalExtension;
        self.connection.execute_batch("CREATE TABLE IF NOT EXISTS zucchini_native_metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL)")?;
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM zucchini_native_metadata WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?)
    }
    pub fn set_native_metadata(
        &mut self,
        key: &str,
        value: &str,
    ) -> Result<(), BrowserWalletDbError> {
        self.connection.execute_batch("CREATE TABLE IF NOT EXISTS zucchini_native_metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL)")?;
        self.connection.execute("INSERT INTO zucchini_native_metadata (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key, value])?;
        Ok(())
    }

    /// Confirms that the current upstream Ironwood schema was installed.
    ///
    /// # Errors
    ///
    /// Returns a database error when schema metadata cannot be queried.
    pub fn is_ironwood_ready(&self) -> Result<bool, BrowserWalletDbError> {
        Ok(
            schema_object_exists(&self.connection, "ironwood_received_notes")?
                && schema_object_exists(&self.connection, "ironwood_tree_shards")?
                && schema_object_exists(&self.connection, "ironwood_received_note_spends")?,
        )
    }

    /// Idempotently imports a full viewing key at the account birthday represented by a
    /// lightwalletd `TreeState` checkpoint.
    ///
    /// The database is deliberately restricted to a single account for the current extension
    /// milestone. A different key or checkpoint is rejected instead of silently changing the
    /// recovery boundary of an existing wallet.
    ///
    /// # Errors
    ///
    /// Returns a protocol or database error if the checkpoint is malformed, belongs to another
    /// network, conflicts with an existing account, or cannot be imported by the upstream store.
    pub fn ensure_account(
        &mut self,
        account_name: &str,
        viewing_key: &UnifiedFullViewingKey,
        checkpoint_message: &[u8],
    ) -> Result<BrowserZcashAccountMetadata, BrowserWalletDbError> {
        let checkpoint = TreeState::decode(checkpoint_message).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("invalid lightwalletd checkpoint: {error}"))
        })?;
        let expected_network = match self.network {
            Network::Mainnet => "main",
            Network::Testnet => "test",
        };
        if checkpoint.network != expected_network {
            return Err(BrowserWalletDbError::Protocol(format!(
                "checkpoint network {} does not match {expected_network}",
                checkpoint.network
            )));
        }
        let checkpoint_height = u32::try_from(checkpoint.height).map_err(|_| {
            BrowserWalletDbError::Protocol(
                "checkpoint height exceeds the supported range".to_owned(),
            )
        })?;
        let birthday = AccountBirthday::from_treestate(checkpoint, None).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("invalid account birthday: {error}"))
        })?;
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let mut database = wallet_database(&mut self.connection, upstream_network);

        if let Some(existing) = database
            .get_account_for_ufvk(viewing_key)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
        {
            let existing_checkpoint = u32::from(existing.birthday_height()).checked_sub(1);
            if existing_checkpoint != Some(checkpoint_height) {
                return Err(BrowserWalletDbError::Protocol(
                    "existing account birthday does not match the requested checkpoint".to_owned(),
                ));
            }
            return Ok(BrowserZcashAccountMetadata {
                checkpoint_height,
                created: false,
            });
        }

        if !database
            .get_account_ids()
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
            .is_empty()
        {
            return Err(BrowserWalletDbError::Protocol(
                "database already contains another Zcash account".to_owned(),
            ));
        }
        database
            .import_account_ufvk(
                account_name,
                viewing_key,
                &birthday,
                AccountPurpose::Spending { derivation: None },
                Some("zucchini-recovery-seed"),
            )
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        Ok(BrowserZcashAccountMetadata {
            checkpoint_height,
            created: true,
        })
    }

    /// Scans one validated compact-block batch through the upstream `SQLite` wallet implementation.
    ///
    /// The supplied checkpoint must describe the block immediately before the first compact block.
    /// The upstream scanner validates chain and note-commitment continuity and atomically writes
    /// notes, nullifiers, witnesses, scan ranges, and block metadata before this method returns.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for a malformed or mismatched checkpoint/batch, or when the
    /// upstream wallet cannot persist the scan.
    pub fn scan_compact_blocks(
        &mut self,
        checkpoint_message: &[u8],
        compact_block_messages: &[Vec<u8>],
    ) -> Result<BrowserZcashScanSummary, BrowserWalletDbError> {
        if compact_block_messages.is_empty() || compact_block_messages.len() > 100 {
            return Err(BrowserWalletDbError::Protocol(
                "compact-block scan batch must contain between 1 and 100 blocks".to_owned(),
            ));
        }
        let checkpoint = TreeState::decode(checkpoint_message).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("invalid lightwalletd checkpoint: {error}"))
        })?;
        let expected_network = match self.network {
            Network::Mainnet => "main",
            Network::Testnet => "test",
        };
        if checkpoint.network != expected_network {
            return Err(BrowserWalletDbError::Protocol(
                "compact-block checkpoint belongs to another network".to_owned(),
            ));
        }
        let prior_state = checkpoint.to_chain_state().map_err(|error| {
            BrowserWalletDbError::Protocol(format!("invalid compact-block checkpoint: {error}"))
        })?;
        let first_height = u32::from(prior_state.block_height())
            .checked_add(1)
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol("compact-block height overflow".to_owned())
            })?;
        let blocks = compact_block_messages
            .iter()
            .map(|message| {
                CompactBlock::decode(message.as_slice()).map_err(|error| {
                    BrowserWalletDbError::Protocol(format!("invalid compact block: {error}"))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let source = BrowserBlockSource::new(blocks, first_height)?;
        let block_count = u32::try_from(compact_block_messages.len()).map_err(|_| {
            BrowserWalletDbError::Protocol("compact-block batch is too large".to_owned())
        })?;
        let final_height = first_height.checked_add(block_count - 1).ok_or_else(|| {
            BrowserWalletDbError::Protocol("compact-block height overflow".to_owned())
        })?;
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let mut database = wallet_database(&mut self.connection, upstream_network);
        database
            .update_chain_tip(zcash_protocol::consensus::BlockHeight::from_u32(
                final_height,
            ))
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        // The upstream `scan_cached_blocks` helper always constructs asynchronous batch trial-
        // decryption runners. On single-threaded `wasm32-unknown-unknown`, a block containing a
        // shielded output then waits forever on the runner's synchronization channel. Its public
        // `scan_block` entry point uses the same consensus and decryption logic without batch
        // runners. Accumulate the resulting `ScannedBlock`s here and persist them atomically
        // through the same upstream `WalletWrite::put_blocks` implementation.
        let scanning_keys = ScanningKeys::from_account_ufvks(
            database
                .get_unified_full_viewing_keys()
                .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?,
        );
        let first_block_height = zcash_protocol::consensus::BlockHeight::from_u32(first_height);
        let mut prior_block_metadata = database
            .block_metadata(first_block_height - 1)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        let mut nullifiers = Nullifiers::unspent(&database)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        let params = *database.params();
        let mut scanned_blocks = Vec::with_capacity(compact_block_messages.len());
        for block in source.blocks {
            let scanned_block = scan_block(
                &params,
                block,
                &scanning_keys,
                &nullifiers,
                prior_block_metadata.as_ref(),
            )
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
            nullifiers.update_with(&scanned_block);
            prior_block_metadata = Some(scanned_block.to_block_metadata());
            scanned_blocks.push(scanned_block);
        }
        database
            .put_blocks(&prior_state, scanned_blocks)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        let summary = database
            .get_wallet_summary(ConfirmationsPolicy::default())
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol(
                    "wallet summary is unavailable after scan".to_owned(),
                )
            })?;
        let balance = summary.account_balances().values().next().ok_or_else(|| {
            BrowserWalletDbError::Protocol("wallet account is missing".to_owned())
        })?;
        Ok(BrowserZcashScanSummary {
            fully_scanned_height: summary.fully_scanned_height().into(),
            transparent_balance_zatoshis: balance.unshielded_balance().total().into_u64(),
            shielded_spendable_balance_zatoshis: balance.spendable_value().into_u64(),
            sapling_balance_zatoshis: balance.sapling_balance().total().into_u64(),
            orchard_balance_zatoshis: balance.orchard_balance().total().into_u64(),
            ironwood_balance_zatoshis: balance.ironwood_balance().total().into_u64(),
        })
    }

    /// Truncates all wallet state above an exact lightwalletd `TreeState` checkpoint.
    ///
    /// This delegates note, witness, transaction, nullifier, scan-range, and commitment-tree
    /// rollback to upstream `WalletWrite::truncate_to_chain_state`. The caller must persist the
    /// mutated database and truncate its compact-block cache to the same height before resuming.
    ///
    /// # Errors
    ///
    /// Returns a protocol or database error when the checkpoint is malformed, belongs to another
    /// network, is above the scanned wallet state, or cannot be used for an exact upstream
    /// truncation.
    pub fn rewind_to_checkpoint(
        &mut self,
        checkpoint_message: &[u8],
    ) -> Result<BrowserZcashRewindResult, BrowserWalletDbError> {
        let checkpoint = TreeState::decode(checkpoint_message).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("invalid lightwalletd checkpoint: {error}"))
        })?;
        let expected_network = match self.network {
            Network::Mainnet => "main",
            Network::Testnet => "test",
        };
        if checkpoint.network != expected_network {
            return Err(BrowserWalletDbError::Protocol(
                "rewind checkpoint belongs to another network".to_owned(),
            ));
        }
        let chain_state = checkpoint.to_chain_state().map_err(|error| {
            BrowserWalletDbError::Protocol(format!("invalid rewind checkpoint: {error}"))
        })?;
        let rewound_height = u32::from(chain_state.block_height());
        let current_height = self
            .wallet_summary()?
            .map(|summary| summary.fully_scanned_height);
        if current_height.is_none_or(|height| rewound_height > height) {
            return Err(BrowserWalletDbError::Protocol(
                "rewind checkpoint is above the scanned wallet state".to_owned(),
            ));
        }
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let mut database = wallet_database(&mut self.connection, upstream_network);
        database
            .truncate_to_chain_state(chain_state)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        Ok(BrowserZcashRewindResult {
            rewound_height,
            summary: self.wallet_summary()?,
        })
    }

    /// Returns the persisted database-derived shielded balances and fully scanned height.
    ///
    /// # Errors
    ///
    /// Returns a database protocol error if the upstream wallet summary cannot be read.
    pub fn wallet_summary(
        &mut self,
    ) -> Result<Option<BrowserZcashScanSummary>, BrowserWalletDbError> {
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let database = wallet_database(&mut self.connection, upstream_network);
        let Some(summary) = database
            .get_wallet_summary(ConfirmationsPolicy::default())
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
        else {
            return Ok(None);
        };
        let balance = summary.account_balances().values().next().ok_or_else(|| {
            BrowserWalletDbError::Protocol("wallet account is missing".to_owned())
        })?;
        Ok(Some(BrowserZcashScanSummary {
            fully_scanned_height: summary.fully_scanned_height().into(),
            transparent_balance_zatoshis: balance.unshielded_balance().total().into_u64(),
            shielded_spendable_balance_zatoshis: balance.spendable_value().into_u64(),
            sapling_balance_zatoshis: balance.sapling_balance().total().into_u64(),
            orchard_balance_zatoshis: balance.orchard_balance().total().into_u64(),
            ironwood_balance_zatoshis: balance.ironwood_balance().total().into_u64(),
        }))
    }

    /// Validates and stores one bounded set of current transparent UTXOs returned by
    /// lightwalletd's `GetAddressUtxosStream` method.
    ///
    /// Each protobuf reply is checked for canonical lengths, nonnegative values, a supported
    /// height and output index, an address matching the output script, and ownership by this
    /// database account. The mutation is not durable until the caller commits a new encrypted
    /// database generation.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for malformed, mismatched, duplicate, or non-wallet outputs, or
    /// when the upstream database rejects an output.
    pub fn import_transparent_utxos(
        &mut self,
        encoded_replies: &[Vec<u8>],
    ) -> Result<Option<BrowserZcashScanSummary>, BrowserWalletDbError> {
        if encoded_replies.len() > 10_000 {
            return Err(BrowserWalletDbError::Protocol(
                "transparent UTXO batch exceeds the supported limit".to_owned(),
            ));
        }
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let account_id = single_account_id(&database)?;
        let chain_height = database
            .chain_height()
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol(
                    "transparent UTXOs require a scanned chain tip".to_owned(),
                )
            })?;
        let known_receivers = database
            .get_transparent_receivers(account_id, true, false)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        let mut seen = BTreeSet::new();
        for encoded in encoded_replies {
            let reply = GetAddressUtxosReply::decode(encoded.as_slice()).map_err(|_| {
                BrowserWalletDbError::Protocol(
                    "transparent UTXO response is not valid protobuf".to_owned(),
                )
            })?;
            if reply.pq.is_some() {
                return Err(BrowserWalletDbError::Protocol(
                    "legacy transparent discovery cannot import a post-quantum output".to_owned(),
                ));
            }
            let txid: [u8; 32] = reply.txid.try_into().map_err(|_| {
                BrowserWalletDbError::Protocol(
                    "transparent UTXO transaction ID must contain 32 bytes".to_owned(),
                )
            })?;
            let output_index = u32::try_from(reply.index).map_err(|_| {
                BrowserWalletDbError::Protocol(
                    "transparent UTXO output index must be nonnegative".to_owned(),
                )
            })?;
            let value = Zatoshis::from_nonnegative_i64(reply.value_zat).map_err(|_| {
                BrowserWalletDbError::Protocol(
                    "transparent UTXO value is outside the Zcash range".to_owned(),
                )
            })?;
            if value == Zatoshis::ZERO {
                return Err(BrowserWalletDbError::Protocol(
                    "transparent UTXO value must be greater than zero".to_owned(),
                ));
            }
            let mined_height = u32::try_from(reply.height).map_err(|_| {
                BrowserWalletDbError::Protocol(
                    "transparent UTXO height exceeds the supported range".to_owned(),
                )
            })?;
            if mined_height > u32::from(chain_height) {
                return Err(BrowserWalletDbError::Protocol(
                    "transparent UTXO height is above the scanned wallet tip".to_owned(),
                ));
            }
            let txout = TxOut::new(value, Script(script::Code(reply.script)));
            let output = WalletTransparentOutput::from_parts(
                OutPoint::new(txid, output_index),
                txout,
                Some(mined_height.into()),
                Some(account_id),
                None,
                None,
            )
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol(
                    "transparent UTXO script is not a supported transparent output".to_owned(),
                )
            })?;
            if output.recipient_address().encode(&upstream_network) != reply.address
                || (!known_receivers.contains_key(output.recipient_address())
                    && !database.get_transparent_address_metadata(account_id, output.recipient_address())
                        .map_err(|e| BrowserWalletDbError::Protocol(e.to_string()))?
                        .is_some_and(|meta| meta.scope() == Some(transparent::keys::TransparentKeyScope::EPHEMERAL)))
            {
                return Err(BrowserWalletDbError::Protocol(
                    "transparent UTXO does not belong to this wallet address".to_owned(),
                ));
            }
            if !seen.insert((txid, output_index)) {
                return Err(BrowserWalletDbError::Protocol(
                    "transparent UTXO batch contains a duplicate outpoint".to_owned(),
                ));
            }
            database
                .put_received_transparent_utxo(&output)
                .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        }
        self.wallet_summary()
    }

    /// Proposes shielding all currently spendable outputs at one wallet-owned transparent
    /// address into the current Ironwood pool. Input selection and ZIP-317 fee calculation are
    /// delegated to the upstream wallet implementation.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for an invalid or non-wallet address, an unsynchronized wallet,
    /// insufficient transparent funds, or an upstream proposal failure.
    pub fn propose_shielding(
        &mut self,
        from_address: &str,
    ) -> Result<BrowserZcashShieldingProposal, BrowserWalletDbError> {
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let from_address =
            TransparentAddress::decode(&upstream_network, from_address).map_err(|_| {
                BrowserWalletDbError::Protocol(
                    "shielding source is invalid or belongs to another network".to_owned(),
                )
            })?;
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let account_id = single_account_id(&database)?;
        let mut known_receivers = database
            .get_transparent_receivers(account_id, true, false)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        known_receivers.extend(database.get_ephemeral_transparent_receivers(account_id, u32::MAX, false)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?);
        if !known_receivers.contains_key(&from_address) {
            return Err(BrowserWalletDbError::Protocol(
                "shielding source does not belong to this wallet account".to_owned(),
            ));
        }
        let input_selector = GreedyInputSelector::new();
        let change_strategy = SingleOutputChangeStrategy::new(
            StandardFeeRule::Zip317,
            None,
            ShieldedPool::Ironwood,
            DustOutputPolicy::default(),
        );
        let proposal = propose_shielding::<_, _, _, _, Infallible>(
            &mut database,
            &upstream_network,
            &input_selector,
            &change_strategy,
            Zatoshis::const_from_u64(1),
            &[from_address],
            account_id,
            ConfirmationsPolicy::default(),
            CoinbaseFilter::AllTransparentOutputs,
            None,
        )
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        if proposal.steps().len() != 1 {
            return Err(BrowserWalletDbError::Protocol(
                "shielding unexpectedly requires multiple transactions".to_owned(),
            ));
        }
        let step = proposal.steps().first();
        let proposed_change = step.balance().proposed_change();
        if proposed_change.is_empty()
            || proposed_change
                .iter()
                .any(|change| change.output_pool() != PoolType::IRONWOOD)
        {
            return Err(BrowserWalletDbError::Protocol(
                "shielding proposal does not route all value to Ironwood".to_owned(),
            ));
        }
        let amount_zatoshis = proposed_change.iter().try_fold(0u64, |total, change| {
            total.checked_add(change.value().into_u64()).ok_or_else(|| {
                BrowserWalletDbError::Protocol("shielding amount overflow".to_owned())
            })
        })?;
        let estimated_size_bytes = None; // Zakura rc5 does not expose the upstream size estimator.
        let review = BrowserZcashShieldingReview {
            from_address: from_address.encode(&upstream_network),
            amount_zatoshis,
            fee_zatoshis: step.balance().fee_required().into_u64(),
            target_height: proposal.min_target_height().into(),
            estimated_size_bytes,
            destination_pool: "ironwood".to_owned(),
        };
        Ok(BrowserZcashShieldingProposal { proposal, review })
    }

    #[must_use]
    pub fn shielding_review(
        proposal: &BrowserZcashShieldingProposal,
    ) -> &BrowserZcashShieldingReview {
        &proposal.review
    }

    /// Builds an exact shielding proposal into a PCZT for vault-internal authorization.
    ///
    /// # Errors
    ///
    /// Returns a protocol error when PCZT construction fails.
    pub fn create_shielding_pczt(
        &mut self,
        proposal: &BrowserZcashShieldingProposal,
    ) -> Result<pczt::Pczt, BrowserWalletDbError> {
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let account_id = single_account_id(&database)?;
        let pczt = create_pczt_from_proposal::<_, _, Infallible, _, Infallible, _>(
            &mut database,
            &upstream_network,
            account_id,
            OvkPolicy::Sender,
            &proposal.proposal,
            None,
            BundlePadding::DEFAULT,
        )
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        validate_shielded_action_limits(&pczt)?;
        Ok(pczt)
    }

    /// Returns newest-first transaction history from upstream's public `v_transactions` view.
    ///
    /// The current browser wallet is restricted to one account, so every returned row is already
    /// account-scoped. Unmined transactions precede mined transactions; mined rows are ordered by
    /// height and transaction index. The view remains the source of truth across rewinds.
    ///
    /// # Errors
    ///
    /// Returns a protocol or database error for an invalid limit, malformed upstream row, or
    /// failed history query.
    pub fn transaction_history(
        &self,
        limit: u32,
    ) -> Result<Vec<BrowserZcashTransactionSummary>, BrowserWalletDbError> {
        if !(1..=100).contains(&limit) {
            return Err(BrowserWalletDbError::Protocol(
                "transaction history limit must be between 1 and 100".to_owned(),
            ));
        }
        let mut statement = self.connection.prepare_cached(
            "SELECT txid,
                    expiry_height,
                    mined_height,
                    account_balance_delta,
                    total_spent,
                    total_received,
                    fee_paid,
                    spent_note_count,
                    sent_note_count,
                    received_note_count,
                    memo_count,
                    has_change,
                    expired_unmined,
                    is_shielding,
                    pool_crossing_value
             FROM v_transactions
             ORDER BY mined_height IS NULL DESC, mined_height DESC, tx_index DESC, txid
             LIMIT ?1",
        )?;
        let rows = statement.query_map([limit], transaction_summary_from_row)?;
        let mut summaries = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for summary in &mut summaries {
            summary.received_memos = received_text_memos(&self.connection, &summary.txid)?;
        }
        Ok(summaries)
    }

    /// Unbounded SQL predicate for cache-reset safety; never relies on a history page.
    pub fn native_has_unresolved_transactions(&self) -> Result<bool, BrowserWalletDbError> {
        Ok(self.connection.query_row("SELECT EXISTS(SELECT 1 FROM v_transactions WHERE mined_height IS NULL AND COALESCE(expired_unmined,0)=0)",[],|row|row.get(0))?)
    }

    /// Returns an exact wallet-owned transaction, even outside the recent history page.
    pub fn native_transaction_detail(&self, txid: &str) -> Result<Option<BrowserZcashTransactionSummary>, BrowserWalletDbError> {
        use rusqlite::OptionalExtension;
        let id=TxId::from_hex(txid).ok_or_else(||BrowserWalletDbError::Protocol("invalid transaction ID".into()))?;
        let mut statement = self.connection.prepare_cached(
            "SELECT txid,
                    expiry_height,
                    mined_height,
                    account_balance_delta,
                    total_spent,
                    total_received,
                    fee_paid,
                    spent_note_count,
                    sent_note_count,
                    received_note_count,
                    memo_count,
                    has_change,
                    expired_unmined,
                    is_shielding,
                    pool_crossing_value
             FROM v_transactions
             WHERE txid = ?1",
        )?;
        let mut result=statement.query_row([id.as_ref().as_slice()],transaction_summary_from_row).optional()?;
        if let Some(value)=result.as_mut(){value.received_memos=received_text_memos(&self.connection,txid)?;}
        Ok(result)
    }

    /// Returns a bounded set of full transactions that upstream wallet state needs to enhance.
    ///
    /// Compact blocks reveal wallet-owned notes but omit their encrypted memo payloads. These
    /// request IDs are intended for lightwalletd `GetTransaction` retrieval followed by
    /// [`Self::enhance_transaction`].
    ///
    /// # Errors
    ///
    /// Returns a protocol or database error for an invalid limit or retrieval-queue failure.
    pub fn transaction_enhancement_requests(
        &self,
        limit: u32,
    ) -> Result<Vec<String>, BrowserWalletDbError> {
        if !(1..=100).contains(&limit) {
            return Err(BrowserWalletDbError::Protocol(
                "transaction enhancement limit must be between 1 and 100".to_owned(),
            ));
        }
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let database = wallet_database(&self.connection, upstream_network)
        .with_enhancement_mode(EnhancementMode::Standard);
        let mut result = Vec::new();
        for request in database
            .transaction_enhancement_work()
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
        {
            if let TransactionEnhancementWork::Public(request) = request {
                result.push(request.txid().to_string());
                if result.len() == usize::try_from(limit).unwrap_or(usize::MAX) {
                    break;
                }
            }
        }
        Ok(result)
    }

    /// Decrypts and stores one request-bound full transaction retrieved from lightwalletd.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for invalid size, height, encoding, identity, or wallet storage.
    pub fn enhance_transaction(
        &mut self,
        expected_txid: &str,
        mined_height: u32,
        raw_transaction: &[u8],
    ) -> Result<(), BrowserWalletDbError> {
        const MAX_RAW_TRANSACTION_BYTES: usize = 2 * 1_048_576;
        if raw_transaction.is_empty() || raw_transaction.len() > MAX_RAW_TRANSACTION_BYTES {
            return Err(BrowserWalletDbError::Protocol(
                "full transaction length is invalid".to_owned(),
            ));
        }
        let expected_txid = TxId::from_hex(expected_txid).ok_or_else(|| {
            BrowserWalletDbError::Protocol("transaction ID is invalid".to_owned())
        })?;
        let upstream_network = zcash_network(self.network);
        let mined_height = BlockHeight::from_u32(mined_height);
        let transaction = parse_mined_transaction(upstream_network, mined_height, raw_transaction)?;
        if transaction.txid() != expected_txid {
            return Err(BrowserWalletDbError::Protocol(
                "full transaction does not match the requested transaction ID".to_owned(),
            ));
        }
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let chain_height = database
            .chain_height()
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol(
                    "full transaction requires a scanned chain tip".to_owned(),
                )
            })?;
        if mined_height > chain_height {
            return Err(BrowserWalletDbError::Protocol(
                "full transaction height is above the scanned wallet tip".to_owned(),
            ));
        }
        decrypt_and_store_transaction(
            &upstream_network,
            &mut database,
            &transaction,
            Some(mined_height),
        )
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))
    }

    /// Parses and stores a bounded batch of mined full transactions returned for the wallet's
    /// transparent receiver. Transaction IDs are derived by the consensus parser rather than
    /// reconstructed in JavaScript. The caller must persist the mutated database generation.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for an oversized, duplicate, malformed, trailing, future, or
    /// database-rejected transaction batch.
    pub fn import_transparent_transactions(
        &mut self,
        transactions: &[(u32, Vec<u8>)],
    ) -> Result<Option<BrowserZcashScanSummary>, BrowserWalletDbError> {
        const MAX_TRANSPARENT_TRANSACTIONS: usize = 10_000;
        const MAX_TOTAL_TRANSACTION_BYTES: usize = 64 * 1024 * 1024;
        if transactions.len() > MAX_TRANSPARENT_TRANSACTIONS {
            return Err(BrowserWalletDbError::Protocol(
                "transparent transaction batch exceeds the supported limit".to_owned(),
            ));
        }
        let upstream_network = zcash_network(self.network);
        let chain_height = {
            let database = wallet_database(&self.connection, upstream_network);
            database
                .chain_height()
                .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
                .ok_or_else(|| {
                    BrowserWalletDbError::Protocol(
                        "transparent transactions require a scanned chain tip".to_owned(),
                    )
                })?
        };

        let mut total_bytes = 0usize;
        let mut seen = BTreeSet::new();
        let mut parsed = Vec::with_capacity(transactions.len());
        for (height, raw_transaction) in transactions {
            total_bytes = total_bytes
                .checked_add(raw_transaction.len())
                .filter(|total| *total <= MAX_TOTAL_TRANSACTION_BYTES)
                .ok_or_else(|| {
                    BrowserWalletDbError::Protocol(
                        "transparent transaction batch is too large".to_owned(),
                    )
                })?;
            let mined_height = BlockHeight::from_u32(*height);
            if mined_height > chain_height {
                return Err(BrowserWalletDbError::Protocol(
                    "transparent transaction height is above the scanned wallet tip".to_owned(),
                ));
            }
            let transaction =
                parse_mined_transaction(upstream_network, mined_height, raw_transaction)?;
            if !seen.insert(transaction.txid()) {
                return Err(BrowserWalletDbError::Protocol(
                    "transparent transaction batch contains a duplicate".to_owned(),
                ));
            }
            parsed.push((mined_height, transaction));
        }

        {
            let mut database = wallet_database(&mut self.connection, upstream_network);
            for (mined_height, transaction) in parsed {
                decrypt_and_store_transaction(
                    &upstream_network,
                    &mut database,
                    &transaction,
                    Some(mined_height),
                )
                .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
            }
        }
        self.wallet_summary()
    }

    /// Parses one address or single-payment ZIP-321 URI and proposes a standard ZIP-317 transfer
    /// from the durable wallet state. The returned proposal is the exact object that must later be
    /// approved; callers must not reconstruct it from the public review fields.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for malformed, cross-network, ambiguous, unsupported multi-payment,
    /// invalid memo, insufficient-funds, or proposal errors.
    pub fn propose_transfer(
        &mut self,
        recipient_or_uri: &str,
        amount_zatoshis: Option<u64>,
        memo_utf8: Option<&[u8]>,
    ) -> Result<BrowserZcashTransferProposal, BrowserWalletDbError> {
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let (address, amount, memo, memo_text) = parse_transfer_request(
            upstream_network,
            recipient_or_uri,
            amount_zatoshis,
            memo_utf8,
        )?;
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let account_id = single_account_id(&database)?;
        let proposal = propose_standard_transfer_to_address::<
            _,
            _,
            zcash_client_sqlite::wallet::commitment_tree::Error,
        >(
            &mut database,
            &upstream_network,
            StandardFeeRule::Zip317,
            account_id,
            ConfirmationsPolicy::default(),
            &address,
            amount,
            memo,
            None,
            ShieldedPool::Ironwood,
            None,
            None,
        )
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        if proposal.steps().len() != 1 {
            return Err(BrowserWalletDbError::Protocol(
                "standard transfer unexpectedly requires multiple transactions".to_owned(),
            ));
        }
        let review = transfer_review_from_proposal(
            &proposal,
            address.encode(&upstream_network),
            amount,
            memo_text,
            false,
        )?;
        Ok(BrowserZcashTransferProposal { proposal, review })
    }

    /// Proposes sending the maximum currently spendable shielded value to one direct address.
    /// The upstream selector computes the amount after choosing inputs and applying the ZIP-317
    /// fee, so callers never estimate `balance - fee` themselves.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for a ZIP-321 request, invalid recipient or memo, unsynchronized
    /// wallet, insufficient spendable shielded funds, or an upstream proposal failure.
    pub fn propose_max_transfer(
        &mut self,
        recipient: &str,
        memo_utf8: Option<&[u8]>,
    ) -> Result<BrowserZcashTransferProposal, BrowserWalletDbError> {
        if recipient.starts_with("zcash:") {
            return Err(BrowserWalletDbError::Protocol(
                "send-max requires a direct address, not a ZIP-321 request".to_owned(),
            ));
        }
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let address = Address::decode(&upstream_network, recipient).ok_or_else(|| {
            BrowserWalletDbError::Protocol(
                "recipient address is invalid, unsupported, or belongs to another network"
                    .to_owned(),
            )
        })?;
        let memo = memo_utf8
            .filter(|bytes| !bytes.is_empty())
            .map(MemoBytes::from_bytes)
            .transpose()
            .map_err(|_| {
                BrowserWalletDbError::Protocol(
                    "memo must be valid UTF-8 and at most 512 bytes".to_owned(),
                )
            })?;
        let memo_text = memo.as_ref().map(memo_text).transpose()?;
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let account_id = single_account_id(&database)?;
        let proposal = propose_send_max_transfer::<_, _, _, Infallible>(
            &mut database,
            &upstream_network,
            account_id,
            &[
                ShieldedPool::Sapling,
                ShieldedPool::Orchard,
                ShieldedPool::Ironwood,
            ],
            &StandardFeeRule::Zip317,
            address.to_zcash_address(&upstream_network),
            memo,
            MaxSpendMode::MaxSpendable,
            ConfirmationsPolicy::default(),
            &LockedInputPolicy::Exclude,
            None,
        )
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        if proposal.steps().len() != 1 {
            return Err(BrowserWalletDbError::Protocol(
                "send-max unexpectedly requires multiple transactions".to_owned(),
            ));
        }
        let step = proposal.steps().first();
        let amount = step
            .transaction_request()
            .payments()
            .get(&0)
            .and_then(zip321::Payment::amount)
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol("send-max proposal has no payment amount".to_owned())
            })?;
        let review = transfer_review_from_proposal(
            &proposal,
            address.encode(&upstream_network),
            amount,
            memo_text,
            true,
        )?;
        Ok(BrowserZcashTransferProposal { proposal, review })
    }

    /// Proposes moving all currently spendable value from one legacy shielded pool to the
    /// wallet's own Unified Address. After Ironwood activation the Orchard receiver in that
    /// address is delivered through the Ironwood bundle, so this is an explicit pool migration.
    ///
    /// The source restriction is applied to upstream note selection. Callers must not emulate a
    /// pool choice by changing only the review fields.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for an unsupported source, invalid recipient, insufficient
    /// spendable value, a non-Ironwood destination, or an upstream proposal failure.
    pub fn propose_pool_migration(
        &mut self,
        recipient: &str,
        source_pool: ShieldedPool,
    ) -> Result<BrowserZcashTransferProposal, BrowserWalletDbError> {
        if source_pool == ShieldedPool::Ironwood {
            return Err(BrowserWalletDbError::Protocol(
                "Ironwood is already the current shielded pool".to_owned(),
            ));
        }
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let address = Address::decode(&upstream_network, recipient).ok_or_else(|| {
            BrowserWalletDbError::Protocol(
                "migration recipient is invalid, unsupported, or belongs to another network"
                    .to_owned(),
            )
        })?;
        if !matches!(address, Address::Unified(_)) {
            return Err(BrowserWalletDbError::Protocol(
                "migration recipient must be the wallet Unified Address".to_owned(),
            ));
        }
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let account_id = single_account_id(&database)?;
        let proposal = propose_send_max_transfer::<_, _, _, Infallible>(
            &mut database,
            &upstream_network,
            account_id,
            &[source_pool],
            &StandardFeeRule::Zip317,
            address.to_zcash_address(&upstream_network),
            None,
            MaxSpendMode::MaxSpendable,
            ConfirmationsPolicy::default(),
            &LockedInputPolicy::Exclude,
            None,
        )
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        if proposal.steps().len() != 1 {
            return Err(BrowserWalletDbError::Protocol(
                "pool migration unexpectedly requires multiple transactions".to_owned(),
            ));
        }
        let step = proposal.steps().first();
        let amount = step
            .transaction_request()
            .payments()
            .get(&0)
            .and_then(zip321::Payment::amount)
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol("pool migration has no payment amount".to_owned())
            })?;
        let review = transfer_review_from_proposal(
            &proposal,
            address.encode(&upstream_network),
            amount,
            None,
            true,
        )?;
        let expected_source = pool_name(PoolType::Shielded(source_pool));
        if review.source_pools != [expected_source] || review.destination_pool != "ironwood" {
            return Err(BrowserWalletDbError::Protocol(
                "upstream did not construct the requested pool-to-Ironwood migration".to_owned(),
            ));
        }
        Ok(BrowserZcashTransferProposal { proposal, review })
    }

    #[must_use]
    pub fn transfer_review(proposal: &BrowserZcashTransferProposal) -> &BrowserZcashTransferReview {
        &proposal.review
    }

    /// Builds the exact proposal into a PCZT for vault-internal authorization.
    ///
    /// # Errors
    ///
    /// Returns a protocol error when PCZT construction fails.
    pub fn create_transfer_pczt(
        &mut self,
        proposal: &BrowserZcashTransferProposal,
    ) -> Result<pczt::Pczt, BrowserWalletDbError> {
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let account_id = single_account_id(&database)?;
        let pczt = create_pczt_from_proposal::<_, _, Infallible, _, Infallible, _>(
            &mut database,
            &upstream_network,
            account_id,
            OvkPolicy::Sender,
            &proposal.proposal,
            None,
            BundlePadding::DEFAULT,
        )
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        validate_shielded_action_limits(&pczt)?;
        Ok(pczt)
    }

    /// Proves an authorized PCZT with bundled, checksum-verified Sapling parameters and the
    /// branch-correct Orchard/Ironwood proving key.
    ///
    /// # Errors
    ///
    /// Returns a protocol error when shielded proving fails.
    pub fn prove_transfer(
        pczt: pczt::Pczt,
    ) -> Result<BrowserProvenZcashTransfer, BrowserWalletDbError> {
        let branch_id = BranchId::try_from(*pczt.global().consensus_branch_id()).map_err(|_| {
            BrowserWalletDbError::Protocol(
                "transfer PCZT contains an unsupported consensus branch".to_owned(),
            )
        })?;
        validate_shielded_action_limits(&pczt)?;
        let mut prover = pczt::roles::prover::Prover::new(pczt);
        let sapling_prover = if prover.requires_sapling_proofs() {
            let prover_parameters = LocalTxProver::bundled();
            prover = prover
                .create_sapling_proofs(&prover_parameters, &prover_parameters)
                .map_err(|error| {
                    BrowserWalletDbError::Protocol(format!("Sapling proving failed: {error:?}"))
                })?;
            Some(prover_parameters)
        } else {
            None
        };
        if prover.requires_orchard_proof() {
            let version = bundle_version_for_branch(branch_id, orchard::ValuePool::Orchard)
                .ok_or_else(|| {
                    BrowserWalletDbError::Protocol(
                        "consensus branch does not support an Orchard bundle".to_owned(),
                    )
                })?;
            prover = prover
                .create_orchard_proof(cached_orchard_proving_key(version.circuit_version()).map_err(|e| BrowserWalletDbError::Protocol(e.to_string()))?)
                .map_err(|error| {
                    BrowserWalletDbError::Protocol(format!("Orchard proving failed: {error:?}"))
                })?;
        }
        if prover.requires_ironwood_proof() {
            let version = bundle_version_for_branch(branch_id, orchard::ValuePool::Ironwood)
                .ok_or_else(|| {
                    BrowserWalletDbError::Protocol(
                        "consensus branch does not support an Ironwood bundle".to_owned(),
                    )
                })?;
            prover = prover
                .create_ironwood_proof(cached_orchard_proving_key(version.circuit_version()).map_err(|e| BrowserWalletDbError::Protocol(e.to_string()))?)
                .map_err(|error| {
                    BrowserWalletDbError::Protocol(format!("Ironwood proving failed: {error:?}"))
                })?;
        }
        Ok(BrowserProvenZcashTransfer {
            pczt: prover.finish(),
            sapling_verifying_keys: sapling_prover.map(|prover| prover.verifying_keys()),
        })
    }

    /// Parses and proves an authorized PCZT, returning the canonical serialized proved PCZT.
    ///
    /// This boundary allows browser clients to move expensive proof construction to a dedicated
    /// worker without moving the recovery seed or wallet database out of their trusted owner.
    ///
    /// # Errors
    ///
    /// Returns a protocol or proving error when the PCZT is malformed, incomplete, or cannot be
    /// proved for its consensus branch.
    pub fn prove_serialized_transfer(
        authorized_pczt: &[u8],
    ) -> Result<Vec<u8>, BrowserWalletDbError> {
        let pczt = pczt::parse(authorized_pczt).map_err(|error| {
            BrowserWalletDbError::Protocol(format!(
                "authorized PCZT could not be parsed: {error:?}"
            ))
        })?;
        Self::prove_transfer(pczt)?
            .pczt
            .serialize()
            .map_err(|error| {
                BrowserWalletDbError::Protocol(format!(
                    "proved PCZT could not be serialized: {error:?}"
                ))
            })
    }

    /// Parses a proved PCZT returned by a dedicated prover and stores its extracted transaction.
    ///
    /// # Errors
    ///
    /// Returns a protocol, extraction, verification, or database error when the PCZT is malformed,
    /// incompletely authorized/proved, or cannot be committed atomically.
    pub fn store_serialized_proven_transfer(
        &mut self,
        proven_pczt: &[u8],
    ) -> Result<BrowserZcashAuthorizedTransaction, BrowserWalletDbError> {
        let pczt = pczt::parse(proven_pczt).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("proved PCZT could not be parsed: {error:?}"))
        })?;
        let sapling_verifying_keys =
            if pczt.sapling().spends().is_empty() && pczt.sapling().outputs().is_empty() {
                None
            } else {
                Some(LocalTxProver::bundled().verifying_keys())
            };
        self.store_authorized_transfer(BrowserProvenZcashTransfer {
            pczt,
            sapling_verifying_keys,
        })
    }

    /// Extracts a fully proven and signed PCZT, records it in the upstream wallet database, and
    /// returns the canonical transaction bytes for lightwalletd submission.
    ///
    /// # Errors
    ///
    /// Returns a protocol error if authorization is incomplete, extraction/storage fails, or the
    /// stored transaction cannot be encoded.
    pub fn store_authorized_transfer(
        &mut self,
        proven: BrowserProvenZcashTransfer,
    ) -> Result<BrowserZcashAuthorizedTransaction, BrowserWalletDbError> {
        validate_shielded_action_limits(&proven.pczt)?;
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let mut database = wallet_database(&mut self.connection, upstream_network);
        let sapling_verifying_keys = proven
            .sapling_verifying_keys
            .as_ref()
            .map(|(spend, output)| (spend, output));
        let txid = extract_and_store_transaction_from_pczt::<_, Infallible>(
            &mut database,
            &upstream_network,
            proven.pczt,
            sapling_verifying_keys,
            None,
        )
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
        let transaction = database
            .get_transaction(txid)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol(
                    "stored transaction could not be reloaded".to_owned(),
                )
            })?;
        let mut raw_transaction = Vec::new();
        transaction.write(&mut raw_transaction).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("transaction encoding failed: {error}"))
        })?;
        Ok(BrowserZcashAuthorizedTransaction {
            txid: txid.to_string(),
            raw_transaction,
        })
    }

    /// Returns canonical bytes for a transaction already stored in the upstream wallet database.
    /// This enables an idempotent submission retry without persisting a second plaintext copy.
    ///
    /// # Errors
    ///
    /// Returns a protocol error for an invalid or unknown transaction ID or encoding failure.
    pub fn transaction_bytes(&self, txid: &str) -> Result<Vec<u8>, BrowserWalletDbError> {
        let txid = TxId::from_hex(txid).ok_or_else(|| {
            BrowserWalletDbError::Protocol("transaction ID is invalid".to_owned())
        })?;
        let upstream_network = match self.network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        let database = wallet_database(&self.connection, upstream_network);
        let transaction = database
            .get_transaction(txid)
            .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?
            .ok_or_else(|| {
                BrowserWalletDbError::Protocol("transaction was not found".to_owned())
            })?;
        let mut bytes = Vec::new();
        transaction.write(&mut bytes).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("transaction encoding failed: {error}"))
        })?;
        Ok(bytes)
    }

    fn initialize(connection: Connection, network: Network) -> Result<Self, BrowserWalletDbError> {
        // Native SQLite may spill temporary sort/DDL tables to disk by default. The
        // browser build could not do so; explicitly preserve that privacy property.
        connection.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA secure_delete=ON;")?;
        array::load_module(&connection)?;
        let upstream_network = match network {
            Network::Mainnet => ZcashNetwork::MainNetwork,
            Network::Testnet => ZcashNetwork::TestNetwork,
        };
        if schema_object_exists(&connection, "orchard_ironwood_migrations")?
            && connection.query_row("SELECT EXISTS(SELECT 1 FROM orchard_ironwood_migrations)", [], |row| row.get::<_, bool>(0))?
        {
            return Err(BrowserWalletDbError::Protocol(
                "This snapshot contains a legacy ZIP 318 migration. Retain the original wallet and resolve its migration before upgrading.".to_owned(),
            ));
        }
        let mut connection = connection;
        {
            let mut database = wallet_database(&mut connection, upstream_network);
            init_wallet_db(&mut database, None)
                .map_err(|error| BrowserWalletDbError::Migration(error.to_string()))?;
        }

        Ok(Self {
            connection,
            network,
        })
    }
}

fn single_account_id<C>(
    database: &WalletDb<C, ZcashNetwork, BrowserClock, ThreadRng>,
) -> Result<zcash_client_sqlite::AccountUuid, BrowserWalletDbError>
where
    C: std::borrow::Borrow<Connection>,
{
    let account_ids = database
        .get_account_ids()
        .map_err(|error| BrowserWalletDbError::Protocol(error.to_string()))?;
    match account_ids.as_slice() {
        [account_id] => Ok(*account_id),
        [] => Err(BrowserWalletDbError::Protocol(
            "wallet account is not initialized".to_owned(),
        )),
        _ => Err(BrowserWalletDbError::Protocol(
            "browser wallet contains more than one account".to_owned(),
        )),
    }
}

/// The product's existing public transparent discovery and memo lookups are opt-in
/// at the RPC boundary. The sqlite policy must also be set on offline balance and
/// shielding handles. Upstream always retains a stricter previously saved policy.
fn wallet_database<C: std::borrow::Borrow<Connection>>(
    connection: C,
    network: ZcashNetwork,
) -> WalletDb<C, ZcashNetwork, BrowserClock, ThreadRng> {
    WalletDb::from_connection(connection, network, BrowserClock, native_rng())
        .with_transparent_ledger_mode(TransparentLedgerMode::Public)
}

const fn zcash_network(network: Network) -> ZcashNetwork {
    match network {
        Network::Mainnet => ZcashNetwork::MainNetwork,
        Network::Testnet => ZcashNetwork::TestNetwork,
    }
}

fn parse_mined_transaction(
    network: ZcashNetwork,
    mined_height: BlockHeight,
    raw_transaction: &[u8],
) -> Result<Transaction, BrowserWalletDbError> {
    const MAX_RAW_TRANSACTION_BYTES: usize = 2 * 1024 * 1024;
    if raw_transaction.is_empty() || raw_transaction.len() > MAX_RAW_TRANSACTION_BYTES {
        return Err(BrowserWalletDbError::Protocol(
            "full transaction is empty or exceeds the supported size".to_owned(),
        ));
    }
    let mut cursor = Cursor::new(raw_transaction);
    let transaction = Transaction::read(&mut cursor, BranchId::for_height(&network, mined_height))
        .map_err(|error| {
            BrowserWalletDbError::Protocol(format!("full transaction encoding is invalid: {error}"))
        })?;
    if cursor.position() != u64::try_from(raw_transaction.len()).unwrap_or(u64::MAX) {
        return Err(BrowserWalletDbError::Protocol(
            "full transaction has trailing bytes".to_owned(),
        ));
    }
    Ok(transaction)
}

fn transfer_review_from_proposal(
    proposal: &Proposal<StandardFeeRule, ReceivedNoteId>,
    recipient: String,
    amount: Zatoshis,
    memo: Option<String>,
    send_max: bool,
) -> Result<BrowserZcashTransferReview, BrowserWalletDbError> {
    let step = proposal.steps().first();
    let destination_pool = step.payment_pools().get(&0).ok_or_else(|| {
        BrowserWalletDbError::Protocol("transfer proposal has no destination pool".to_owned())
    })?;
    let source_pools = [
        PoolType::SAPLING,
        PoolType::ORCHARD,
        PoolType::IRONWOOD,
        PoolType::TRANSPARENT,
    ]
    .into_iter()
    .filter(|pool| proposal.input_count_in_pool(*pool) > 0)
    .map(pool_name)
    .collect();
    let change_pools = step
        .balance()
        .proposed_change()
        .iter()
        .map(|change| pool_name(change.output_pool()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let estimated_size_bytes = None; // Zakura rc5 does not expose the upstream size estimator.
    Ok(BrowserZcashTransferReview {
        first_fee_zatoshis: None,
        second_fee_zatoshis: None,
        recipient,
        amount_zatoshis: amount.into_u64(),
        memo,
        fee_zatoshis: step.balance().fee_required().into_u64(),
        target_height: proposal.min_target_height().into(),
        estimated_size_bytes,
        source_pools,
        destination_pool: pool_name(*destination_pool),
        change_pools,
        send_max,
    })
}

fn parse_transfer_request(
    network: ZcashNetwork,
    recipient_or_uri: &str,
    fallback_amount_zatoshis: Option<u64>,
    fallback_memo_utf8: Option<&[u8]>,
) -> Result<(Address, Zatoshis, Option<MemoBytes>, Option<String>), BrowserWalletDbError> {
    if recipient_or_uri.starts_with("zcash:") {
        let request = TransactionRequest::from_uri(recipient_or_uri).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("invalid ZIP-321 payment request: {error}"))
        })?;
        if request.payments().len() != 1 {
            return Err(BrowserWalletDbError::Protocol(
                "only single-payment ZIP-321 requests are supported".to_owned(),
            ));
        }
        let payment = request.payments().values().next().ok_or_else(|| {
            BrowserWalletDbError::Protocol("ZIP-321 payment request is empty".to_owned())
        })?;
        if fallback_amount_zatoshis.is_some() || fallback_memo_utf8.is_some() {
            return Err(BrowserWalletDbError::Protocol(
                "ZIP-321 amount and memo cannot be overridden".to_owned(),
            ));
        }
        if !payment.other_params().is_empty() {
            return Err(BrowserWalletDbError::Protocol(
                "ZIP-321 request contains unsupported parameters".to_owned(),
            ));
        }
        let address =
            Address::try_from_zcash_address(&network, payment.recipient_address().clone())
                .map_err(|_| {
                    BrowserWalletDbError::Protocol(
                        "ZIP-321 recipient belongs to another network or is unsupported".to_owned(),
                    )
                })?;
        let amount = payment.amount().ok_or_else(|| {
            BrowserWalletDbError::Protocol("ZIP-321 request does not specify an amount".to_owned())
        })?;
        if amount == Zatoshis::ZERO {
            return Err(BrowserWalletDbError::Protocol(
                "transfer amount must be greater than zero".to_owned(),
            ));
        }
        let memo = payment.memo().cloned();
        let memo_text = memo.as_ref().map(memo_text).transpose()?;
        Ok((address, amount, memo, memo_text))
    } else {
        let address = Address::decode(&network, recipient_or_uri).ok_or_else(|| {
            BrowserWalletDbError::Protocol(
                "recipient address is invalid, unsupported, or belongs to another network"
                    .to_owned(),
            )
        })?;
        let amount = Zatoshis::from_u64(fallback_amount_zatoshis.ok_or_else(|| {
            BrowserWalletDbError::Protocol("transfer amount is required".to_owned())
        })?)
        .map_err(|_| {
            BrowserWalletDbError::Protocol("transfer amount exceeds the Zcash range".to_owned())
        })?;
        if amount == Zatoshis::ZERO {
            return Err(BrowserWalletDbError::Protocol(
                "transfer amount must be greater than zero".to_owned(),
            ));
        }
        let memo = fallback_memo_utf8
            .filter(|bytes| !bytes.is_empty())
            .map(MemoBytes::from_bytes)
            .transpose()
            .map_err(|_| {
                BrowserWalletDbError::Protocol(
                    "memo must be valid UTF-8 and at most 512 bytes".to_owned(),
                )
            })?;
        let memo_text = memo.as_ref().map(memo_text).transpose()?;
        Ok((address, amount, memo, memo_text))
    }
}

fn memo_text(memo: &MemoBytes) -> Result<String, BrowserWalletDbError> {
    std::str::from_utf8(memo.as_slice())
        .map(str::to_owned)
        .map_err(|_| BrowserWalletDbError::Protocol("memo is not valid UTF-8".to_owned()))
}

fn pool_name(pool: PoolType) -> String {
    pool.to_string().to_lowercase()
}

fn transaction_summary_from_row(
    row: &rusqlite::Row<'_>,
) -> Result<BrowserZcashTransactionSummary, rusqlite::Error> {
    let txid_bytes: Vec<u8> = row.get("txid")?;
    let txid_bytes: [u8; 32] = txid_bytes.try_into().map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Blob,
            "transaction ID must contain exactly 32 bytes".into(),
        )
    })?;
    Ok(BrowserZcashTransactionSummary {
        txid: TxId::from_bytes(txid_bytes).to_string(),
        expiry_height: row.get("expiry_height")?,
        mined_height: row.get("mined_height")?,
        account_balance_delta_zatoshis: row.get("account_balance_delta")?,
        total_spent_zatoshis: nonnegative_u64(row, "total_spent")?,
        total_received_zatoshis: nonnegative_u64(row, "total_received")?,
        fee_paid_zatoshis: optional_nonnegative_u64(row, "fee_paid")?,
        spent_note_count: nonnegative_u32(row, "spent_note_count")?,
        sent_note_count: nonnegative_u32(row, "sent_note_count")?,
        received_note_count: nonnegative_u32(row, "received_note_count")?,
        memo_count: nonnegative_u32(row, "memo_count")?,
        received_memos: Vec::new(),
        has_change: row.get("has_change")?,
        expired_unmined: row
            .get::<_, Option<bool>>("expired_unmined")?
            .unwrap_or(false),
        is_shielding: row.get::<_, Option<bool>>("is_shielding")?.unwrap_or(false),
        pool_crossing_value_zatoshis: optional_nonnegative_u64(row, "pool_crossing_value")?,
    })
}

fn received_text_memos(
    connection: &Connection,
    txid: &str,
) -> Result<Vec<String>, BrowserWalletDbError> {
    let txid = TxId::from_hex(txid)
        .ok_or_else(|| BrowserWalletDbError::Protocol("transaction ID is invalid".to_owned()))?;
    let mut statement = connection.prepare_cached(
        "SELECT memo
         FROM v_tx_outputs
         WHERE txid = ?1
           AND to_account_uuid IS NOT NULL
           AND is_change = 0
           AND memo IS NOT NULL
           AND memo != X'F6'
         ORDER BY output_pool, output_index",
    )?;
    let rows = statement.query_map([txid.as_ref()], |row| row.get::<_, Vec<u8>>(0))?;
    let mut memos = Vec::new();
    for bytes in rows {
        match Memo::from_bytes(&bytes?).map_err(|error| {
            BrowserWalletDbError::Protocol(format!("stored Zcash memo is invalid: {error}"))
        })? {
            Memo::Text(text) => memos.push(String::from(text)),
            Memo::Empty | Memo::Future(_) | Memo::Arbitrary(_) => {}
        }
    }
    Ok(memos)
}

fn nonnegative_u64(row: &rusqlite::Row<'_>, column: &str) -> Result<u64, rusqlite::Error> {
    let value: i64 = row.get(column)?;
    u64::try_from(value).map_err(|_| integral_column_error(column))
}

fn optional_nonnegative_u64(
    row: &rusqlite::Row<'_>,
    column: &str,
) -> Result<Option<u64>, rusqlite::Error> {
    row.get::<_, Option<i64>>(column)?
        .map(|value| u64::try_from(value).map_err(|_| integral_column_error(column)))
        .transpose()
}

fn nonnegative_u32(row: &rusqlite::Row<'_>, column: &str) -> Result<u32, rusqlite::Error> {
    let value: i64 = row.get(column)?;
    u32::try_from(value).map_err(|_| integral_column_error(column))
}

fn integral_column_error(column: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Integer,
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{column} must be a nonnegative supported integer"),
        )
        .into(),
    )
}

#[derive(Debug)]
struct BrowserBlockSource {
    blocks: Vec<CompactBlock>,
}

impl BrowserBlockSource {
    fn new(blocks: Vec<CompactBlock>, first_height: u32) -> Result<Self, BrowserWalletDbError> {
        for (offset, block) in blocks.iter().enumerate() {
            let offset = u32::try_from(offset).map_err(|_| {
                BrowserWalletDbError::Protocol("compact-block batch is too large".to_owned())
            })?;
            let expected = first_height.checked_add(offset).ok_or_else(|| {
                BrowserWalletDbError::Protocol("compact-block height overflow".to_owned())
            })?;
            if u32::try_from(block.height) != Ok(expected) {
                return Err(BrowserWalletDbError::Protocol(format!(
                    "expected compact block {expected}, received {}",
                    block.height
                )));
            }
        }
        Ok(Self { blocks })
    }
}

#[derive(Debug)]
struct BrowserBlockSourceError(String);

impl fmt::Display for BrowserBlockSourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for BrowserBlockSourceError {}

impl BlockSource for BrowserBlockSource {
    type Error = BrowserBlockSourceError;

    fn with_blocks<F, WalletError>(
        &self,
        from_height: Option<zcash_protocol::consensus::BlockHeight>,
        limit: Option<usize>,
        mut with_block: F,
    ) -> Result<(), ChainError<WalletError, Self::Error>>
    where
        F: FnMut(&CompactBlock) -> Result<(), ChainError<WalletError, Self::Error>>,
    {
        let start = from_height.map_or(0, u32::from);
        let requested = limit.unwrap_or(usize::MAX);
        let mut delivered = 0;
        for block in self
            .blocks
            .iter()
            .filter(|block| u32::try_from(block.height).is_ok_and(|height| height >= start))
            .take(requested)
        {
            with_block(block)?;
            delivered += 1;
        }
        if limit.is_some() && delivered != requested {
            return Err(ChainError::BlockSource(BrowserBlockSourceError(format!(
                "expected {requested} blocks from {start}, received {delivered}"
            ))));
        }
        Ok(())
    }
}

fn schema_object_exists(connection: &Connection, name: &str) -> Result<bool, rusqlite::Error> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = ?1)",
        [name],
        |row| row.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use orchard::{
        keys::Scope as OrchardScope,
        note::Nullifier as OrchardNullifier,
        note_encryption::{OrchardDomain, testing::fake_compact_action},
        value::NoteValue as OrchardNoteValue,
    };
    use prost::Message;
    use sapling::Nullifier;
    use zcash_client_backend::{
        proto::{
            compact_formats::{ChainMetadata, CompactOrchardAction, CompactTx},
            service::TreeState,
        },
        scanning::testing::fake_compact_block,
    };
    use zcash_note_encryption::ShieldedOutput;
    use zcash_protocol::{consensus::BlockHeight, value::Zatoshis};
    use zucchini_wallet_vault::{
        RecoverySeedVault, ZCASH_DATABASE_NONCE_LENGTH, ZcashDatabaseSnapshotMetadata,
    };

    const FIXTURE_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn checkpoint_for_network(network: Network, height: u64) -> Vec<u8> {
        TreeState {
            network: match network {
                Network::Mainnet => "main",
                Network::Testnet => "test",
            }
            .to_owned(),
            height,
            hash: "00".repeat(32),
            ..TreeState::default()
        }
        .encode_to_vec()
    }

    fn testnet_checkpoint(height: u64) -> Vec<u8> {
        checkpoint_for_network(Network::Testnet, height)
    }

    fn compact_block_from_transaction(transaction: &Transaction, height: u32) -> CompactBlock {
        let mut compact_transaction = CompactTx {
            index: 1,
            txid: transaction.txid().as_ref().to_vec(),
            ..CompactTx::default()
        };
        if let Some(bundle) = transaction.sapling_bundle() {
            compact_transaction
                .spends
                .extend(bundle.shielded_spends().iter().map(Into::into));
            compact_transaction
                .outputs
                .extend(bundle.shielded_outputs().iter().map(Into::into));
        }
        if let Some(bundle) = transaction.orchard_bundle() {
            compact_transaction
                .actions
                .extend(bundle.actions().iter().map(Into::into));
        }
        if let Some(bundle) = transaction.ironwood_bundle() {
            compact_transaction
                .ironwood_actions
                .extend(bundle.actions().iter().map(Into::into));
        }
        CompactBlock {
            chain_metadata: Some(ChainMetadata {
                ironwood_commitment_tree_size: u32::try_from(
                    compact_transaction.ironwood_actions.len(),
                )
                .unwrap(),
                orchard_commitment_tree_size: u32::try_from(compact_transaction.actions.len())
                    .unwrap(),
                sapling_commitment_tree_size: u32::try_from(compact_transaction.outputs.len())
                    .unwrap(),
            }),
            hash: vec![0x77; 32],
            height: u64::from(height),
            prev_hash: vec![0; 32],
            vtx: vec![compact_transaction],
            ..CompactBlock::default()
        }
    }

    #[test]
    fn parses_direct_transfer_without_reconstructing_money_from_floats() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let account = vault.zcash_account(Network::Testnet, 0).unwrap();
        let (address, amount, memo, memo_text) = parse_transfer_request(
            ZcashNetwork::TestNetwork,
            &account.unified_address,
            Some(47_586),
            Some(b"private payment"),
        )
        .unwrap();

        assert_eq!(
            address.encode(&ZcashNetwork::TestNetwork),
            account.unified_address
        );
        assert_eq!(amount.into_u64(), 47_586);
        assert_eq!(memo.unwrap().as_slice(), b"private payment");
        assert_eq!(memo_text.as_deref(), Some("private payment"));
    }

    #[test]
    fn direct_transfer_requires_an_explicit_nonzero_amount() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let account = vault.zcash_account(Network::Testnet, 0).unwrap();
        let missing = parse_transfer_request(
            ZcashNetwork::TestNetwork,
            &account.unified_address,
            None,
            None,
        )
        .unwrap_err();
        let zero = parse_transfer_request(
            ZcashNetwork::TestNetwork,
            &account.unified_address,
            Some(0),
            None,
        )
        .unwrap_err();

        assert!(missing.to_string().contains("amount is required"));
        assert!(zero.to_string().contains("greater than zero"));
    }

    #[test]
    fn proposes_proves_signs_stores_and_reloads_an_orchard_to_ironwood_transfer() {
        assert_orchard_to_ironwood_transfer(Network::Testnet, 4_133_989, 0x37a5_165b);
    }

    #[test]
    fn proposes_proves_signs_and_reloads_a_nu7_transfer() {
        assert_orchard_to_ironwood_transfer(Network::Testnet, 4_465_026, 0x7719_0ad9);
    }

    #[test]
    fn testnet_nu8_shielded_payment() {
        assert_orchard_to_ironwood_transfer(Network::Testnet, 4_726_000, 0x42e1_3092);
    }

    #[test]
    fn testnet_rc1_shielded_payment() {
        assert_orchard_to_ironwood_transfer(Network::Testnet, 4_727_361, 0x42e1_3092);
    }

    #[test]
    fn mainnet_proposes_proves_signs_and_restores_on_both_sides_of_activation() {
        const ACTIVATION: u64 = 3_543_405;
        assert_orchard_to_ironwood_transfer(Network::Mainnet, ACTIVATION - 14, 0x37a5_165b);
        assert_orchard_to_ironwood_transfer(Network::Mainnet, ACTIVATION - 13, 0x7719_0ad9);
        assert_orchard_to_ironwood_transfer(Network::Mainnet, ACTIVATION - 12, 0x7719_0ad9);
    }

    #[test]
    fn mainnet_nu8_proves_signs_receives_and_restores_before_at_and_after_activation() {
        // Each fixture scans twelve blocks, then signs for the next block.
        const ACTIVATION: u64 = 3_685_000;
        assert_orchard_to_ironwood_transfer(Network::Mainnet, ACTIVATION - 14, 0x7719_0ad9);
        assert_orchard_to_ironwood_transfer(Network::Mainnet, ACTIVATION - 13, 0x42e1_3092);
        assert_orchard_to_ironwood_transfer(Network::Mainnet, ACTIVATION - 12, 0x42e1_3092);
    }

    #[test]
    fn nu7_shielded_limits_enforce_sapling_cap_and_shared_budget() {
        assert!(nu7_shielded_action_counts_fit(200, 100, 10, 20));
        assert!(nu7_shielded_action_counts_fit(0, 0, 330, 0));
        assert!(!nu7_shielded_action_counts_fit(200, 101, 0, 0));
        assert!(!nu7_shielded_action_counts_fit(200, 100, 10, 21));
        assert!(!nu7_shielded_action_counts_fit(1, 0, 200, 130));
        assert!(!nu7_shielded_action_counts_fit(0, 0, 200, 200));
    }

    fn assert_orchard_to_ironwood_transfer(
        network: Network,
        checkpoint_height: u64,
        expected_branch: u32,
    ) {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let account = vault.zcash_account(network, 0).unwrap();
        let viewing_key = vault.zcash_unified_full_viewing_key(network, 0).unwrap();
        let recipient = vault.zcash_account(network, 1).unwrap();
        let checkpoint = checkpoint_for_network(network, checkpoint_height);
        let orchard_key = viewing_key.orchard().unwrap();
        let orchard_address = orchard_key.address_at(0u32, OrchardScope::External);
        let nullifier = Option::from(OrchardNullifier::from_bytes(&[0; 32])).unwrap();
        let (action, _) = fake_compact_action(
            &mut native_rng(),
            nullifier,
            orchard_address,
            OrchardNoteValue::from_raw(500_000),
            None,
        );
        let compact_action = CompactOrchardAction {
            nullifier: action.nullifier().to_bytes().to_vec(),
            cmx: action.cmx().to_bytes().to_vec(),
            ephemeral_key: ShieldedOutput::<OrchardDomain, 52>::ephemeral_key(&action)
                .0
                .to_vec(),
            ciphertext: ShieldedOutput::<OrchardDomain, 52>::enc_ciphertext(&action)[..52].to_vec(),
        };
        let mut previous_hash = vec![0; 32];
        let mut blocks = Vec::new();
        for height in (checkpoint_height + 1)..=(checkpoint_height + 12) {
            let hash = vec![u8::try_from(height - checkpoint_height).unwrap(); 32];
            let mut block = CompactBlock {
                chain_metadata: Some(ChainMetadata {
                    ironwood_commitment_tree_size: 0,
                    orchard_commitment_tree_size: 1,
                    sapling_commitment_tree_size: 0,
                }),
                hash: hash.clone(),
                height,
                prev_hash: previous_hash,
                ..CompactBlock::default()
            };
            if height == checkpoint_height + 1 {
                block.vtx.push(CompactTx {
                    actions: vec![compact_action.clone()],
                    index: 0,
                    txid: vec![0x55; 32],
                    ..CompactTx::default()
                });
            }
            blocks.push(block.encode_to_vec());
            previous_hash = hash;
        }
        let mut database = BrowserWalletDb::create(network).unwrap();
        database
            .ensure_account("Zucchini account 0", &viewing_key, &checkpoint)
            .unwrap();
        let summary = database.scan_compact_blocks(&checkpoint, &blocks).unwrap();
        assert_eq!(summary.orchard_balance_zatoshis, 500_000);
        assert_eq!(summary.shielded_spendable_balance_zatoshis, 500_000);

        // ZIP 219 closes Sapling to new value even when the source is shielded.
        if network == Network::Mainnet && checkpoint_height + 13 >= 3_684_999 {
            let deposit = database.propose_transfer(&recipient.sapling_address, Some(100_000), None);
            if expected_branch == 0x42e1_3092 {
                assert!(deposit.is_err(), "NU8 must reject Orchard-funded Sapling outputs");
            } else {
                let deposit = deposit.unwrap();
                assert_eq!(BrowserWalletDb::transfer_review(&deposit).destination_pool, "sapling");
                database.create_transfer_pczt(&deposit).unwrap();
            }
        }

        let max_proposal = database
            .propose_max_transfer(&recipient.unified_address, Some(b"empty wallet"))
            .unwrap();
        let max_review = BrowserWalletDb::transfer_review(&max_proposal);
        assert!(max_review.amount_zatoshis > 0);
        assert_eq!(
            max_review.amount_zatoshis + max_review.fee_zatoshis,
            500_000
        );
        assert_eq!(max_review.source_pools, ["orchard"]);
        assert_eq!(max_review.destination_pool, "ironwood");
        assert!(max_review.change_pools.is_empty());
        assert_eq!(max_review.memo.as_deref(), Some("empty wallet"));

        let migration = database
            .propose_pool_migration(&account.unified_address, ShieldedPool::Orchard)
            .unwrap();
        let migration_review = BrowserWalletDb::transfer_review(&migration);
        assert_eq!(migration_review.source_pools, ["orchard"]);
        assert_eq!(migration_review.destination_pool, "ironwood");
        assert!(migration_review.change_pools.is_empty());
        assert!(migration_review.send_max);

        let proposal = database
            .propose_transfer(&recipient.unified_address, Some(100_000), Some(b"hello"))
            .unwrap();
        let review = BrowserWalletDb::transfer_review(&proposal);
        assert_eq!(review.amount_zatoshis, 100_000);
        assert_eq!(review.source_pools, ["orchard"]);
        assert_eq!(review.destination_pool, "ironwood");
        assert_eq!(review.memo.as_deref(), Some("hello"));

        let pczt = database.create_transfer_pczt(&proposal).unwrap();
        assert_eq!(u64::from(review.target_height), checkpoint_height + 13);
        assert_eq!(*pczt.global().consensus_branch_id(), expected_branch);
        let expiry_delta = if matches!(BranchId::try_from(expected_branch), Ok(BranchId::Nu7 | BranchId::Nu8)) { 120 } else { 40 };
        assert_eq!(*pczt.global().expiry_height(), review.target_height + expiry_delta);
        let target = BlockHeight::from_u32(review.target_height);
        let params = network.consensus_parameters();
        use zcash_client_backend::data_api::wallet::{
            validate_pczt_for_target, validate_transaction_for_target,
        };
        validate_pczt_for_target(&params, target, &pczt).unwrap();
        let authorized = vault.authorize_zcash_pczt(network, 0, pczt).unwrap();
        let authorized = authorized.serialize().unwrap();
        let proven = BrowserWalletDb::prove_serialized_transfer(&authorized).unwrap();
        let transaction = database.store_serialized_proven_transfer(&proven).unwrap();
        assert_eq!(transaction.txid.len(), 64);
        let branch = BranchId::try_from(expected_branch).unwrap();
        let parsed = Transaction::read(transaction.raw_transaction.as_slice(), branch).unwrap();
        validate_transaction_for_target(&params, target, &parsed).unwrap();
        if network == Network::Mainnet && review.target_height == 3_684_999 {
            assert!(validate_transaction_for_target(&params, target + 1, &parsed).is_err());
        }
        assert_eq!(parsed.consensus_branch_id(), branch);
        assert_eq!(parsed.version(), zcash_primitives::transaction::TxVersion::V6);
        assert!(parsed.ironwood_bundle().is_some());
        let recipient_key = vault.zcash_unified_full_viewing_key(network, 1).unwrap();
        let mut receiver = BrowserWalletDb::create(network).unwrap();
        let receive_checkpoint = checkpoint_for_network(network, u64::from(review.target_height) - 1);
        receiver.ensure_account("Recipient", &recipient_key, &receive_checkpoint).unwrap();
        let mined = compact_block_from_transaction(&parsed, review.target_height);
        let received = receiver.scan_compact_blocks(&receive_checkpoint, &[mined.encode_to_vec()]).unwrap();
        assert_eq!(received.ironwood_balance_zatoshis, review.amount_zatoshis);
        assert!(receiver.transaction_history(10).unwrap().iter().any(|tx| tx.txid == transaction.txid));

        receiver.enhance_transaction(&transaction.txid, review.target_height, &transaction.raw_transaction).unwrap();
        let reopened = BrowserWalletDb::restore(network, &receiver.snapshot().unwrap()).unwrap();
        let received = reopened.native_transaction_detail(&transaction.txid).unwrap().unwrap();
        assert_eq!(received.mined_height, Some(review.target_height));
        assert_eq!(received.received_memos, ["hello"]);
        assert_eq!(received.total_received_zatoshis, 100_000);

        assert_eq!(database.transaction_bytes(&transaction.txid).unwrap(), transaction.raw_transaction);
        let restored = BrowserWalletDb::restore(network, &database.snapshot().unwrap()).unwrap();
        assert_eq!(restored.transaction_bytes(&transaction.txid).unwrap(), transaction.raw_transaction);
        if branch == BranchId::Nu8 {
            database.set_native_metadata("last_submission", &transaction.txid).unwrap();
            database.set_native_metadata("submission_status", "submission_unknown").unwrap();
            let rewound = database.checked_fork_rewind(&checkpoint).unwrap();
            assert_eq!(rewound.transaction_bytes(&transaction.txid).unwrap(), transaction.raw_transaction);
            assert_eq!(rewound.native_metadata("submission_status").unwrap().as_deref(), Some("submission_unknown"));
            assert_eq!(rewound.native_metadata("last_submission").unwrap().as_deref(), Some(transaction.txid.as_str()));
            assert!(rewound.native_has_unresolved_transactions().unwrap());
        }
    }

    #[test]
    fn native_sqlite_keeps_temporary_storage_in_memory() {
        let database = BrowserWalletDb::create(Network::Testnet).unwrap();
        let mode: i32 = database
            .connection
            .pragma_query_value(None, "temp_store", |row| row.get(0))
            .unwrap();
        let secure: i32 = database
            .connection
            .pragma_query_value(None, "secure_delete", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, 2);
        assert_eq!(secure, 1);
    }

    #[test]
    fn protects_a_preexisting_zip318_migration_from_upstream_table_removal() {
        let mut original = BrowserWalletDb::create(Network::Testnet).unwrap();
        original.connection.execute_batch("CREATE TABLE orchard_ironwood_migrations (id INTEGER PRIMARY KEY); INSERT INTO orchard_ironwood_migrations VALUES (1)").unwrap();
        let snapshot = original.snapshot().unwrap();
        let error = BrowserWalletDb::restore(Network::Testnet, &snapshot).unwrap_err();
        assert!(error.to_string().contains("legacy ZIP 318"));
        assert_eq!(original.connection.query_row("SELECT count(*) FROM orchard_ironwood_migrations", [], |r| r.get::<_, u32>(0)).unwrap(), 1);
    }

    #[test]
    fn initializes_and_restores_real_ironwood_schema() {
        let mut original = BrowserWalletDb::create(Network::Mainnet).unwrap();
        assert!(original.is_ironwood_ready().unwrap());

        let snapshot = original.snapshot().unwrap();
        assert!(snapshot.starts_with(b"SQLite format 3\0"));

        let restored = BrowserWalletDb::restore(Network::Mainnet, &snapshot).unwrap();
        assert_eq!(restored.network(), Network::Mainnet);
        assert!(restored.is_ironwood_ready().unwrap());
    }

    #[test]
    fn rejects_truncated_database_snapshot() {
        let error = BrowserWalletDb::restore(Network::Testnet, b"not a SQLite database")
            .expect_err("invalid snapshot must fail");
        assert!(matches!(error, BrowserWalletDbError::InvalidSnapshot(_)));
    }

    #[test]
    fn encrypted_generation_restores_without_exposing_a_persistent_plaintext_copy() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let mut database = BrowserWalletDb::create(Network::Testnet).unwrap();
        let plaintext = database.snapshot().unwrap();
        let envelope = vault
            .encrypt_zcash_database_snapshot(
                ZcashDatabaseSnapshotMetadata {
                    network: Network::Testnet,
                    account_index: 0,
                    generation: 1,
                    fully_scanned_height: None,
                },
                &plaintext,
                &[0x5a; ZCASH_DATABASE_NONCE_LENGTH],
            )
            .unwrap();

        assert!(
            !envelope
                .windows(16)
                .any(|window| window == b"SQLite format 3\0")
        );
        let decrypted = vault
            .decrypt_zcash_database_snapshot(Network::Testnet, 0, &envelope)
            .unwrap();
        assert_eq!(decrypted.generation, 1);
        let restored = BrowserWalletDb::restore(Network::Testnet, &decrypted.database).unwrap();
        assert!(restored.is_ironwood_ready().unwrap());
    }

    #[test]
    fn account_import_is_idempotent_and_survives_snapshot_restore() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let viewing_key = vault
            .zcash_unified_full_viewing_key(Network::Testnet, 0)
            .unwrap();
        let checkpoint = testnet_checkpoint(279_999);
        let mut database = BrowserWalletDb::create(Network::Testnet).unwrap();

        let imported = database
            .ensure_account("Zucchini account 0", &viewing_key, &checkpoint)
            .unwrap();
        assert!(imported.created);
        assert_eq!(imported.checkpoint_height, 279_999);
        assert!(
            !database
                .ensure_account("Zucchini account 0", &viewing_key, &checkpoint)
                .unwrap()
                .created
        );

        let snapshot = database.snapshot().unwrap();
        let mut restored = BrowserWalletDb::restore(Network::Testnet, &snapshot).unwrap();
        assert!(
            !restored
                .ensure_account("Zucchini account 0", &viewing_key, &checkpoint)
                .unwrap()
                .created
        );
    }

    #[test]
    fn legacy_transparent_utxos_across_testnet_nu8() {
        // All 12 confirms plus the subsequent signing target stay on the chosen side.
        for checkpoint_height in [4_133_989, 4_725_985, 4_726_000] {
            imports_and_shields_only_wallet_owned_transparent_utxos(Network::Testnet, checkpoint_height);
        }
    }

    #[test]
    fn mainnet_nu8_shields_legacy_transparent_utxos_before_and_after_activation() {
        for checkpoint in [3_684_985, 3_685_000] {
            imports_and_shields_only_wallet_owned_transparent_utxos(Network::Mainnet, checkpoint);
        }
    }

    #[allow(clippy::too_many_lines)]
    fn imports_and_shields_only_wallet_owned_transparent_utxos(network: Network, checkpoint_height: u64) {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let viewing_key = vault
            .zcash_unified_full_viewing_key(network, 0)
            .unwrap();
        let account = vault.zcash_account(network, 0).unwrap();
        let checkpoint = checkpoint_for_network(network, checkpoint_height);
        let mut previous_hash = vec![0; 32];
        let blocks = ((checkpoint_height + 1)..=(checkpoint_height + 12))
            .map(|height| {
                let hash = vec![u8::try_from(height - checkpoint_height).unwrap(); 32];
                let block = CompactBlock {
                    chain_metadata: Some(ChainMetadata {
                        ironwood_commitment_tree_size: 0,
                        orchard_commitment_tree_size: 0,
                        sapling_commitment_tree_size: 0,
                    }),
                    hash: hash.clone(),
                    height,
                    prev_hash: std::mem::replace(&mut previous_hash, hash),
                    ..CompactBlock::default()
                };
                block.encode_to_vec()
            })
            .collect::<Vec<_>>();
        let mut database = BrowserWalletDb::create(network).unwrap();
        database
            .ensure_account("Zucchini account 0", &viewing_key, &checkpoint)
            .unwrap();
        database.scan_compact_blocks(&checkpoint, &blocks).unwrap();

        let transparent_address = transparent::address::TransparentAddress::decode(
            &network.consensus_parameters(),
            &account.transparent_address,
        )
        .unwrap();
        let reply = GetAddressUtxosReply {
            pq: None,
            address: account.transparent_address.clone(),
            txid: vec![0x44; 32],
            index: 0,
            script: script::Evaluable::to_bytes(&transparent_address.script()),
            value_zat: 500_000,
            height: checkpoint_height + 1,
        }
        .encode_to_vec();
        let mut pq = GetAddressUtxosReply::decode(reply.as_slice()).unwrap();
        pq.pq = Some(Default::default());
        assert!(database.import_transparent_utxos(&[pq.encode_to_vec()]).is_err());
        assert_eq!(database.wallet_summary().unwrap().unwrap().transparent_balance_zatoshis, 0);
        let summary = database
            .import_transparent_utxos(std::slice::from_ref(&reply))
            .unwrap()
            .unwrap();
        assert_eq!(summary.transparent_balance_zatoshis, 500_000);
        assert_eq!(summary.sapling_balance_zatoshis, 0);
        assert!(database.import_transparent_utxos(&[reply]).is_ok());

        let proposal = database
            .propose_shielding(&account.transparent_address)
            .unwrap();
        let review = BrowserWalletDb::shielding_review(&proposal);
        assert_eq!(review.from_address, account.transparent_address);
        assert_eq!(review.amount_zatoshis + review.fee_zatoshis, 500_000);
        assert_eq!(review.destination_pool, "ironwood");
        let pczt = database.create_shielding_pczt(&proposal).unwrap();
        assert_eq!(*pczt.global().consensus_branch_id(), network.consensus_branch_id(review.target_height));
        let authorized = vault
            .authorize_zcash_pczt(network, 0, pczt)
            .unwrap();
        let proven = BrowserWalletDb::prove_transfer(authorized).unwrap();
        let transaction = database.store_authorized_transfer(proven).unwrap();
        assert!(database.native_has_unresolved_transactions().unwrap(), "removal must block a saved unmined transaction even without submission-status metadata");
        assert_eq!(transaction.txid.len(), 64);
        assert_eq!(
            database
                .wallet_summary()
                .unwrap()
                .unwrap()
                .transparent_balance_zatoshis,
            0
        );

        let snapshot = database.snapshot().unwrap();
        let mut restored = BrowserWalletDb::restore(network, &snapshot).unwrap();
        let mined_height = u32::try_from(checkpoint_height + 12).unwrap();
        restored
            .import_transparent_transactions(&[(mined_height, transaction.raw_transaction.clone())])
            .unwrap();
        // Repeating a successfully imported server range is safe when persistence of the public
        // history cursor was interrupted after the encrypted database commit.
        restored
            .import_transparent_transactions(&[(mined_height, transaction.raw_transaction.clone())])
            .unwrap();
        assert_eq!(
            restored
                .wallet_summary()
                .unwrap()
                .unwrap()
                .transparent_balance_zatoshis,
            0
        );

        let foreign = GetAddressUtxosReply {
            pq: None,
            address: vault
                .zcash_account(network, 1)
                .unwrap()
                .transparent_address,
            txid: vec![0x55; 32],
            index: 0,
            script: script::Evaluable::to_bytes(&transparent_address.script()),
            value_zat: 1,
            height: checkpoint_height + 1,
        }
        .encode_to_vec();
        assert!(
            restored
                .import_transparent_utxos(&[foreign])
                .unwrap_err()
                .to_string()
                .contains("does not belong")
        );
    }

    #[test]
    fn upstream_scanner_persists_received_notes_and_balance() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let viewing_key = vault
            .zcash_unified_full_viewing_key(Network::Testnet, 0)
            .unwrap();
        let checkpoint = testnet_checkpoint(279_999);
        let sapling_key = viewing_key.sapling().unwrap().clone();
        let block = fake_compact_block(
            BlockHeight::from_u32(280_000),
            zcash_primitives::block::BlockHash([0; 32]),
            Nullifier([9; 32]),
            &sapling_key,
            Zatoshis::const_from_u64(123_456),
            false,
            Some((0, 0)),
        );
        let mut database = BrowserWalletDb::create(Network::Testnet).unwrap();
        database
            .ensure_account("Zucchini account 0", &viewing_key, &checkpoint)
            .unwrap();

        let summary = database
            .scan_compact_blocks(&checkpoint, &[block.encode_to_vec()])
            .unwrap();
        assert_eq!(summary.fully_scanned_height, 280_000);
        assert_eq!(summary.sapling_balance_zatoshis, 123_456);
        assert_eq!(summary.shielded_spendable_balance_zatoshis, 0);
        assert_eq!(summary.orchard_balance_zatoshis, 0);
        assert_eq!(summary.ironwood_balance_zatoshis, 0);
        let history = database.transaction_history(10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].txid.len(), 64);
        assert_eq!(history[0].mined_height, Some(280_000));
        assert_eq!(history[0].account_balance_delta_zatoshis, 123_456);
        assert_eq!(history[0].total_received_zatoshis, 123_456);
        assert_eq!(history[0].total_spent_zatoshis, 0);
        assert_eq!(history[0].received_note_count, 1);
        assert!(history[0].received_memos.is_empty());
        assert!(!history[0].expired_unmined);
        assert!(!history[0].is_shielding);
        assert_eq!(history[0].pool_crossing_value_zatoshis, None);
        assert_eq!(
            database.transaction_enhancement_requests(10).unwrap(),
            [history[0].txid.clone()]
        );

        let memo = MemoBytes::from_bytes(b"incoming private memo").unwrap();
        database
            .connection
            .execute(
                "UPDATE sapling_received_notes SET memo = ?1",
                [memo.as_array().as_slice()],
            )
            .unwrap();
        let enhanced_history = database.transaction_history(10).unwrap();
        assert_eq!(
            enhanced_history[0].received_memos,
            ["incoming private memo"]
        );

        let snapshot = database.snapshot().unwrap();
        let mut restored = BrowserWalletDb::restore(Network::Testnet, &snapshot).unwrap();
        let restored_summary = restored.wallet_summary().unwrap().unwrap();
        assert_eq!(restored_summary.fully_scanned_height, 280_000);
        assert_eq!(restored_summary.sapling_balance_zatoshis, 123_456);
        assert_eq!(restored_summary.shielded_spendable_balance_zatoshis, 0);
        assert_eq!(restored.transaction_history(10).unwrap(), enhanced_history);
        assert_eq!(restored.native_transaction_detail(&enhanced_history[0].txid).unwrap(),Some(enhanced_history[0].clone()));
    }

    #[test]
    fn proposes_authorizes_proves_and_stores_a_sapling_funded_transfer() {
        sapling_funded_transfer(Network::Testnet, 4_133_989);
    }

    #[test]
    fn mainnet_nu8_can_still_spend_existing_sapling_funds_to_ironwood() {
        sapling_funded_transfer(Network::Mainnet, 3_685_000 - 13);
    }

    #[allow(clippy::too_many_lines)]
    fn sapling_funded_transfer(network: Network, checkpoint_height: u64) {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let account = vault.zcash_account(network, 0).unwrap();
        let viewing_key = vault
            .zcash_unified_full_viewing_key(network, 0)
            .unwrap();
        let recipient = vault.zcash_account(network, 1).unwrap();
        let checkpoint = checkpoint_for_network(network, checkpoint_height);
        let sapling_key = viewing_key.sapling().unwrap().clone();
        let first = fake_compact_block(
            BlockHeight::from_u32(u32::try_from(checkpoint_height + 1).unwrap()),
            zcash_primitives::block::BlockHash([0; 32]),
            Nullifier([9; 32]),
            &sapling_key,
            Zatoshis::const_from_u64(500_000),
            false,
            Some((0, 0)),
        );
        let mut previous_hash = first.hash.clone();
        let mut blocks = vec![first.encode_to_vec()];
        for height in (checkpoint_height + 2)..=(checkpoint_height + 12) {
            let hash = vec![u8::try_from(height - checkpoint_height).unwrap(); 32];
            blocks.push(
                CompactBlock {
                    chain_metadata: Some(ChainMetadata {
                        ironwood_commitment_tree_size: 0,
                        orchard_commitment_tree_size: 0,
                        sapling_commitment_tree_size: 2,
                    }),
                    hash: hash.clone(),
                    height,
                    prev_hash: previous_hash,
                    ..CompactBlock::default()
                }
                .encode_to_vec(),
            );
            previous_hash = hash;
        }
        let mut database = BrowserWalletDb::create(network).unwrap();
        database
            .ensure_account("Zucchini account 0", &viewing_key, &checkpoint)
            .unwrap();
        let summary = database.scan_compact_blocks(&checkpoint, &blocks).unwrap();
        assert_eq!(summary.sapling_balance_zatoshis, 500_000);
        assert_eq!(summary.shielded_spendable_balance_zatoshis, 500_000);

        let migration = database
            .propose_pool_migration(&account.unified_address, ShieldedPool::Sapling)
            .unwrap();
        let migration_review = BrowserWalletDb::transfer_review(&migration);
        assert_eq!(migration_review.source_pools, ["sapling"]);
        assert_eq!(migration_review.destination_pool, "ironwood");
        assert!(migration_review.send_max);

        let proposal = database
            .propose_transfer(
                &recipient.unified_address,
                Some(100_000),
                Some(b"incoming private memo"),
            )
            .unwrap();
        let review = BrowserWalletDb::transfer_review(&proposal);
        assert_eq!(review.source_pools, ["sapling"]);
        assert_eq!(review.destination_pool, "ironwood");
        let target_height = review.target_height;
        let pczt = database.create_transfer_pczt(&proposal).unwrap();
        zcash_client_backend::data_api::wallet::validate_pczt_for_target(
            &network.consensus_parameters(),
            BlockHeight::from_u32(target_height),
            &pczt,
        ).unwrap();
        if network == Network::Mainnet {
            assert_eq!(target_height, 3_685_000);
            assert_eq!(*pczt.global().consensus_branch_id(), 0x42e1_3092);
        }
        let authorized = vault
            .authorize_zcash_pczt(network, 0, pczt)
            .unwrap();
        let authorized = authorized.serialize().unwrap();
        let proven = BrowserWalletDb::prove_serialized_transfer(&authorized).unwrap();
        let transaction = database.store_serialized_proven_transfer(&proven).unwrap();
        assert_eq!(transaction.txid.len(), 64);
        assert_eq!(
            database.transaction_bytes(&transaction.txid).unwrap(),
            transaction.raw_transaction
        );

        let mut raw_transaction = Cursor::new(&transaction.raw_transaction);
        let parsed_transaction = Transaction::read(
            &mut raw_transaction,
            BranchId::for_height(
                &network.consensus_parameters(),
                BlockHeight::from_u32(target_height),
            ),
        )
        .unwrap();
        let recipient_viewing_key = vault
            .zcash_unified_full_viewing_key(network, 1)
            .unwrap();
        let recipient_checkpoint = checkpoint_for_network(network, u64::from(target_height - 1));
        let mut recipient_database = BrowserWalletDb::create(network).unwrap();
        recipient_database
            .ensure_account(
                "Zucchini account 1",
                &recipient_viewing_key,
                &recipient_checkpoint,
            )
            .unwrap();
        recipient_database
            .scan_compact_blocks(
                &recipient_checkpoint,
                &[
                    compact_block_from_transaction(&parsed_transaction, target_height)
                        .encode_to_vec(),
                ],
            )
            .unwrap();
        let enhancement_requests = recipient_database
            .transaction_enhancement_requests(10)
            .unwrap();
        assert_eq!(
            enhancement_requests.as_slice(),
            std::slice::from_ref(&transaction.txid)
        );
        recipient_database
            .enhance_transaction(
                &transaction.txid,
                target_height,
                &transaction.raw_transaction,
            )
            .unwrap();
        assert_eq!(
            recipient_database.transaction_history(10).unwrap()[0].received_memos,
            ["incoming private memo"]
        );
    }

    #[test]
    fn rewinds_received_state_to_an_exact_checkpoint() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let viewing_key = vault
            .zcash_unified_full_viewing_key(Network::Testnet, 0)
            .unwrap();
        let checkpoint = testnet_checkpoint(279_999);
        let sapling_key = viewing_key.sapling().unwrap().clone();
        let block = fake_compact_block(
            BlockHeight::from_u32(280_000),
            zcash_primitives::block::BlockHash([0; 32]),
            Nullifier([9; 32]),
            &sapling_key,
            Zatoshis::const_from_u64(123_456),
            false,
            Some((0, 0)),
        );
        let mut database = BrowserWalletDb::create(Network::Testnet).unwrap();
        database
            .ensure_account("Zucchini account 0", &viewing_key, &checkpoint)
            .unwrap();
        database
            .scan_compact_blocks(&checkpoint, &[block.encode_to_vec()])
            .unwrap();

        let rewound = database.rewind_to_checkpoint(&checkpoint).unwrap();
        assert_eq!(rewound.rewound_height, 279_999);
        assert!(rewound.summary.is_none());
        let snapshot = database.snapshot().unwrap();
        let mut restored = BrowserWalletDb::restore(Network::Testnet, &snapshot).unwrap();
        assert!(restored.wallet_summary().unwrap().is_none());
        let history = restored.transaction_history(10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].mined_height, None);
        assert!(!history[0].expired_unmined);
    }
}

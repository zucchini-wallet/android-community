mod backup;
mod bonsai;
mod buy;
mod buy_settlement;
mod intents;
mod intents_funding;
mod intents_journal;
#[cfg(test)]
mod intents_tests;
mod parity;
mod tex;
mod removal;
mod sepolia;
mod sync_rpc;
#[cfg(test)]
mod sync_tests;
// Native Apple wallet bridge. No key export, raw-signing, or browser-facing wallet RPC.
use bip39::Mnemonic;
use prost::Message;
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char},
    fs::{self, OpenOptions},
    io::{Cursor, Write},
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use zcash_client_backend::proto::service::{
    BlockId, BlockRange, ChainSpec, Empty, LightdInfo, RawTransaction, SendResponse, TreeState,
    TxFilter, compact_tx_streamer_client::CompactTxStreamerClient,
};
use zcash_primitives::transaction::Transaction;
use zcash_protocol::consensus::{BlockHeight, BranchId};
use zcash_client_backend::data_api::wallet::{
    validate_pczt_for_target, validate_transaction_for_target,
};
use zeroize::{Zeroize, Zeroizing};
use zucchini_wallet_browser_db::{
    BrowserWalletDb, BrowserZcashShieldingProposal, BrowserZcashTransferProposal,
};
use zucchini_wallet_core::Network;
use zucchini_wallet_vault::{RecoverySeedVault, ZcashDatabaseSnapshotMetadata};

#[derive(Debug)]
struct Failure(&'static str, &'static str);
type Result<T> = std::result::Result<T, Failure>;
const INPUT_LIMIT: usize = 128 * 1024;
const NETWORK_TIMEOUT: Duration = Duration::from_secs(30);
const PROPOSAL_TTL: Duration = Duration::from_secs(120);
const STALE_TRANSACTION: Failure = Failure(
    "transaction_stale",
    "This transaction is no longer valid for the next block. Check Activity before trying again.",
);
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    operation: String,
    session_id: Option<String>,
    network: Option<String>,
    mnemonic: Option<String>,
    database_path: Option<String>,
    birthday_height: Option<u32>,
    recipient: Option<String>,
    amount_zatoshis: Option<u64>,
    memo: Option<String>,
    proposal_id: Option<String>,
    txid: Option<String>,
    enabled: Option<bool>,
    confirm: Option<bool>,
    uri: Option<String>,
    label: Option<String>,
    message: Option<String>,
    allow_transparent: Option<bool>,
    password: Option<String>,
    backup: Option<String>,
    endpoint: Option<String>,
    key: Option<String>,
    value: Option<String>,
    context_order_id: Option<String>,
    context_expires_at: Option<u64>,
    context_kind: Option<String>,
    identity_version: Option<u32>,
    ledger: Option<String>,
    source_pool: Option<String>,
    buy_order_id: Option<String>,
    swap_order_id: Option<String>,
    value_microunits: Option<String>,
}
impl Drop for Request {
    fn drop(&mut self) {
        if let Some(value) = self.value.as_mut() {
            value.zeroize();
        }
        if let Some(password) = self.password.as_mut() {
            password.zeroize();
        }
        if let Some(backup) = self.backup.as_mut() {
            backup.zeroize();
        }
        if let Some(words) = self.mnemonic.as_mut() {
            words.zeroize();
        }
    }
}
enum ProposalValue {
    IronwoodBonsai(Box<zucchini_wallet_browser_db::BrowserBonsaiFundingProposal>),
    Transfer(BrowserZcashTransferProposal),
    Shielding(BrowserZcashShieldingProposal),
}
struct Proposal {
    id: String,
    value: ProposalValue,
    created: Instant,
    context: Option<Value>,
}
struct Session {
    vault: RecoverySeedVault,
    db: BrowserWalletDb,
    network: Network,
    address: String,
    path: Option<PathBuf>,
    birthday: u32,
    generation: u64,
    tip: Option<u32>,
    last_sync: Option<Instant>,
    proposal: Option<Proposal>,
    buy_proposal: Option<buy::BuyProposal>,
    sepolia_proposal: Option<sepolia::Proposal>,
    buy_settlement_proposal: Option<buy_settlement::Proposal>,
    intents_proposal: Option<intents::Proposal>,
    bonsai_proposal: Option<bonsai::Proposal>,
    sync_connection: Option<sync_rpc::Connection>,
    sync_metrics: Option<sync_rpc::Metrics>,
    persisted_changes: Option<u64>,
}
static SESSIONS: OnceLock<Mutex<HashMap<String, Session>>> = OnceLock::new();
// Session integration tests share the production registry and its four-session cap.
// Serialize only those tests; never relax the application limit for test builds.
#[cfg(test)]
fn session_test_guard() -> std::sync::MutexGuard<'static, ()> {
    static TEST_SESSIONS: Mutex<()> = Mutex::new(());
    TEST_SESSIONS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sessions() -> &'static Mutex<HashMap<String, Session>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn network(value: Option<&str>) -> Result<Network> {
    match value {
        Some("mainnet") => Ok(Network::Mainnet),
        Some("testnet") => Ok(Network::Testnet),
        _ => Err(Failure("invalid_network", "Select mainnet or testnet.")),
    }
}
fn network_name(n: Network) -> &'static str {
    match n {
        Network::Mainnet => "mainnet",
        Network::Testnet => "testnet",
    }
}
fn endpoints(n: Network) -> &'static [&'static str] {
    match n {
        Network::Mainnet => &["https://na.zec.rocks:443", "https://lwd.zfnd.org:443", "https://eu.zec.rocks:443"],
        Network::Testnet => &["https://testnet.lwd.zfnd.org:443", "https://testnet.lwd.methyl.cc:9067"],
    }
}
fn activation(n: Network) -> u32 {
    match n {
        Network::Mainnet => 419_200,
        Network::Testnet => 280_000,
    }
}
fn token() -> String {
    let mut bytes = [0u8; 24];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn db_error<T>(_: T) -> Failure {
    Failure(
        "wallet_database",
        "The wallet database operation failed. Your recovery phrase has not changed.",
    )
}
fn vault_error<T>(_: T) -> Failure {
    Failure(
        "wallet_authentication",
        "The wallet could not authenticate or derive this recovery phrase.",
    )
}
fn io_error<T>(_: T) -> Failure {
    Failure(
        "wallet_storage",
        "The encrypted wallet could not be saved or opened.",
    )
}
fn network_error<T>(_: T) -> Failure {
    Failure(
        "network_unavailable",
        "The Zcash lightwallet server could not complete the request. Try again.",
    )
}
fn runtime() -> Result<&'static tokio::runtime::Runtime> {
    static CRYPTO_THREADS: OnceLock<()> = OnceLock::new();
    CRYPTO_THREADS.get_or_init(|| {
        let workers = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .clamp(1, 4);
        let _ = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build_global();
    });
    static RUNTIME: OnceLock<std::result::Result<tokio::runtime::Runtime, ()>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let _ = rustls::crypto::ring::default_provider().install_default();
            // A live I/O driver is required for session-local tonic channels between ABI calls.
            // Wallet state and proving still execute under the existing serialized session lock.
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .map_err(|_| ())
        })
        .as_ref()
        .map_err(network_error)
}
// ZIP 280. Check our pinned schedule against the linked signing library so an
// older or incorrectly packaged engine fails closed on either network.
const NU8_MAINNET_HEIGHT: u32 = 3_685_000;
const NU8_TESTNET_HEIGHT: u32 = 4_726_000;
const NU8_BRANCH_ID: u32 = 0x42e1_3092;

fn supported_branch(network: Network, height: u32) -> Result<u32> {
    let branch = network.consensus_branch_id(height);
    let activation = match network {
        Network::Mainnet => NU8_MAINNET_HEIGHT,
        Network::Testnet => NU8_TESTNET_HEIGHT,
    };
    if (height >= activation) != (branch == NU8_BRANCH_ID) {
        return Err(Failure(
            "unsupported_consensus",
            "Update the wallet to synchronize and send on the upgraded Zcash network.",
        ));
    }
    Ok(branch)
}

fn validate_server_info(n: Network, info: &LightdInfo) -> Result<()> {
    let height = u32::try_from(info.block_height).map_err(network_error)?;
    let branch = u32::from_str_radix(info.consensus_branch_id.trim_start_matches("0x"), 16)
        .map_err(network_error)?;
    if branch != supported_branch(n, height)?
        || info.sapling_activation_height != u64::from(activation(n))
    {
        return Err(Failure(
            "unsupported_consensus",
            "The server consensus does not match this wallet. Update the wallet before proceeding.",
        ));
    }
    Ok(())
}
fn latest_tip(n: Network) -> Result<u32> {
    let mut last = None;
    for url in endpoints(n) {
        match latest_tip_at(n, url) {
            Ok(tip) => return Ok(tip),
            Err(failure) => last = Some(failure),
        }
    }
    Err(last.unwrap_or_else(|| network_error(())))
}
fn session_endpoint(s: &Session) -> Result<String> {
    Ok(s.db
        .native_metadata("rpc_endpoint")
        .map_err(db_error)?
        .or_else(|| s.sync_connection.as_ref().map(|c| c.endpoint.clone()))
        .unwrap_or_else(|| endpoints(s.network)[0].to_owned()))
}
fn latest_tip_at(n: Network, url: &str) -> Result<u32> {
    runtime()?.block_on(async {
        tokio::time::timeout(NETWORK_TIMEOUT, async {
            let client = CompactTxStreamerClient::connect(url.to_owned())
                .await
                .map_err(network_error)?;
            verified_tip(n, &client).await
        })
        .await
        .map_err(network_error)?
    })
}

async fn verified_tip(network: Network, source: &impl sync_rpc::Source) -> Result<u32> {
    let info = source.info().await?;
    sync_rpc::verify_server(network, &info, source).await?;
    if info.chain_name
        != match network {
            Network::Mainnet => "main",
            Network::Testnet => "test",
        }
    {
        return Err(Failure(
            "network_mismatch",
            "The server returned another Zcash network.",
        ));
    }
    let tip = source.tip().await?;
    if sync_rpc::checkpoint_at_height(network, u64::from(tip)) != sync_rpc::checkpoint_at_height(network, info.block_height)
        || supported_branch(network, tip)?
        != supported_branch(network, u32::try_from(info.block_height).map_err(network_error)?)?
    {
        return Err(Failure(
            "sync_required",
            "The chain advanced through a network upgrade. Sync and review the transfer again.",
        ));
    }
    Ok(tip)
}

// A server behind on NU7 must never trigger a rollback or broadcast under
// stale rules after a mainnet wallet has scanned NU8.
fn reject_pre_nu8_rollback(network: Network, scanned: Option<u32>, tip: u32) -> Result<()> {
    if network == Network::Mainnet
        && tip < NU8_MAINNET_HEIGHT
        && scanned.is_some_and(|height| height >= NU8_MAINNET_HEIGHT)
    {
        return Err(Failure(
            "sync_required",
            "The server is behind the wallet's Zcash network upgrade. Sync again.",
        ));
    }
    Ok(())
}

fn next_block_height(tip: u32) -> Result<u32> {
    tip.checked_add(1).ok_or(Failure(
        "invalid_checkpoint",
        "The server returned an invalid chain height.",
    ))
}

fn verify_transaction_epoch(
    network: Network,
    next_height: u32,
    branch: u32,
    expiry_height: u32,
) -> Result<()> {
    if branch != supported_branch(network, next_height)?
        || (expiry_height != 0 && expiry_height < next_height)
    {
        return Err(STALE_TRANSACTION);
    }
    Ok(())
}

fn verify_saved_transaction(network: Network, tip: u32, bytes: &[u8]) -> Result<()> {
    let next_height = next_block_height(tip)?;
    let expected_branch =
        BranchId::try_from(network.consensus_branch_id(next_height)).map_err(network_error)?;
    let mut input = Cursor::new(bytes);
    let tx = Transaction::read(&mut input, expected_branch)
        .map_err(|_| Failure("invalid_transaction", "The saved transaction could not be verified."))?;
    if input.position() != bytes.len() as u64 {
        return Err(Failure(
            "invalid_transaction",
            "The saved transaction could not be verified.",
        ));
    }
    // Recheck saved bytes against the current network epoch, including ZIP 219,
    // before the first broadcast and any explicit retry.
    validate_transaction_for_target(
        &network.consensus_parameters(),
        BlockHeight::from_u32(next_height),
        &tx,
    )
    .map_err(|_| STALE_TRANSACTION)?;
    verify_transaction_epoch(
        network,
        next_height,
        tx.consensus_branch_id().into(),
        tx.expiry_height().into(),
    )
}
// lightwalletd rejects GetTreeState before Sapling because no Sapling tree exists yet.
// Exactly at this boundary the shielded trees are empty by consensus. Use the first
// Sapling block's parent hash so scanning still includes and validates that block.
fn activation_checkpoint(
    n: Network,
    block: &zcash_client_backend::proto::compact_formats::CompactBlock,
) -> Result<TreeState> {
    if block.height != u64::from(activation(n))
        || block.hash.len() != 32
        || block.prev_hash.len() != 32
    {
        return Err(Failure(
            "invalid_checkpoint",
            "The server returned an invalid activation block.",
        ));
    }
    Ok(TreeState {
        network: match n {
            Network::Mainnet => "main",
            Network::Testnet => "test",
        }
        .to_owned(),
        height: block.height - 1,
        hash: block
            .prev_hash
            .iter()
            .rev()
            .map(|b| format!("{b:02x}"))
            .collect(),
        ..TreeState::default()
    })
}
async fn tree_state_at(
    c: &mut CompactTxStreamerClient<tonic::transport::Channel>,
    n: Network,
    height: u32,
) -> Result<TreeState> {
    if height == activation(n) - 1 {
        let block = c
            .get_block(BlockId {
                height: u64::from(activation(n)),
                hash: vec![],
            })
            .await
            .map_err(network_error)?
            .into_inner();
        activation_checkpoint(n, &block)
    } else {
        c.get_tree_state(BlockId {
            height: u64::from(height),
            hash: vec![],
        })
        .await
        .map_err(network_error)
        .map(|reply| reply.into_inner())
    }
}
fn checkpoint_hash(n: Network, height: u32, url: &str) -> Result<String> {
    runtime()?.block_on(async {
        tokio::time::timeout(NETWORK_TIMEOUT, async {
            let mut client = CompactTxStreamerClient::connect(url.to_owned())
                .await
                .map_err(network_error)?;
            let tree = tree_state_at(&mut client, n, height).await?;
            if tree.height != u64::from(height)
                || tree.hash.len() != 64
                || !tree.hash.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(Failure(
                    "invalid_checkpoint",
                    "The server returned an invalid checkpoint.",
                ));
            }
            Ok(tree.hash.to_ascii_lowercase())
        })
        .await
        .map_err(network_error)?
    })
}
fn persist(s: &mut Session) -> Result<()> {
    persist_measured(s, &mut sync_rpc::Metrics::default())
}
fn persist_measured(s: &mut Session, metrics: &mut sync_rpc::Metrics) -> Result<()> {
    // A failed write must never make a subsequent caught-up sync skip durability.
    s.persisted_changes = None;
    let Some(path) = s.path.as_ref() else {
        s.persisted_changes = Some(s.db.native_change_count());
        return Ok(());
    };
    let snapshot_started = Instant::now();
    let snapshot = s.db.snapshot().map_err(db_error)?;
    metrics.snapshot_micros = sync_rpc::elapsed(snapshot_started);
    metrics.snapshot_bytes = snapshot.len();
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let height =
        s.db.wallet_summary()
            .map_err(db_error)?
            .map(|s| s.fully_scanned_height);
    let generation = s
        .generation
        .checked_add(1)
        .ok_or(Failure("wallet_storage", "Wallet generation overflow."))?;
    let encryption_started = Instant::now();
    let envelope = s
        .vault
        .encrypt_zcash_database_snapshot(
            ZcashDatabaseSnapshotMetadata {
                network: s.network,
                account_index: 0,
                generation,
                fully_scanned_height: height,
            },
            &snapshot,
            &nonce,
        )
        .map_err(vault_error)?;
    metrics.encryption_micros = sync_rpc::elapsed(encryption_started);
    metrics.encrypted_bytes = envelope.len();
    let parent = path.parent().ok_or(Failure(
        "wallet_storage",
        "Use an absolute wallet storage path.",
    ))?;
    fs::create_dir_all(parent).map_err(io_error)?;
    let temp = parent.join(format!(".zucchini-{}.tmp", token()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write_started = Instant::now();
    let result = (|| {
        let mut f = options.open(&temp).map_err(io_error)?;
        f.write_all(&envelope).map_err(io_error)?;
        f.sync_all().map_err(io_error)?;
        fs::rename(&temp, path).map_err(io_error)?;
        fs::File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(io_error)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    } else {
        s.generation = generation;
        s.persisted_changes = Some(s.db.native_change_count());
        metrics.persisted = true;
    }
    metrics.write_micros = sync_rpc::elapsed(write_started);
    result
}
fn public_status(s: &mut Session) -> Result<Value> {
    let extra = parity::status_fields(s)?;
    let tex = tex::status(s)?;
    let legacy_spendable = if extra["transparentDiscovery"]["synchronized"] == true {
        Some(s.db.legacy_spendable_zatoshis().map_err(db_error)?)
    } else { None };
    let summary = s.db.wallet_summary().map_err(db_error)?;
    let ironwood_spendable = summary
        .map(|_| s.db.ironwood_spendable_zatoshis().map_err(db_error))
        .transpose()?;
    let history=s.db.transaction_history(100).map_err(db_error)?.into_iter().map(|t|json!({
        "txid":t.txid,"minedHeight":t.mined_height,"amountZatoshis":t.account_balance_delta_zatoshis,
        "feeZatoshis":t.fee_paid_zatoshis,"expired":t.expired_unmined,
        "status":if t.mined_height.is_some(){"confirmed"}else if t.expired_unmined{"expired"}else{"pending"},
        "memos":t.received_memos,
    })).collect::<Vec<_>>();
    Ok(
        json!({"address":s.address,"network":network_name(s.network),"birthdayHeight":s.birthday,
        "legacySpendableZatoshis":legacy_spendable,"ironwoodSpendableZatoshis":ironwood_spendable,
        "lastTexFundingTxid":tex["funding"],"lastTexStage":tex["stage"],
        "texRefunds":tex["refunds"],"texRefundHeight":tex["height"],
        "syncedHeight":summary.map(|v|v.fully_scanned_height),"tipHeight":s.tip,
        "spendableZatoshis":summary.map(|v|v.shielded_spendable_balance_zatoshis),
        "balanceZatoshis":summary.map(|v|v.sapling_balance_zatoshis+v.orchard_balance_zatoshis+v.ironwood_balance_zatoshis),
        "syncDiagnostics":s.sync_metrics,"endpoint":session_endpoint(s)?,"receivers":extra["receivers"],"perPoolZatoshis":extra["perPoolZatoshis"],"transparentDiscovery":extra["transparentDiscovery"],"publicAccounts":extra["publicAccounts"],"transactions":history,"swapSubmissions":parity::swap_submissions(s)?,"intentsFundingSubmissions":parity::intents_funding_submissions(s)?,"lastSubmissionContext":s.db.native_metadata("submission_context").map_err(db_error)?.and_then(|v|serde_json::from_str::<Value>(&v).ok()),"lastSubmissionTxid":s.db.native_metadata("last_submission").map_err(db_error)?,"lastSubmissionStatus":s.db.native_metadata("submission_status").map_err(db_error)?,"engine":"Zakura","synchronized":summary.is_some_and(|v|Some(v.fully_scanned_height)==s.tip)&&s.last_sync.is_some_and(|t|t.elapsed()<Duration::from_secs(120))}),
    )
}
fn sync(s: &mut Session) -> Result<Value> {
    s.proposal = None;
    s.last_sync = None;
    let started = Instant::now();
    let mut metrics = sync_rpc::Metrics::default();
    let endpoint = session_endpoint(s)?;
    let existing = s.sync_connection.take().filter(|c| c.endpoint == endpoint);
    // Keep a healthy connection for the session. Only a failed read may switch
    // providers, before SQLite changes. Never retry a signed broadcast here.
    let custom = s.db.native_metadata("rpc_endpoint").map_err(db_error)?.is_some();
    let before = s.db.native_change_count();
    let executor = runtime()?;
    let mut result = executor.block_on(tokio_timeout_sync(s, endpoint.clone(), existing, &mut metrics));
    if !custom {
        for &other in endpoints(s.network) {
            if other != endpoint && s.db.native_change_count() == before
                && matches!(result, Err(Failure("network_unavailable" | "unsupported_consensus" |
                    "sync_required" | "network_mismatch" | "invalid_checkpoint" | "invalid_blocks", _)))
            {
                result = executor.block_on(tokio_timeout_sync(s, other.to_owned(), None, &mut metrics));
            }
        }
    }
    metrics.total_micros = sync_rpc::elapsed(started);
    s.sync_metrics = Some(metrics);
    result?;
    public_status(s)
}
async fn tokio_timeout_sync(
    s: &mut Session,
    endpoint: String,
    existing: Option<sync_rpc::Connection>,
    metrics: &mut sync_rpc::Metrics,
) -> Result<()> {
    tokio::time::timeout(NETWORK_TIMEOUT, async {
        let connection_started = Instant::now();
        metrics.connection_reused = existing.is_some();
        let mut connection = if let Some(connection) = existing {
            connection
        } else {
            sync_rpc::Connection {
                client: CompactTxStreamerClient::connect(endpoint.clone())
                    .await
                    .map_err(network_error)?,
                endpoint,
                identity: None,
            }
        };
        metrics.connection_micros = sync_rpc::elapsed(connection_started);
        sync_connected(s, &connection.client, &mut connection.identity, metrics).await?;
        // Any timeout or RPC/validation failure discards the channel and identity cache.
        s.sync_connection = Some(connection);
        Ok(())
    })
    .await
    .map_err(network_error)?
}
async fn sync_checkpoint(
    source: &impl sync_rpc::Source,
    network: Network,
    height: u32,
    metrics: &mut sync_rpc::Metrics,
) -> Result<TreeState> {
    let started = Instant::now();
    let result = source.tree(network, height).await;
    metrics.checkpoint_micros = metrics
        .checkpoint_micros
        .saturating_add(sync_rpc::elapsed(started));
    result
}
async fn sync_connected(
    s: &mut Session,
    source: &impl sync_rpc::Source,
    identity: &mut Option<sync_rpc::Identity>,
    metrics: &mut sync_rpc::Metrics,
) -> Result<()> {
    s.last_sync = None;
    let tip_started = Instant::now();
    let tip = source.tip().await?;
    metrics.tip_micros = sync_rpc::elapsed(tip_started);
    metrics.identity_reused = identity
        .as_ref()
        .is_some_and(|v| v.fresh_for(s.network, tip));
    if !metrics.identity_reused {
        let identity_started = Instant::now();
        let info = source.info().await?;
        metrics.identity_micros = sync_rpc::elapsed(identity_started);
        sync_rpc::verify_server(s.network, &info, source).await?;
        if info.chain_name
            != match s.network {
                Network::Mainnet => "main",
                Network::Testnet => "test",
            }
        {
            return Err(Failure(
                "network_mismatch",
                "The server returned another Zcash network.",
            ));
        }
        let checked = sync_rpc::Identity {
            info,
            checked_at: Instant::now(),
        };
        // Refresh at a consensus boundary even inside the short identity cache window.
        if !checked.fresh_for(s.network, tip) {
            return Err(Failure(
                "unsupported_consensus",
                "The server consensus does not match this wallet. Update the wallet before proceeding.",
            ));
        }
        *identity = Some(checked);
    }
    let summary = s.db.wallet_summary().map_err(db_error)?;
    let scanned = summary.map(|v| v.fully_scanned_height);
    reject_pre_nu8_rollback(s.network, scanned, tip)?;
    s.tip = Some(tip);
    let mut completed_scan = scanned;
    let from = scanned.map_or(s.birthday, |h| h.saturating_add(1));
    if s.birthday > tip {
        return Err(Failure(
            "invalid_birthday",
            "Wallet birthday is above the current chain height.",
        ));
    }
    if let Some((anchor_height, anchor_hash)) = sync_rpc::checkpoint_at_height(s.network, u64::from(tip))
        && let previous_anchor = s.db.native_metadata("nu8_testnet_checkpoint").map_err(db_error)?
        && previous_anchor.as_deref() != Some(anchor_hash)
    {
        // A wallet previously pinned only to the activation block may still have accepted rc.0.
        let split_height = if previous_anchor.as_deref() == Some(sync_rpc::NU8_TESTNET_BLOCK) {
            anchor_height
        } else {
            NU8_TESTNET_HEIGHT
        };
        if let Some(height) = scanned.filter(|h| *h >= split_height) {
            // Existing releases could have scanned thousands of NU7-fork blocks.
            // Compare a block local to this wallet with the verified server first.
            let comparison_height = height.min(tip);
            let remote = sync_checkpoint(source, s.network, comparison_height, metrics).await?;
            if remote.height != u64::from(comparison_height) || remote.network != "test" {
                return Err(Failure("invalid_checkpoint", "The server returned an unexpected checkpoint."));
            }
            let local = s.db.scanned_block_hash(comparison_height).map_err(db_error)?;
            if !local.is_some_and(|hash| hash.eq_ignore_ascii_case(&remote.hash)) {
                let rewind = (split_height - 1).max(s.birthday.saturating_sub(1));
                let prior = sync_checkpoint(source, s.network, rewind, metrics).await?;
                if prior.height != u64::from(rewind) || prior.network != "test" {
                    return Err(Failure("invalid_checkpoint", "The server returned an unexpected checkpoint."));
                }
                let mut updated = s.db.checked_fork_rewind(&prior.encode_to_vec()).map_err(|_| {
                    Failure("rescan_required", "The saved wallet could not be rewound safely. Review pending payments before rescanning from your original birthday.")
                })?;
                // Upstream may have pruned the rewind target. In that case the next scan
                // begins at the original birthday, even though the checkpoint was accepted.
                let resume_height = updated.wallet_summary().map_err(db_error)?
                    .map_or(s.birthday.saturating_sub(1), |summary| summary.fully_scanned_height);
                let resume_hash = if resume_height == rewind {
                    prior.hash
                } else {
                    let resume = sync_checkpoint(source, s.network, resume_height, metrics).await?;
                    if resume.height != u64::from(resume_height) || resume.network != "test" {
                        return Err(Failure("invalid_checkpoint", "The server returned an unexpected checkpoint."));
                    }
                    resume.hash
                };
                for (key, value) in [
                    ("nu8_testnet_checkpoint", anchor_hash),
                    ("last_hash", &resume_hash),
                    ("transparent_height", ""),
                    (tex::REFUND_TIP, ""),
                ] {
                    updated.set_native_metadata(key, value).map_err(db_error)?;
                }
                let previous = std::mem::replace(&mut s.db, updated);
                if let Err(error) = persist_measured(s, metrics) {
                    s.db = previous;
                    return Err(error);
                }
                return Err(Failure("chain_reorganized", "The wallet returned to the last common testnet checkpoint. Resume sync to see confirmed balances."));
            }
        }
        s.db.set_native_metadata("nu8_testnet_checkpoint", anchor_hash)
            .map_err(db_error)?;
    }
    if scanned.is_some_and(|height| height > tip) {
        let rewind = tip.saturating_sub(100).max(s.birthday.saturating_sub(1));
        let prior = sync_checkpoint(source, s.network, rewind, metrics).await?;
        if prior.height != u64::from(rewind) {
            return Err(Failure(
                "invalid_checkpoint",
                "The server returned an unexpected checkpoint.",
            ));
        }
        s.db.rewind_to_checkpoint(&prior.encode_to_vec())
            .map_err(db_error)?;
        s.db.set_native_metadata("last_hash", &prior.hash.to_ascii_lowercase())
            .map_err(db_error)?;
        s.last_sync = None;
        s.db.set_native_metadata(tex::REFUND_TIP, "").map_err(db_error)?;
        s.db.set_native_metadata("transparent_height", "")
            .map_err(db_error)?;
        persist_measured(s, metrics)?;
        return Err(Failure(
            "chain_reorganized",
            "The chain shortened. Wallet state was rewound; sync again before sending.",
        ));
    }
    let checkpoint_height = from.saturating_sub(1);
    let tree = sync_checkpoint(source, s.network, checkpoint_height, metrics).await?;
    if tree.height != u64::from(checkpoint_height) {
        return Err(Failure(
            "invalid_checkpoint",
            "The server returned an unexpected checkpoint.",
        ));
    }
    if let Some(last_hash) = s.db.native_metadata("last_hash").map_err(db_error)? {
        if last_hash != tree.hash.to_ascii_lowercase() {
            // Conservatively rewind 100 blocks using a server checkpoint; the scanner then
            // validates note commitment and chain continuity. Never spend stale fork notes.
            let rewind = checkpoint_height
                .saturating_sub(100)
                .max(s.birthday.saturating_sub(1));
            let prior = sync_checkpoint(source, s.network, rewind, metrics).await?;
            if prior.height != u64::from(rewind) {
                return Err(Failure(
                    "invalid_checkpoint",
                    "The server returned an unexpected checkpoint.",
                ));
            }
            s.db.rewind_to_checkpoint(&prior.encode_to_vec())
                .map_err(db_error)?;
            s.db.set_native_metadata("last_hash", &prior.hash)
                .map_err(db_error)?;
            s.last_sync = None;
            s.db.set_native_metadata(tex::REFUND_TIP, "").map_err(db_error)?;
            s.db.set_native_metadata("transparent_height", "")
                .map_err(db_error)?;
            persist_measured(s, metrics)?;
            return Err(Failure(
                "chain_reorganized",
                "The chain changed. Wallet state was rewound; sync again before sending.",
            ));
        }
    }
    if scanned.is_none() {
        let viewing = s
            .vault
            .zcash_unified_full_viewing_key(s.network, 0)
            .map_err(vault_error)?;
        s.db.ensure_account("Zucchini", &viewing, &tree.encode_to_vec())
            .map_err(db_error)?;
    }
    if from <= tip {
        let end = from.saturating_add(99).min(tip);
        let download_started = Instant::now();
        let downloaded = source.blocks(from, end).await?;
        metrics.download_micros = sync_rpc::elapsed(download_started);
        metrics.blocks = downloaded.len();
        metrics.block_bytes = downloaded.iter().map(Message::encoded_len).sum();
        let mut last_hash = String::new();
        let mut blocks = Vec::new();
        for block in downloaded {
            if blocks.len() >= 100 {
                return Err(Failure(
                    "invalid_blocks",
                    "The server returned too many blocks.",
                ));
            }
            if block.hash.len() != 32 || block.prev_hash.len() != 32 {
                return Err(Failure(
                    "invalid_blocks",
                    "The server returned an invalid block hash.",
                ));
            }
            last_hash = block
                .hash
                .iter()
                .rev()
                .map(|b| format!("{b:02x}"))
                .collect();
            blocks.push(block.encode_to_vec());
        }
        if blocks.len() != usize::try_from(end - from + 1).unwrap_or(0) {
            return Err(Failure(
                "invalid_blocks",
                "The server returned an incomplete block range.",
            ));
        }
        let scan_started = Instant::now();
        let summary = s
            .db
            .scan_compact_blocks(&tree.encode_to_vec(), &blocks)
            .map_err(db_error)?;
        completed_scan = Some(summary.fully_scanned_height);
        metrics.scan_micros = sync_rpc::elapsed(scan_started);
        s.db.set_native_metadata("last_hash", &last_hash)
            .map_err(db_error)?;
    }
    if let Some(txid) = s.db.native_metadata("last_submission").map_err(db_error)?
        && let Some(current) = s.db.native_metadata("submission_status").map_err(db_error)?
        && current != "submitted"
    {
        let detail = s.db.native_transaction_detail(&txid).map_err(db_error)?;
        let resolved = if detail.as_ref().is_some_and(|row| row.mined_height.is_some()) {
            Some("submitted")
        } else if let Some(expiry) = tex::saved_expiry(&s.db)? {
            reconcile_submission_expiry(&current, tip > expiry, Some(expiry), completed_scan, tip)
        } else {
            detail.and_then(|row| reconcile_submission_expiry(
                &current,
                row.expired_unmined,
                row.expiry_height,
                completed_scan,
                tip,
            ))
        };
        if let Some(resolved) = resolved {
            s.db.set_native_metadata("submission_status", resolved)
                .map_err(db_error)?;
            // Keep the order's original hash. Its existing rejected state also
            // covers a signed deposit proven to have expired without inclusion.
            let order_status = if resolved == "expired" { "rejected" } else { resolved };
            parity::update_swap_submission(s, &txid, order_status)?;
        }
    }

    // Observe every SQLite row mutation, not merely scanned height. Recovery/status
    // writes and failed prior persistence therefore still force a durable checkpoint.
    if s.persisted_changes != Some(s.db.native_change_count()) {
        persist_measured(s, metrics)?;
    }
    s.last_sync = Some(Instant::now());
    Ok(())
}

fn reconcile_submission_expiry(
    current: &str,
    expired_unmined: bool,
    expiry: Option<u32>,
    completed_scan: Option<u32>,
    tip: u32,
) -> Option<&'static str> {
    if completed_scan != Some(tip) {
        return None;
    }
    let expired = expired_unmined && expiry.is_some_and(|height| height != 0 && height < tip);
    match (current, expired) {
        ("submission_unknown", true) => Some("expired"),
        // A reorg can undo expiry evidence. The same saved transaction becomes uncertain again.
        ("expired", false) => Some("submission_unknown"),
        _ => None,
    }
}

async fn find_saved_transaction(
    client: &mut CompactTxStreamerClient<tonic::transport::Channel>,
    txid: &str,
    bytes: &[u8],
    mined_at_or_before: Option<u32>,
) -> Result<Option<SendResponse>> {
    let mut hash = (0..txid.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&txid[i..i + 2], 16))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(network_error)?;
    hash.reverse();
    Ok(client
        .get_transaction(TxFilter {
            block: None,
            index: 0,
            hash,
        })
        .await
        .ok()
        .map(|response| response.into_inner())
        .filter(|found| {
            found.data == bytes
                && found.height != u64::MAX
                && mined_at_or_before.is_none_or(|tip| (1..=u64::from(tip)).contains(&found.height))
        })
        .map(|_| SendResponse {
            error_code: 0,
            error_message: String::new(),
        }))
}

fn relay_saved(
    s: &mut Session, txid: &str, bytes: &[u8], retry: bool, check_first: bool, funding_deadline: Option<u64>,
) -> Result<SendResponse> {
    let network = s.network;
    let scanned = s.db.wallet_summary().map_err(db_error)?.map(|v| v.fully_scanned_height);
    runtime()?.block_on(async {
        tokio::time::timeout(NETWORK_TIMEOUT, async {
            let mut c = CompactTxStreamerClient::connect(session_endpoint(s)?)
                .await
                .map_err(network_error)?;
            let tip = verified_tip(network, &c).await?;
            reject_pre_nu8_rollback(network, scanned, tip)?;
            if let Err(stale) = verify_saved_transaction(network, tip, bytes) {
                if retry
                    && stale.0 == "transaction_stale"
                    && let Some(found) = find_saved_transaction(&mut c, txid, bytes, Some(tip)).await?
                {
                    return Ok(found);
                }
                return Err(stale);
            }
            // The first leg may already have been accepted before an interruption.
            if check_first && let Some(found) = find_saved_transaction(&mut c, txid, bytes, None).await? {
                return Ok(found);
            }
            // Endpoint connection/probing can consume the remaining quote window.
            intents_funding::check_broadcast_deadline(funding_deadline)?;
            let response = c
                .send_transaction(RawTransaction {
                    data: bytes.to_vec(),
                    height: 0,
                })
                .await
                .map_err(network_error)?
                .into_inner();
            if response.error_code != 0 && retry {
                // A prior timeout may have hidden successful acceptance. Check the exact
                // transaction bytes before interpreting an already-known/mined response.
                if let Some(found) = find_saved_transaction(&mut c, txid, bytes, None).await? {
                    return Ok(found);
                }
                return Err(Failure(
                    "submission_unknown",
                    "The saved transaction status is still unknown.",
                ));
            }
            Ok(response)
        })
        .await
        .map_err(network_error)?
    })
}

fn broadcast(s: &mut Session, txid: String, bytes: Vec<u8>, retry: bool) -> Result<Value> {
    // DB bytes and spent-note locks are already durable. The independent Intents
    // journal must also record this exact tx before a first broadcast or retry.
    intents_funding::record_before_broadcast(s, &txid)?;
    intents_funding::require_registered_private_funding(s, &txid)?;
    let funding_deadline = intents_funding::broadcast_deadline(s)?;
    intents_funding::check_broadcast_deadline(funding_deadline)?;
    let response = relay_saved(s, &txid, &bytes, retry, false, funding_deadline);
    let outcome = match &response {
        Ok(r) if r.error_code == 0 => "submitted",
        Ok(_) => "rejected",
        Err(_) => "submission_unknown",
    };
    s.db.set_native_metadata("submission_status", outcome)
        .map_err(db_error)?;
    parity::update_swap_submission(s, &txid, outcome)?;
    persist(s).map_err(|_|Failure("submission_unknown","The transaction was broadcast but its latest status could not be saved. Check activity before another payment."))?;
    match outcome {
        "submitted" => Ok(json!({"txid":txid,"status":"submitted"})),
        "rejected" => Err(Failure(
            "transaction_rejected",
            "The server rejected this transaction. The signed transaction is retained for inspection.",
        )),
        _ => match response {
            Err(error @ Failure("transaction_stale", _)) => Err(error),
            _ => Err(Failure(
                "submission_unknown",
                "Submission could not be confirmed. The transaction is saved; check activity before trying another payment.",
            )),
        },
    }
}
fn dispatch(r: &Request) -> Result<Value> {
    if matches!(r.operation.as_str(), "exportBackup" | "importBackup") {
        return backup::handle(r);
    }
    if r.operation == "capabilities" {
        return Ok(
            json!({"engine":"Zakura","apiVersion":1,"create":true,"restore":true,"sync":true,"send":true,"poolMigration":true,"transparentSync":true,"shielding":true,"sendMax":true,"paymentRequests":true,"rescan":true,"transactionDetails":true,"memoEnhancement":true,"multicoreProving":true,"maxProvingThreads":4}),
        );
    }
    if r.operation == "create" || r.operation == "import" {
        let n = network(r.network.as_deref())?;
        let generated = r.operation == "create";
        let words = if generated {
            let mut entropy = Zeroizing::new([0u8; 32]);
            OsRng.fill_bytes(entropy.as_mut());
            Zeroizing::new(
                Mnemonic::from_entropy(entropy.as_ref())
                    .map_err(vault_error)?
                    .to_string(),
            )
        } else {
            Zeroizing::new(
                r.mnemonic
                    .clone()
                    .ok_or(Failure("invalid_mnemonic", "Enter your recovery phrase."))?,
            )
        };
        let vault = RecoverySeedVault::from_mnemonic(&words, "").map_err(vault_error)?;
        let address = vault
            .zcash_account(n, 0)
            .map_err(vault_error)?
            .unified_address;
        let path = r.database_path.as_ref().map(PathBuf::from);
        if path.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err(Failure(
                "wallet_storage",
                "Use an absolute wallet storage path.",
            ));
        }
        let mut sessions = sessions()
            .lock()
            .map_err(|_| Failure("engine_unavailable", "Restart the wallet application."))?;
        if sessions.len() >= 4 {
            return Err(Failure(
                "session_limit",
                "Close another wallet session first.",
            ));
        }
        if path
            .as_ref()
            .is_some_and(|p| sessions.values().any(|s| s.path.as_ref() == Some(p)))
        {
            return Err(Failure("wallet_open", "This wallet is already open."));
        }
        let mut generation = 0;
        let mut db = if let Some(p) = path.as_ref().filter(|p| p.exists()) {
            if fs::symlink_metadata(p)
                .map_err(io_error)?
                .file_type()
                .is_symlink()
            {
                return Err(Failure(
                    "wallet_storage",
                    "Wallet storage must be a regular file.",
                ));
            }
            if fs::metadata(p).map_err(io_error)?.len() > 513 * 1024 * 1024 {
                return Err(Failure("wallet_storage", "Wallet snapshot is too large."));
            }
            let envelope = fs::read(p).map_err(io_error)?;
            let saved = vault
                .decrypt_zcash_database_snapshot(n, 0, &envelope)
                .map_err(vault_error)?;
            generation = saved.generation;
            BrowserWalletDb::restore(n, &saved.database).map_err(db_error)?
        } else {
            BrowserWalletDb::create(n).map_err(db_error)?
        };
        let stored_birthday = db.native_metadata("birthday").map_err(db_error)?;
        let birthday = if let Some(b) = stored_birthday {
            b.parse::<u32>().map_err(db_error)?
        } else if let Some(b) = r.birthday_height {
            b
        } else if generated {
            latest_tip(n)?.saturating_sub(100).max(activation(n))
        } else {
            activation(n)
        };
        if birthday < activation(n) {
            return Err(Failure(
                "invalid_birthday",
                "Birthday precedes shielded wallet activation.",
            ));
        }
        db.set_native_metadata("birthday", &birthday.to_string())
            .map_err(db_error)?;
        let id = token();
        let mut session = Session {
            vault,
            db,
            network: n,
            address: address.clone(),
            path,
            birthday,
            generation,
            tip: None,
            last_sync: None,
            proposal: None,
            buy_proposal: None,
            sepolia_proposal: None,
            buy_settlement_proposal: None,
            intents_proposal: None,
            bonsai_proposal: None,
            sync_connection: None,
            sync_metrics: None,
            persisted_changes: None,
        };
        persist(&mut session)?;
        sessions.insert(id.clone(), session);
        let mut result = json!({"sessionId":id,"address":address,"network":network_name(n),"birthdayHeight":birthday});
        if generated {
            // Capture both independent chain heights before the phrase can be exposed or funded.
            // A caller-supplied birthday is used by offline fixtures; never apply it to another chain.
            let mut birthdays = json!({network_name(n): birthday});
            if r.birthday_height.is_none() {
                let other = match n {
                    Network::Mainnet => Network::Testnet,
                    Network::Testnet => Network::Mainnet,
                };
                if let Ok(tip) = latest_tip(other) {
                    birthdays[network_name(other)] =
                        json!(tip.saturating_sub(100).max(activation(other)));
                }
            }
            result["networkBirthdays"] = birthdays;
            result["mnemonic"] = json!(words.as_str());
        }
        return Ok(result);
    }
    let id = r
        .session_id
        .as_ref()
        .ok_or(Failure("locked", "Unlock your wallet first."))?;
    let mut sessions = sessions()
        .lock()
        .map_err(|_| Failure("engine_unavailable", "Restart the wallet application."))?;
    if r.operation == "lock" {
        sessions.remove(id);
        return Ok(json!({"locked":true}));
    }
    if r.operation == "preflightRemoval" {
        let s = sessions
            .get(id)
            .ok_or(Failure("locked", "Unlock your wallet first."))?;
        return removal::preflight(s, &sessions);
    }
    let s = sessions
        .get_mut(id)
        .ok_or(Failure("locked", "Unlock your wallet first."))?;
    match r.operation.as_str() {
        "bonsaiStatus" | "bonsaiScan" | "bonsaiReview" | "bonsaiApprove" | "bonsaiCancel" | "bonsaiRetry" => bonsai::handle(r, s),
        "signConfidentialSessionProof"
        | "intentsSignerMetadata"
        | "readIntentsJournal"
        | "saveIntentsOrder"
        | "prepareIntentsTransfer"
        | "signIntentsOwnershipProof"
        | "authorizeIntentsTransfer"
        | "rejectIntentsTransfer"
        | "readIntentsAuthorization"
        | "removeIntentsJournal"
        | "removeIntentsOrder" => intents::handle(r, s),
        "exportIncomingViewingKey" => {
            let key = s
                .vault
                .export_zcash_incoming_viewing_key(s.network, 0)
                .map_err(vault_error)?;
            Ok(
                json!({"viewingKey":key,"network":network_name(s.network),"accountIndex":0,"keyType":"uivk"}),
            )
        }
        "status" | "address" => public_status(s),

        "buySettlementAddress"
        | "readBuySettlementAuthorization"
        | "prepareBuySettlement"
        | "authorizeBuySettlement"
        | "rejectBuySettlement" => buy_settlement::handle(r, s),
        "sepoliaTestAddress"
        | "prepareSepoliaTest"
        | "authorizeSepoliaTest"
        | "rejectSepoliaTest" => sepolia::handle(r, s),
        "prepareBuyAuthorization" | "authorizeBuy" | "readBuyAuthorization" => buy::handle(r, s),
        "sync" => sync(s),
        "proposeMigration"
        | "readAppData"
        | "writeAppData"
        | "configureEndpoint"
        | "setTransparentDiscovery"
        | "syncTransparent"
        | "proposeMax"
        | "proposeTexRefund"
        | "proposeShielding"
        | "transactionDetail"
        | "refreshMemos"
        | "rescan"
        | "parsePaymentRequest"
        | "buildPaymentRequest" => parity::handle(r, s),
        "proposeManual" | "proposeManualMax" => tex::propose(r, s),
        "scanTexRefunds" => tex::scan_refunds(r, s),
        "propose" => {
            if s.db
                .native_metadata("submission_status")
                .map_err(db_error)?
                .as_deref()
                == Some("submission_unknown")
            {
                return Err(Failure(
                    "submission_unknown",
                    "Resolve the saved transaction before preparing another payment.",
                ));
            }
            if s.path.is_none() {
                return Err(Failure(
                    "wallet_storage",
                    "Save this wallet before preparing a transfer.",
                ));
            }
            let state = public_status(s)?;
            if state["synchronized"] != true {
                return Err(Failure(
                    "sync_required",
                    "Finish syncing before preparing a transfer.",
                ));
            }
            let recipient = r
                .recipient
                .as_deref()
                .ok_or(Failure("invalid_recipient", "Enter a recipient address."))?;
            let amount = r.amount_zatoshis.filter(|a| *a > 0).ok_or(Failure(
                "invalid_amount",
                "Enter an amount greater than zero.",
            ))?;
            let proposal =
                s.db.propose_transfer(
                    recipient,
                    Some(amount),
                    r.memo.as_deref().map(str::as_bytes),
                )
                .map_err(|_| {
                    Failure(
                        "proposal_failed",
                        "Check the recipient, amount, memo and available balance.",
                    )
                })?;
            let review = BrowserWalletDb::transfer_review(&proposal);
            if review.destination_pool == "transparent" && r.allow_transparent != Some(true) {
                return Err(Failure(
                    "shielded_recipient_required",
                    "Confirm the public transparent-address disclosure before continuing.",
                ));
            }
            let id = token();
            let mut result = parity::transfer_review_json(&id, review);
            let context = parity::checked_proposal_context(r, s)?;
            intents_funding::validate_review(s, context.as_ref(), review)?;
            result["context"] = json!(context);
            s.proposal = Some(Proposal {
                id,
                value: ProposalValue::Transfer(proposal),
                created: Instant::now(),
                context,
            });
            Ok(result)
        }
        "retry" => {
            let txid = r.txid.as_deref().ok_or(Failure(
                "invalid_transaction",
                "Choose the saved transaction to retry.",
            ))?;
            if txid.len() != 64
                || !txid.bytes().all(|b| b.is_ascii_hexdigit())
                || s.db
                    .native_metadata("last_submission")
                    .map_err(db_error)?
                    .as_deref()
                    != Some(txid)
            {
                return Err(Failure(
                    "invalid_transaction",
                    "Only the saved submitted transaction can be retried.",
                ));
            }
            if s.db
                .native_metadata("submission_status")
                .map_err(db_error)?
                .as_deref()
                != Some("submission_unknown")
            {
                return Err(Failure(
                    "retry_not_needed",
                    "Only an unconfirmed submission can be retried.",
                ));
            }
            if let Some(pair) = tex::pending(&s.db)? {
                return tex::resume(s, pair);
            }
            let bytes = s.db.transaction_bytes(txid).map_err(db_error)?;
            broadcast(s, txid.to_owned(), bytes, true)
        }
        "submit" | "signConfidentialZcashFunding" => {
            let requested = r
                .proposal_id
                .as_ref()
                .ok_or(Failure("invalid_proposal", "Review a transfer first."))?;
            let p = s
                .proposal
                .take()
                .ok_or(Failure("invalid_proposal", "Review a transfer first."))?;
            if &p.id != requested || p.created.elapsed() > PROPOSAL_TTL {
                return Err(Failure(
                    "expired_proposal",
                    "Prepare and review the transfer again.",
                ));
            }
            let private_funding = p.context.as_ref().is_some_and(|context| {
                context["kind"] == "intents_funding" && context["ledger"] == "confidential"
            });
            if (r.operation == "signConfidentialZcashFunding") != private_funding {
                return Err(Failure(
                    "invalid_context",
                    "Review this Intents funding request again.",
                ));
            }
            parity::check_context(p.context.as_ref())?;
            if let Some(context) = p.context.as_ref() {
                parity::check_unused_context(s, context)?;
            }
            s.last_sync = None; // Revalidate immediately before authorizing, including same-height reorgs.
            let current_tip = latest_tip_at(s.network, &session_endpoint(s)?)?;
            supported_branch(s.network, current_tip.checked_add(1).ok_or_else(|| network_error(()))?)?;
            if s.tip != Some(current_tip) {
                return Err(Failure(
                    "sync_required",
                    "The chain advanced. Sync and review this transfer again.",
                ));
            }
            if s.db
                .native_metadata("last_hash")
                .map_err(db_error)?
                .as_deref()
                != Some(checkpoint_hash(s.network, current_tip, &session_endpoint(s)?)?.as_str())
            {
                return Err(Failure(
                    "sync_required",
                    "The chain changed. Sync and review this transfer again.",
                ));
            }
            if s.db.native_metadata("submission_status").map_err(db_error)?.as_deref() == Some("submission_unknown") {
                return Err(Failure("submission_unknown", "Resolve the saved transaction before another payment."));
            }
            if let ProposalValue::Transfer(value) = &p.value
                && BrowserWalletDb::transfer_review(value).second_fee_zatoshis.is_some()
            {
                if p.context.is_some() || r.operation != "submit" {
                    return Err(Failure("invalid_context", "Exchange transfers require manual review."));
                }
                return tex::submit(s, value, current_tip);
            }
            // Hold the account journal lock through proof and both durable
            // commits. A second app process cannot authorize another tx for the
            // same funding operation while this one is being signed.
            let (pczt, shielding, mut funding_guard) = match &p.value {
                ProposalValue::IronwoodBonsai(value) => {
                    if p.context.is_some() || r.operation != "submit" {
                        return Err(Failure("invalid_context", "Choose the funding source in Send."));
                    }
                    let tx = tex::sign_bonsai(s, value, current_tip)?;
                    return broadcast(s, tx.txid, tx.raw_transaction, false);
                }
                ProposalValue::Transfer(value) => {
                    let guard = intents_funding::lock_for_submission(
                        s,
                        p.context.as_ref(),
                        BrowserWalletDb::transfer_review(value),
                    )?;
                    (s.db.create_transfer_pczt(value).map_err(db_error)?, None, guard)
                }
                ProposalValue::Shielding(value) => {
                    if p.context
                        .as_ref()
                        .is_some_and(|value| value["kind"] == "intents_funding")
                    {
                        return Err(Failure(
                            "invalid_context",
                            "Intents funding requires a reviewed shielded transfer.",
                        ));
                    }
                    (s.db.create_shielding_pczt(value).map_err(db_error)?, Some(value), None)
                }
            };
            let target = next_block_height(current_tip)?;
            // ZIP 219. Only the full proposal still has the note openings needed
            // to distinguish dummy Orchard/Ironwood actions from outside spends.
            validate_pczt_for_target(
                &s.network.consensus_parameters(),
                BlockHeight::from_u32(target),
                &pczt,
            )
            .map_err(|_| STALE_TRANSACTION)?;
            verify_transaction_epoch(
                s.network,
                target,
                *pczt.global().consensus_branch_id(),
                *pczt.global().expiry_height(),
            )?;
            let authorized = match shielding {
                Some(value) => s.db
                    .authorize_shielding_pczt(value, &s.vault, pczt)
                    .map_err(db_error)?,
                None => s.vault
                    .authorize_zcash_pczt(s.network, 0, pczt)
                    .map_err(vault_error)?,
            };
            let proven = BrowserWalletDb::prove_transfer(authorized).map_err(|_| {
                Failure(
                    "proving_failed",
                    "The shielded proof could not be built. No transaction was broadcast.",
                )
            })?;
            parity::check_context(p.context.as_ref())?;
            let tx = s.db.store_authorized_transfer(proven).map_err(db_error)?;
            s.db.set_native_metadata(tex::KEY, "").map_err(db_error)?;
            s.db.set_native_metadata("last_submission", &tx.txid)
                .map_err(db_error)?;
            s.db.set_native_metadata("submission_status", "submission_unknown")
                .map_err(db_error)?;
            s.db.set_native_metadata("submission_context", &json!(p.context).to_string())
                .map_err(db_error)?;
            parity::record_swap_submission(s, p.context.as_ref(), &tx.txid)?;
            // Persist signed transaction and spent-note locks before any network broadcast.
            persist(s)?;
            if let (Some(guard), Some(context)) = (funding_guard.as_mut(), p.context.as_ref()) {
                intents_funding::record_locked(s, context, &tx.txid, guard)?;
            }
            drop(funding_guard);
            if private_funding {
                return Ok(json!({"txid":tx.txid,"status":"awaiting_registration"}));
            }
            broadcast(s, tx.txid, tx.raw_transaction, false)
        }
        _ => Err(Failure(
            "unsupported_operation",
            "This wallet operation is not supported.",
        )),
    }
}
/// Application-only JSON dispatcher. Recovery words must never be logged.
pub fn call_json(input: &str) -> String {
    if input.len() > INPUT_LIMIT {
        return json!({"ok":false,"error":{"code":"invalid_request","message":"Request is too large."}}).to_string();
    }
    let mut response = match serde_json::from_str::<Request>(input) {
        Ok(r) => match dispatch(&r) {
            Ok(v) => json!({"ok":true,"result":v}),
            Err(Failure(code, message)) => {
                json!({"ok":false,"error":{"code":code,"message":message}})
            }
        },
        Err(_) => {
            json!({"ok":false,"error":{"code":"invalid_request","message":"Invalid wallet request."}})
        }
    };
    let encoded = response.to_string();
    fn wipe(value: &mut Value) {
        match value {
            Value::String(s) => s.zeroize(),
            Value::Array(v) => v.iter_mut().for_each(wipe),
            Value::Object(v) => v.values_mut().for_each(wipe),
            _ => {}
        }
    }
    wipe(&mut response);
    encoded
}
/// # Safety
/// `request_json` must point to valid NUL-terminated UTF-8 for this call's duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zucchini_native_call(request_json: *const c_char) -> *mut c_char {
    let result=std::panic::catch_unwind(||{
        if request_json.is_null(){return call_json("");}
        let input=unsafe{CStr::from_ptr(request_json)};
        match input.to_str(){Ok(s)=>call_json(s),Err(_)=>call_json("")}
    }).unwrap_or_else(|_|json!({"ok":false,"error":{"code":"engine_unavailable","message":"Restart the wallet application."}}).to_string());
    CString::new(result).expect("JSON escapes NUL").into_raw()
}
/// # Safety
/// `response_json` must be a pointer returned by zucchini_native_call, freed exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zucchini_native_free(response_json: *mut c_char) {
    if !response_json.is_null() {
        let owned = unsafe { CString::from_raw(response_json) };
        let mut bytes = owned.into_bytes_with_nul();
        bytes.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    fn call(v: Value) -> Value {
        serde_json::from_str(&call_json(&v.to_string())).unwrap()
    }
    fn close(v: &Value) {
        call(json!({"operation":"lock","sessionId":v["result"]["sessionId"]}));
    }
    #[test]
    fn consensus_mismatch_is_rejected() {
        let mut info = LightdInfo {
            block_height: 4_134_001,
            consensus_branch_id: format!("{:08x}", Network::Testnet.consensus_branch_id(4_134_001)),
            sapling_activation_height: 280_000,
            ..LightdInfo::default()
        };
        assert!(validate_server_info(Network::Testnet, &info).is_ok());
        info.consensus_branch_id = "ffffffff".into();
        assert_eq!(
            validate_server_info(Network::Testnet, &info)
                .err()
                .unwrap()
                .0,
            "unsupported_consensus"
        );
    }
    #[test]
    fn server_consensus_is_network_and_activation_bound() {
        for (network, height, branch, sapling) in [
            (Network::Testnet, 4_465_025, 0x37a5_165b_u32, 280_000),
            (Network::Testnet, 4_465_026, 0x7719_0ad9, 280_000),
            (Network::Testnet, 4_600_000, 0x7719_0ad9, 280_000),
            (Network::Mainnet, 3_543_404, 0x37a5_165b, 419_200),
            (Network::Mainnet, 3_543_405, 0x7719_0ad9, 419_200),
            (Network::Mainnet, 3_543_406, 0x7719_0ad9, 419_200),
            (Network::Mainnet, 3_684_999, 0x7719_0ad9, 419_200),
            (Network::Mainnet, 3_685_000, 0x42e1_3092, 419_200),
            (Network::Mainnet, 3_685_001, 0x42e1_3092, 419_200),
            (Network::Testnet, 4_725_999, 0x7719_0ad9, 280_000),
            (Network::Testnet, 4_726_000, 0x42e1_3092, 280_000),
        ] {
            let mut info = LightdInfo {
                block_height: height,
                consensus_branch_id: format!("{branch:08x}"),
                sapling_activation_height: sapling,
                ..LightdInfo::default()
            };
            assert!(validate_server_info(network, &info).is_ok());
            info.consensus_branch_id = format!("{:08x}", branch ^ 1);
            assert_eq!(
                validate_server_info(network, &info).err().unwrap().0,
                "unsupported_consensus"
            );
        }
    }

    #[test]
    fn signing_uses_the_next_blocks_consensus_and_expiry() {
        const ACTIVATION: u32 = 3_543_405;
        const IRONWOOD: u32 = 0x37a5_165b;
        const NU7: u32 = 0x7719_0ad9;
        let network = Network::Mainnet;

        let next = next_block_height(ACTIVATION - 2).unwrap();
        assert!(verify_transaction_epoch(network, next, IRONWOOD, ACTIVATION - 1).is_ok());
        assert!(verify_transaction_epoch(network, next, NU7, ACTIVATION + 120).is_err());
        let next = next_block_height(ACTIVATION - 1).unwrap();
        assert!(verify_transaction_epoch(network, next, NU7, ACTIVATION + 120).is_ok());
        assert_eq!(
            verify_transaction_epoch(network, next, IRONWOOD, ACTIVATION + 10)
                .unwrap_err().0,
            "transaction_stale"
        );
        let next = next_block_height(ACTIVATION).unwrap();
        assert!(verify_transaction_epoch(network, next, NU7, ACTIVATION + 120).is_ok());
        assert_eq!(
            verify_transaction_epoch(network, next, NU7, ACTIVATION).unwrap_err().0,
            "transaction_stale"
        );
        assert!(next_block_height(u32::MAX).is_err());
    }

    #[test]
    fn nu8_mainnet_rechecks_an_unexpired_saved_transaction_at_the_next_block() {
        use zcash_primitives::transaction::{Authorized, TransactionData, TxVersion};
        let network = Network::Mainnet;
        let bytes = |branch: BranchId, expiry| {
            let transaction = TransactionData::<Authorized>::from_parts(
                TxVersion::V6, branch, 0, BlockHeight::from_u32(expiry), None, None, None, None,
            ).freeze().unwrap();
            let mut raw = Vec::new();
            transaction.write(&mut raw).unwrap();
            raw
        };
        let activation = 3_685_000;
        let old = bytes(BranchId::Nu7, activation + 120);
        let new = bytes(BranchId::Nu8, activation + 120);
        let expired = bytes(BranchId::Nu8, activation);
        assert!(verify_saved_transaction(network, activation - 2, &old).is_ok());
        assert_eq!(verify_saved_transaction(network, activation - 2, &new).unwrap_err().0, "transaction_stale");
        assert_eq!(verify_saved_transaction(network, activation - 1, &old).unwrap_err().0, "transaction_stale");
        assert!(verify_saved_transaction(network, activation - 1, &new).is_ok());
        assert!(verify_saved_transaction(network, activation, &new).is_ok());
        assert_eq!(verify_saved_transaction(network, activation, &expired).unwrap_err().0, "transaction_stale");
    }

    #[test]
    fn saved_ironwood_bytes_remain_readable_but_are_blocked_from_nu7_resubmission() {
        let bytes = include_bytes!("../tests/fixtures/native-alpha24/testnet-pending.tx");
        let branch = BranchId::try_from(0x37a5_165b).unwrap();
        let tx = Transaction::read(bytes.as_slice(), branch).unwrap();
        assert_eq!(tx.consensus_branch_id(), branch);
        let expiry: u32 = tx.expiry_height().into();
        assert!(verify_saved_transaction(Network::Testnet, expiry - 1, bytes).is_ok());
        assert_eq!(
            verify_saved_transaction(Network::Testnet, 4_465_025, bytes).unwrap_err().0,
            "transaction_stale"
        );
        assert!(verify_saved_transaction(Network::Testnet, expiry - 1, &bytes[..32]).is_err());
    }

    #[test]
    fn ambiguity_clears_only_after_a_complete_scan_proves_the_exact_tx_expired() {
        let reconcile = reconcile_submission_expiry;
        let expiry = Some(3_543_405);
        assert_eq!(reconcile("submission_unknown", true, expiry, Some(3_543_405), 3_543_406), None);
        assert_eq!(reconcile("submission_unknown", true, expiry, Some(3_543_405), 3_543_405), None);
        assert_eq!(reconcile("submission_unknown", false, expiry, Some(3_543_406), 3_543_406), None);
        assert_eq!(reconcile("submission_unknown", true, expiry, Some(3_543_406), 3_543_406), Some("expired"));
        assert_eq!(reconcile("expired", false, expiry, Some(3_543_404), 3_543_404), Some("submission_unknown"));
        assert_eq!(reconcile("rejected", true, expiry, Some(3_543_406), 3_543_406), None);
    }

    #[test]
    fn submission_state_survives_authenticated_reopen() {
        let _test_sessions = session_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending.zdb");
        let request =
            json!({"operation":"import","network":"testnet","mnemonic":WORDS,"databasePath":path});
        let opened = call(request.clone());
        assert_eq!(opened["ok"], true);
        let id = opened["result"]["sessionId"].as_str().unwrap();
        {
            let mut all = sessions().lock().unwrap();
            let session = all.get_mut(id).unwrap();
            session
                .db
                .set_native_metadata("last_submission", &"12".repeat(32))
                .unwrap();
            session
                .db
                .set_native_metadata("submission_status", "submission_unknown")
                .unwrap();
            persist(session).ok().unwrap();
        }
        close(&opened);
        let reopened = call(request);
        assert_eq!(reopened["ok"], true);
        let status =
            call(json!({"operation":"status","sessionId":reopened["result"]["sessionId"]}));
        assert_eq!(
            status["result"]["lastSubmissionStatus"],
            "submission_unknown"
        );
        assert_eq!(status["result"]["lastSubmissionTxid"], "12".repeat(32));
        assert_eq!(
            call(
                json!({"operation":"retry","sessionId":reopened["result"]["sessionId"],"txid":"34".repeat(32)})
            )["error"]["code"],
            "invalid_transaction"
        );
        close(&reopened);
    }
    #[test]
    fn rejects_malformed_secret_without_echo() {
        let r = call(
            json!({"operation":"import","network":"testnet","mnemonic":"private invalid secret"}),
        );
        assert_eq!(r["ok"], false);
        assert!(!r.to_string().contains("private invalid"));
        assert_eq!(
            call(json!({"operation":"rawSign","privateKey":"secret"}))["ok"],
            false
        );
    }
    #[test]
    fn encrypted_restore_and_lock() {
        let _test_sessions = session_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallet.zdb");
        let request = json!({"operation":"import","network":"testnet","mnemonic":WORDS,"databasePath":path,"birthdayHeight":2_000_000});
        let opened = call(request.clone());
        assert_eq!(opened["ok"], true, "{opened}");
        let status = call(json!({"operation":"status","sessionId":opened["result"]["sessionId"]}));
        assert_eq!(status["ok"], true, "{status}");
        assert!(status["result"]["spendableZatoshis"].is_null());
        assert_eq!(status["result"]["synchronized"], false);
        assert_eq!(call(request.clone())["error"]["code"], "wallet_open");
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(WORDS.len()).any(|v| v == WORDS.as_bytes()));
        assert!(!bytes.windows(15).any(|v| v == b"SQLite format 3"));
        close(&opened);
        assert_eq!(
            call(json!({"operation":"status","sessionId":opened["result"]["sessionId"]}))["error"]
                ["code"],
            "locked"
        );
        let reopened = call(request.clone());
        assert_eq!(reopened["ok"], true, "{reopened}");
        assert_eq!(reopened["result"]["address"], opened["result"]["address"]);
        assert_eq!(reopened["result"]["birthdayHeight"], 2_000_000);
        close(&reopened);
        let mut damaged = fs::read(&path).unwrap();
        let end = damaged.len() - 1;
        damaged[end] ^= 1;
        fs::write(&path, damaged).unwrap();
        assert_eq!(call(request)["error"]["code"], "wallet_authentication");
    }
    #[test]
    fn recovered_wallet_starts_at_activation_and_cannot_send_unsynced() {
        let _test_sessions = session_test_guard();
        let opened = call(json!({"operation":"import","network":"mainnet","mnemonic":WORDS}));
        assert_eq!(opened["ok"], true, "{opened}");
        assert_eq!(opened["result"]["birthdayHeight"], 419_200);
        assert_eq!(
            call(
                json!({"operation":"submit","sessionId":opened["result"]["sessionId"],"proposalId":"invented"})
            )["error"]["code"],
            "invalid_proposal"
        );
        close(&opened);
    }
    #[test]
    fn generated_phrase_has_valid_checksum_and_network_address() {
        let _test_sessions = session_test_guard();
        let created =
            call(json!({"operation":"create","network":"testnet","birthdayHeight":2_000_000}));
        assert_eq!(created["ok"], true, "{created}");
        assert_eq!(
            created["result"]["mnemonic"]
                .as_str()
                .unwrap()
                .split_whitespace()
                .count(),
            24
        );
        assert!(Mnemonic::parse(created["result"]["mnemonic"].as_str().unwrap()).is_ok());
        assert_eq!(created["result"]["networkBirthdays"]["testnet"], 2_000_000);
        assert!(created["result"]["networkBirthdays"]["mainnet"].is_null());
        assert!(
            created["result"]["address"]
                .as_str()
                .unwrap()
                .starts_with("utest1")
        );
        close(&created);
    }
    #[test]
    fn activation_checkpoint_preserves_first_block_and_rejects_other_heights() {
        use zcash_client_backend::proto::compact_formats::CompactBlock;
        for n in [Network::Mainnet, Network::Testnet] {
            let mut block = CompactBlock {
                height: u64::from(activation(n)),
                hash: vec![1; 32],
                prev_hash: (0..32).collect(),
                ..CompactBlock::default()
            };
            let tree = activation_checkpoint(n, &block).unwrap();
            assert_eq!(tree.height + 1, block.height);
            assert_eq!(
                tree.hash,
                "1f1e1d1c1b1a191817161514131211100f0e0d0c0b0a09080706050403020100"
            );
            assert_eq!(tree.sapling_tree().unwrap().size(), 0);
            assert!(tree.to_chain_state().is_ok());
            block.height += 1;
            assert!(activation_checkpoint(n, &block).is_err());
            block.height -= 1;
            block.prev_hash.pop();
            assert!(activation_checkpoint(n, &block).is_err());
        }
    }
    #[test]
    #[ignore = "Read-only live creation birthdays on both networks; no funds sent"]
    fn live_creation_birthdays_survive_cross_network_reopen() {
        let _test_sessions = session_test_guard();
        let created = call(json!({"operation":"create", "network":"testnet"}));
        assert_eq!(created["ok"], true, "{}", created["error"]);
        let dir = tempfile::tempdir().unwrap();
        for n in [Network::Mainnet, Network::Testnet] {
            let name = network_name(n);
            let height = created["result"]["networkBirthdays"][name]
                .as_u64()
                .expect("Both servers must supply their own birthday");
            assert!(height > u64::from(activation(n)));
            let path = dir.path().join(format!("{name}.wallet"));
            let opened = call(
                json!({"operation":"import", "network":name, "mnemonic":created["result"]["mnemonic"], "databasePath":path, "birthdayHeight":height}),
            );
            assert_eq!(opened["ok"], true, "{}", opened["error"]);
            close(&opened);
            let reopened = call(
                json!({"operation":"import", "network":name, "mnemonic":created["result"]["mnemonic"], "databasePath":path}),
            );
            assert_eq!(reopened["ok"], true, "{}", reopened["error"]);
            assert_eq!(reopened["result"]["birthdayHeight"], height);
            close(&reopened);
        }
        close(&created);
    }
    #[test]
    #[ignore = "Read-only live testnet recovery scan; no funds sent"]
    fn live_testnet_recovery_from_activation() {
        let _test_sessions = session_test_guard();
        let opened = call(json!({"operation":"import", "network":"testnet", "mnemonic":WORDS}));
        assert_eq!(opened["ok"], true, "{}", opened["error"]);
        assert_eq!(
            opened["result"]["birthdayHeight"],
            activation(Network::Testnet)
        );
        for batch in 1..=2 {
            let synced =
                call(json!({"operation":"sync", "sessionId":opened["result"]["sessionId"]}));
            assert_eq!(synced["ok"], true, "{synced}");
            assert_eq!(
                synced["result"]["syncedHeight"],
                activation(Network::Testnet) + batch * 100 - 1
            );
            assert_eq!(synced["result"]["synchronized"], false);
        }
        close(&opened);
    }
    #[test]
    #[ignore = "Read-only real NU7 activation boundary scan and encrypted reopen; no broadcast"]
    fn live_testnet_nu7_activation_scan_and_reopen() {
        let _test_sessions = session_test_guard();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nu7-boundary.zdb");
        let request = json!({"operation":"import", "network":"testnet", "mnemonic":WORDS,
            "databasePath":path,"birthdayHeight":4_465_020});
        let opened = call(request.clone());
        assert_eq!(opened["ok"], true, "{}", opened["error"]);
        let synced = call(json!({"operation":"sync","sessionId":opened["result"]["sessionId"]}));
        assert_eq!(synced["ok"], true, "{}", synced["error"]);
        assert_eq!(synced["result"]["syncedHeight"], 4_465_119);
        assert_eq!(synced["result"]["synchronized"], false);
        close(&opened);
        let reopened = call(request);
        assert_eq!(reopened["ok"], true, "{}", reopened["error"]);
        let status =
            call(json!({"operation":"status","sessionId":reopened["result"]["sessionId"]}));
        assert_eq!(status["result"]["syncedHeight"], 4_465_119);
        assert_eq!(status["result"]["birthdayHeight"], 4_465_020);
        close(&reopened);
    }

    #[test]
    #[ignore = "Read-only live testnet network scan; no funds sent"]
    fn live_testnet_scan_and_reopen() {
        let _test_sessions = session_test_guard();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("testnet.zdb");
        let created = call(json!({"operation":"create","network":"testnet","databasePath":path}));
        assert_eq!(
            created["ok"], true,
            "Live create failed: {}",
            created["error"]
        );
        let id = created["result"]["sessionId"].clone();
        for _ in 0..3 {
            let synced = call(json!({"operation":"sync","sessionId":id}));
            assert_eq!(synced["ok"], true, "{synced}");
            if synced["result"]["synchronized"] == true {
                break;
            }
        }
        let status = call(json!({"operation":"status","sessionId":id}));
        assert_eq!(status["result"]["synchronized"], true, "{status}");
        assert_eq!(status["result"]["spendableZatoshis"], 0);
        close(&created);
        let reopened = call(
            json!({"operation":"import","network":"testnet","mnemonic":created["result"]["mnemonic"],"databasePath":path}),
        );
        assert_eq!(reopened["ok"], true, "{}", reopened["error"]);
        assert_eq!(
            reopened["result"]["birthdayHeight"],
            created["result"]["birthdayHeight"]
        );
        close(&reopened);
    }
}

//! Offline sync fixtures: no user profile, server, secrets, or financial broadcasts.
use super::*;
use std::cell::Cell;
use zcash_client_backend::proto::compact_formats::{ChainMetadata, CompactBlock};

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct Chain {
    network: Network,
    tip: Cell<u32>,
    info_height: Cell<Option<u32>>,
    info_calls: Cell<usize>,
    tip_calls: Cell<usize>,
    tree_calls: Cell<usize>,
    range_calls: Cell<usize>,
    fork: Cell<bool>,
    canonical_nu8: Cell<bool>,
    canonical_rc1: Cell<bool>,
    live: Cell<bool>,
    missing_tree: Cell<Option<u32>>,
    incomplete: Cell<bool>,
    wrong_network: Cell<bool>,
    delay: Duration,
}
impl Chain {
    fn new(tip: u32) -> Self {
        Self {
            network: Network::Testnet,
            tip: Cell::new(tip),
            info_height: Cell::new(None),
            info_calls: Cell::new(0),
            tip_calls: Cell::new(0),
            tree_calls: Cell::new(0),
            range_calls: Cell::new(0),
            fork: Cell::new(false),
            canonical_nu8: Cell::new(false),
            canonical_rc1: Cell::new(false),
            live: Cell::new(false),
            missing_tree: Cell::new(None),
            incomplete: Cell::new(false),
            wrong_network: Cell::new(false),
            delay: Duration::ZERO,
        }
    }
    fn hash(&self, height: u32) -> Vec<u8> {
        let mut bytes = vec![0; 32];
        bytes[..4].copy_from_slice(&height.to_le_bytes());
        if self.canonical_rc1.get() && height == sync_rpc::NU8_RC1_HEIGHT {
            return sync_rpc::NU8_RC1_BLOCK.as_bytes().chunks_exact(2).rev()
                .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap()).collect();
        }
        if self.canonical_rc1.get() && height > sync_rpc::NU8_RC1_HEIGHT {
            bytes[10] = 1;
        }
        if self.canonical_nu8.get() && height == NU8_TESTNET_HEIGHT {
            return sync_rpc::NU8_TESTNET_BLOCK.as_bytes().chunks_exact(2).rev()
                .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap()).collect();
        }
        if self.canonical_nu8.get() && height > NU8_TESTNET_HEIGHT {
            bytes[9] = 1;
        }
        if self.fork.get() && height >= 280_000 {
            bytes[8] = 1;
        }
        bytes
    }
    fn tree_at(&self, height: u32) -> TreeState {
        TreeState {
            network: if self.network == Network::Mainnet { "main" } else { "test" }.into(),
            height: u64::from(height),
            hash: self
                .hash(height)
                .iter()
                .rev()
                .map(|v| format!("{v:02x}"))
                .collect(),
            ..TreeState::default()
        }
    }
}
impl sync_rpc::Source for Chain {
    fn minimum_testnet_height(&self) -> u32 {
        if self.live.get() { sync_rpc::NU8_RC1_HEIGHT } else { 0 }
    }

    async fn info(&self) -> Result<LightdInfo> {
        self.info_calls.set(self.info_calls.get() + 1);
        tokio::time::sleep(self.delay).await;
        let info_height = self.info_height.get().unwrap_or_else(|| self.tip.get());
        Ok(LightdInfo {
            chain_name: if (self.network == Network::Mainnet) != self.wrong_network.get() {
                "main"
            } else {
                "test"
            }
            .into(),
            block_height: u64::from(info_height),
            consensus_branch_id: format!(
                "{:08x}",
                self.network.consensus_branch_id(info_height)
            ),
            sapling_activation_height: u64::from(activation(self.network)),
            ..LightdInfo::default()
        })
    }
    async fn tip(&self) -> Result<u32> {
        self.tip_calls.set(self.tip_calls.get() + 1);
        tokio::time::sleep(self.delay).await;
        Ok(self.tip.get())
    }
    async fn tree(&self, _: Network, height: u32) -> Result<TreeState> {
        self.tree_calls.set(self.tree_calls.get() + 1);
        tokio::time::sleep(self.delay).await;
        if self.missing_tree.get() == Some(height) {
            return Err(Failure("rpc_unavailable", "Checkpoint unavailable."));
        }
        Ok(self.tree_at(height))
    }
    async fn blocks(&self, from: u32, end: u32) -> Result<Vec<CompactBlock>> {
        self.range_calls.set(self.range_calls.get() + 1);
        tokio::time::sleep(self.delay).await;
        let end = if self.incomplete.get() { end - 1 } else { end };
        Ok((from..=end)
            .map(|h| CompactBlock {
                height: u64::from(h),
                hash: self.hash(h),
                prev_hash: self.hash(h - 1),
                chain_metadata: Some(ChainMetadata::default()),
                ..CompactBlock::default()
            })
            .collect())
    }
}
fn wallet(path: PathBuf) -> Session {
    wallet_at(path, Network::Testnet, 280_000)
}
fn wallet_at(path: PathBuf, network: Network, birthday: u32) -> Session {
    let vault = RecoverySeedVault::from_mnemonic(WORDS, "").unwrap();
    let address = vault
        .zcash_account(network, 0)
        .unwrap()
        .unified_address;
    let mut db = BrowserWalletDb::create(network).unwrap();
    db.set_native_metadata("birthday", &birthday.to_string()).unwrap();
    let mut s = Session {
        vault,
        db,
        network,
        address,
        path: Some(path),
        birthday,
        generation: 0,
        tip: None,
        last_sync: None,
        proposal: None,
        bonsai_proposal: None,
        buy_proposal: None,
        sepolia_proposal: None,
        buy_settlement_proposal: None,
        intents_proposal: None,
        sync_connection: None,
        sync_metrics: None,
        persisted_changes: None,
    };
    persist(&mut s).unwrap();
    s
}
fn cycle(
    s: &mut Session,
    source: &Chain,
    identity: &mut Option<sync_rpc::Identity>,
) -> Result<sync_rpc::Metrics> {
    let mut metrics = sync_rpc::Metrics::default();
    let started = Instant::now();
    runtime()?.block_on(sync_connected(s, source, identity, &mut metrics))?;
    metrics.total_micros = sync_rpc::elapsed(started);
    Ok(metrics)
}

#[test]
fn mainnet_nu8_sync_refreshes_identity_and_preserves_wallet_across_activation() {
    const H: u32 = 3_685_000;
    let network = Network::Mainnet;
    let mut source = Chain::new(H - 1);
    source.network = network;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mainnet.wallet");
    let mut session = wallet_at(path.clone(), network, H - 2);
    let mut identity = None;
    let read_tip = || runtime().unwrap().block_on(verified_tip(network, &source));
    assert_eq!(read_tip().unwrap(), H - 1);
    assert_eq!(cycle(&mut session, &source, &mut identity).unwrap().blocks, 2);
    let encrypted = fs::read(&path).unwrap();
    source.info_height.set(Some(H - 1));
    source.tip.set(H);
    assert_eq!(read_tip().unwrap_err().0, "sync_required");
    assert_eq!(cycle(&mut session, &source, &mut identity).err().unwrap().0, "unsupported_consensus");
    assert_eq!(fs::read(&path).unwrap(), encrypted);
    source.info_height.set(None);
    assert_eq!(read_tip().unwrap(), H);
    let boundary = cycle(&mut session, &source, &mut identity).unwrap();
    assert_eq!(boundary.blocks, 1);
    assert!(!boundary.identity_reused);
    source.tip.set(H + 1);
    assert_eq!(cycle(&mut session, &source, &mut identity).unwrap().blocks, 1);
    let latest = fs::read(&path).unwrap();
    source.tip.set(H - 1);
    assert_eq!(cycle(&mut session, &source, &mut identity).err().unwrap().0, "sync_required");
    assert_eq!(session.tip, Some(H + 1));
    assert_eq!(fs::read(&path).unwrap(), latest);
    let saved = session.vault.decrypt_zcash_database_snapshot(network, 0, &latest).unwrap();
    let mut restored = BrowserWalletDb::restore(network, &saved.database).unwrap();
    assert_eq!(restored.wallet_summary().unwrap().unwrap().fully_scanned_height, H + 1);
    assert_eq!(restored.native_metadata("birthday").unwrap().as_deref(), Some("3684998"));
    assert_eq!(restored.native_metadata("nu8_testnet_checkpoint").unwrap(), None);
}

#[test]
fn signing_tip_refresh_rejects_rpc_reads_that_straddle_activation() {
    const ACTIVATION: u32 = 4_465_026;
    let source = Chain::new(ACTIVATION - 1);
    let read_tip = || runtime().unwrap().block_on(verified_tip(Network::Testnet, &source));
    assert_eq!(read_tip().unwrap(), ACTIVATION - 1);
    source.info_height.set(Some(ACTIVATION - 1));
    source.tip.set(ACTIVATION);
    assert_eq!(read_tip().unwrap_err().0, "sync_required");
    source.info_height.set(None);
    assert_eq!(read_tip().unwrap(), ACTIVATION);
}

#[test]
fn caught_up_sync_keeps_fresh_tip_and_reorg_check_without_rewriting_database() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = wallet(dir.path().join("public.wallet"));
    let source = Chain::new(280_249);
    let mut identity = None;
    for expected in [100, 100, 50] {
        let metrics = cycle(&mut s, &source, &mut identity).unwrap();
        assert_eq!(metrics.blocks, expected);
        assert!(metrics.persisted && metrics.encrypted_bytes > 0);
    }
    let saved = fs::read(s.path.as_ref().unwrap()).unwrap();
    let generation = s.generation;
    let metrics = cycle(&mut s, &source, &mut identity).unwrap();
    assert!(!metrics.persisted);
    assert_eq!((metrics.snapshot_bytes, metrics.encrypted_bytes), (0, 0));
    assert_eq!(s.generation, generation);
    assert_eq!(saved, fs::read(s.path.as_ref().unwrap()).unwrap());
    assert_eq!(
        (
            source.info_calls.get(),
            source.tip_calls.get(),
            source.tree_calls.get(),
            source.range_calls.get()
        ),
        (1, 4, 4, 3)
    );
    assert_eq!(
        s.db.wallet_summary().unwrap().unwrap().fully_scanned_height,
        280_249
    );
    assert_eq!(s.birthday, 280_000);
}

#[test]
fn identity_expiration_and_consensus_boundary_force_validation() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = wallet(dir.path().join("public.wallet"));
    let source = Chain::new(280_000);
    let mut identity = None;
    cycle(&mut s, &source, &mut identity).unwrap();
    assert!(
        !identity
            .as_ref()
            .unwrap()
            .fresh_for(Network::Testnet, 4_465_020)
    );
    identity.as_mut().unwrap().checked_at = Instant::now() - Duration::from_secs(16);
    source.wrong_network.set(true);
    assert_eq!(
        cycle(&mut s, &source, &mut identity).err().unwrap().0,
        "network_mismatch"
    );
    assert!(s.last_sync.is_none());
    assert_eq!(source.info_calls.get(), 2);
}

#[test]
fn reorg_is_durably_rewound_even_when_preceding_poll_was_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("public.wallet");
    let mut s = wallet(path.clone());
    let source = Chain::new(280_099);
    let mut identity = None;
    cycle(&mut s, &source, &mut identity).unwrap();
    cycle(&mut s, &source, &mut identity).unwrap();
    s.db.set_native_metadata("last_submission", &"ab".repeat(32))
        .unwrap();
    s.db.set_native_metadata("submission_status", "submission_unknown")
        .unwrap();
    persist(&mut s).unwrap();
    let generation = s.generation;
    source.fork.set(true);
    assert_eq!(
        cycle(&mut s, &source, &mut identity).err().unwrap().0,
        "chain_reorganized"
    );
    assert_eq!(s.generation, generation + 1);
    assert!(s.last_sync.is_none());
    let saved = s
        .vault
        .decrypt_zcash_database_snapshot(Network::Testnet, 0, &fs::read(path).unwrap())
        .unwrap();
    let mut restored = BrowserWalletDb::restore(Network::Testnet, &saved.database).unwrap();
    assert!(restored.wallet_summary().unwrap().is_none());
    assert_eq!(
        restored.native_metadata("birthday").unwrap().as_deref(),
        Some("280000")
    );
    assert_eq!(
        restored
            .native_metadata("submission_status")
            .unwrap()
            .as_deref(),
        Some("submission_unknown")
    );
    assert_eq!(
        restored.native_metadata("last_submission").unwrap(),
        Some("ab".repeat(32))
    );
}

#[test]
fn incomplete_range_and_cancelled_read_cannot_advance_durable_progress() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("public.wallet");
    let mut s = wallet(path.clone());
    let mut source = Chain::new(280_099);
    let mut identity = None;
    source.incomplete.set(true);
    let original = fs::read(&path).unwrap();
    assert_eq!(
        cycle(&mut s, &source, &mut identity).err().unwrap().0,
        "invalid_blocks"
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    source.incomplete.set(false);
    source.delay = Duration::from_millis(20);
    let mut metrics = sync_rpc::Metrics::default();
    assert!(
        runtime()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(
                    Duration::from_millis(1),
                    sync_connected(&mut s, &source, &mut identity, &mut metrics),
                )
                .await
            })
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(s.last_sync.is_none());
    source.delay = Duration::ZERO;
    assert!(cycle(&mut s, &source, &mut identity).unwrap().persisted);
    assert_eq!(
        s.db.wallet_summary().unwrap().unwrap().fully_scanned_height,
        280_099
    );
}

#[test]
fn failed_persistence_is_retried_even_without_new_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("public.wallet");
    let mut s = wallet(path.clone());
    let source = Chain::new(280_000);
    let mut identity = None;
    cycle(&mut s, &source, &mut identity).unwrap();
    s.db.set_native_metadata("submission_status", "submission_unknown")
        .unwrap();
    s.path = Some(dir.path().to_path_buf());
    assert!(persist(&mut s).is_err());
    assert!(s.persisted_changes.is_none());
    s.path = Some(path.clone());
    assert!(cycle(&mut s, &source, &mut identity).unwrap().persisted);
    let saved = s
        .vault
        .decrypt_zcash_database_snapshot(Network::Testnet, 0, &fs::read(path).unwrap())
        .unwrap();
    let restored = BrowserWalletDb::restore(Network::Testnet, &saved.database).unwrap();
    assert_eq!(
        restored
            .native_metadata("submission_status")
            .unwrap()
            .as_deref(),
        Some("submission_unknown")
    );
}

#[test]
fn transport_runtime_survives_between_native_calls() {
    let first = runtime().unwrap();
    let second = runtime().unwrap();
    assert!(std::ptr::eq(first, second));
    let pending = first.spawn(async {
        tokio::time::sleep(Duration::from_millis(1)).await;
        7
    });
    first.block_on(tokio::task::yield_now());
    assert_eq!(second.block_on(pending).unwrap(), 7);
}

#[test]
fn fixture_phase_benchmark() {
    let mut results = Vec::new();
    for baseline in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut s = wallet(dir.path().join("public.wallet"));
        s.db.set_native_metadata(
            "app:public-benchmark-padding",
            &"public fixture;".repeat(140_000),
        )
        .unwrap();
        persist(&mut s).unwrap();
        let mut source = Chain::new(280_099);
        source.delay = Duration::from_millis(1);
        let mut identity = None;
        let mut measured = Vec::new();
        for _ in 0..10 {
            // Model the previous loop's unconditional identity read + snapshot write.
            // TLS/connection latency is deliberately excluded, not guessed.
            if baseline {
                identity = None;
                s.persisted_changes = None;
            }
            measured.push(cycle(&mut s, &source, &mut identity).unwrap());
        }
        let writes = measured.iter().filter(|m| m.persisted).count();
        assert_eq!(writes, if baseline { 10 } else { 1 });
        assert_eq!(source.tip_calls.get(), 10);
        assert_eq!(source.tree_calls.get(), 10);
        results.push(json!({"mode":if baseline{"modeled_previous_policy"}else{"optimized"},"snapshotBytes":measured.iter().map(|m|m.snapshot_bytes).sum::<usize>(),"encryptedBytes":measured.iter().map(|m|m.encrypted_bytes).sum::<usize>(),"totalMicros":measured.iter().map(|m|m.total_micros).sum::<u64>(),"writes":writes,"identityReads":source.info_calls.get(),"tipReads":source.tip_calls.get(),"checkpointReads":source.tree_calls.get(),"cycles":measured}));
    }
    println!(
        "NATIVE_SYNC_BENCHMARK {}",
        json!({"fixture":"public BIP39; empty Sapling blocks; ~2MB synthetic metadata; 1ms simulated RPC delay","noNetwork":true,"noFunds":true,"results":results})
    );
}

#[test]
fn public_testnet_nu8_rejects_the_continuing_nu7_chain() {
    let source = Chain::new(NU8_TESTNET_HEIGHT);
    let mut info = runtime().unwrap().block_on(sync_rpc::Source::info(&source)).unwrap();
    info.consensus_branch_id = "77190ad9".into();
    assert_eq!(
        runtime().unwrap().block_on(sync_rpc::verify_server(Network::Testnet, &info, &source))
            .unwrap_err().0,
        "unsupported_consensus",
    );
    assert_eq!(source.tree_calls.get(), 0);

    // Merely changing the claimed branch must not admit an unrelated test chain.
    info.consensus_branch_id = "42e13092".into();
    let rejected = runtime().unwrap().block_on(sync_rpc::verify_server(Network::Testnet, &info, &source));
    if Network::Testnet.consensus_branch_id(NU8_TESTNET_HEIGHT) == NU8_BRANCH_ID {
        assert_eq!(rejected.unwrap_err().0, "network_mismatch");
        assert_eq!(source.tree_calls.get(), 1);
    } else {
        assert_eq!(rejected.unwrap_err().0, "unsupported_consensus");
    }
}

#[test]
fn verified_testnet_deep_rewind_preserves_original_if_checkpoint_is_unavailable() {
    for (split, rc0) in [(NU8_TESTNET_HEIGHT, false), (sync_rpc::NU8_RC1_HEIGHT, true)] {
        check_deep_rewind(split, rc0);
    }
}

fn check_deep_rewind(split: u32, rc0: bool) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("isolated.wallet");
    let mut session = wallet(path.clone());
    session.birthday = split - 1;
    session.db.set_native_metadata("birthday", &session.birthday.to_string()).unwrap();
    let tip = split + 155;
    let source = Chain::new(tip);
    source.canonical_nu8.set(rc0);
    if rc0 { session.db.set_native_metadata("nu8_testnet_checkpoint", sync_rpc::NU8_TESTNET_BLOCK).unwrap(); }
    let origin = source.tree_at(session.birthday - 1);
    let viewing = session.vault.zcash_unified_full_viewing_key(session.network, 0).unwrap();
    session.db.ensure_account("Zucchini", &viewing, &origin.encode_to_vec()).unwrap();
    let old_chain = runtime().unwrap().block_on(sync_rpc::Source::blocks(&source, session.birthday, tip)).unwrap();
    for batch in old_chain.chunks(100) {
        let before = source.tree_at(u32::try_from(batch[0].height).unwrap() - 1);
        let blocks: Vec<_> = batch.iter().map(|block| block.encode_to_vec()).collect();
        session.db.scan_compact_blocks(&before.encode_to_vec(), &blocks).unwrap();
    }
    session.db.set_native_metadata("last_hash", &source.tree_at(tip).hash).unwrap();
    session.db.set_native_metadata("app:buy-orders-v1", "saved order").unwrap();
    persist(&mut session).unwrap();
    let saved = fs::read(&path).unwrap();
    source.canonical_nu8.set(true);
    source.canonical_rc1.set(rc0);
    source.missing_tree.set(Some(split - 1));
    let mut identity = None;
    assert_eq!(cycle(&mut session, &source, &mut identity).err().unwrap().0, "rpc_unavailable");
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert_eq!(session.db.wallet_summary().unwrap().unwrap().fully_scanned_height, tip);
    assert_eq!(session.db.native_metadata("nu8_testnet_checkpoint").unwrap().as_deref(), rc0.then_some(sync_rpc::NU8_TESTNET_BLOCK));
    source.missing_tree.set(None);
    let result = cycle(&mut session, &source, &mut identity).err().unwrap();
    assert_eq!(result.0, "chain_reorganized", "{result:?}");
    let resume = session.db.wallet_summary().unwrap().map_or(session.birthday - 1, |s| s.fully_scanned_height);
    assert!(resume <= split - 1);
    assert_eq!(session.db.native_metadata("last_hash").unwrap().as_deref(), Some(source.tree_at(resume).hash.as_str()));
    assert_eq!(session.db.native_metadata("app:buy-orders-v1").unwrap().as_deref(), Some("saved order"));
    cycle(&mut session, &source, &mut identity).unwrap();
    cycle(&mut session, &source, &mut identity).unwrap();
    assert_eq!(session.db.wallet_summary().unwrap().unwrap().fully_scanned_height, tip);
    assert_eq!(session.db.scanned_block_hash(tip).unwrap().as_deref(), Some(source.tree_at(tip).hash.as_str()));
}

#[test]
fn live_testnet_checks_activation_and_rc1_before_signing() {
    let split = sync_rpc::NU8_RC1_HEIGHT;
    let source = Chain::new(split - 1);
    source.live.set(true);
    source.canonical_nu8.set(true);
    let read = || runtime().unwrap().block_on(verified_tip(Network::Testnet, &source));
    assert_eq!(read().unwrap_err().0, "sync_required");
    source.tip.set(split);
    assert_eq!(read().unwrap_err().0, "network_mismatch");
    assert_eq!(source.tree_calls.get(), 2);
    source.canonical_rc1.set(true);
    assert_eq!(read().unwrap(), split);
    source.info_height.set(Some(split));
    source.tip.set(split - 1);
    assert_eq!(read().unwrap_err().0, "sync_required");
    source.live.set(false);
    source.info_height.set(None);
    let identity = sync_rpc::Identity {
        info: runtime().unwrap().block_on(sync_rpc::Source::info(&source)).unwrap(),
        checked_at: Instant::now(),
    };
    assert!(identity.fresh_for(Network::Testnet, split - 1));
    assert!(!identity.fresh_for(Network::Testnet, split));
}

#[test]
fn public_routes_and_private_endpoint_are_kept_separate() {
    assert_eq!(endpoints(Network::Testnet), &["https://testnet.lwd.zfnd.org:443", "https://testnet.lwd.methyl.cc:9067"]);
    assert_eq!(endpoints(Network::Mainnet), &["https://na.zec.rocks:443", "https://lwd.zfnd.org:443", "https://eu.zec.rocks:443"]);
    let dir = tempfile::tempdir().unwrap();
    let mut s = wallet(dir.path().join("private.wallet"));
    let local = "https://127.0.0.1:1";
    s.db.set_native_metadata("rpc_endpoint", local).unwrap();
    let snapshot = fs::read(s.path.as_ref().unwrap()).unwrap();
    assert_eq!(sync(&mut s).unwrap_err().0, "network_unavailable");
    assert_eq!(session_endpoint(&s).unwrap(), local);
    assert!(s.sync_connection.is_none());
    assert_eq!(fs::read(s.path.as_ref().unwrap()).unwrap(), snapshot);
}

#[test]
fn missing_compact_checkpoint_rejects_an_otherwise_matching_tree() {
    let source = Chain::new(sync_rpc::NU8_RC1_HEIGHT);
    source.live.set(true);
    source.canonical_nu8.set(true);
    source.canonical_rc1.set(true);
    source.incomplete.set(true);
    assert_eq!(
        runtime().unwrap().block_on(verified_tip(Network::Testnet, &source)).unwrap_err().0,
        "network_mismatch"
    );
    source.incomplete.set(false);
    assert_eq!(runtime().unwrap().block_on(verified_tip(Network::Testnet, &source)).unwrap(), sync_rpc::NU8_RC1_HEIGHT);
}

#[test]
#[ignore = "Read-only live test against default and fallback routes, with locally simulated primary outage"]
fn live_rpc_failover_checks_both_chains() {
    for n in [Network::Testnet, Network::Mainnet] {
        let routes = endpoints(n);
        let tip = latest_tip_at(n, routes[0]).unwrap();
        let backup_tip = latest_tip_at(n, routes[1]).unwrap();
        assert!(tip.abs_diff(backup_tip) < 20);
        let directory = tempfile::tempdir().unwrap();
        let mut session = wallet(directory.path().join("fallback.wallet"));
        session.network = n;
        session.address = session.vault.zcash_account(n, 0).unwrap().unified_address;
        session.birthday = tip.min(backup_tip) - 15;
        session.db = BrowserWalletDb::create(n).unwrap();
        session.db.set_native_metadata("birthday", &session.birthday.to_string()).unwrap();
        persist(&mut session).unwrap();
        // Kill only this isolated test session's primary transport.
        session.sync_connection = Some(sync_rpc::Connection {
            endpoint: routes[0].into(),
            client: runtime().unwrap().block_on(async {
                CompactTxStreamerClient::new(tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy())
            }),
            identity: None,
        });
        let status = sync(&mut session).unwrap();
        assert_eq!(status["endpoint"], routes[1]);
        assert_eq!(status["synchronized"], true);
        assert_eq!(status["tipHeight"], status["syncedHeight"]);
        assert_eq!(session.db.native_metadata("rpc_endpoint").unwrap(), None);
        let check = sync(&mut session).unwrap();
        assert_eq!(check["endpoint"], routes[1]);
        assert_eq!(check["syncDiagnostics"]["connectionReused"], true);
        println!("{} {} (tip {}) to {} (scanned {})", network_name(n), routes[0], tip, routes[1], check["syncedHeight"]);
    }
}

#[test]
#[ignore = "queries public testnet using only the published BIP-39 test fixture, never spends funds"]
fn bonsai_live_public_testnet() {
    let dir = tempfile::tempdir().unwrap();
    for endpoint in ["https://testnet.fastz.cash:443", "https://testnet.lwd.methyl.cc:9067"] {
        let rpc = runtime().unwrap().block_on(async {
            CompactTxStreamerClient::connect(endpoint).await.unwrap()
        });
        let tip = runtime().unwrap().block_on(verified_tip(Network::Testnet, &rpc)).unwrap();
        let mut session = wallet_at(dir.path().join(format!("{tip}.wallet")), Network::Testnet, tip - 3);
        session.db.set_native_metadata("rpc_endpoint", endpoint).unwrap();
        let scan = serde_json::from_value(json!({"operation":"bonsaiScan","allowTransparent":true,"confirm":true})).unwrap();
        let mut ok = false;
        for _ in 0..3 {
            let mut metrics = sync_rpc::Metrics::default();
            runtime().unwrap().block_on(sync_connected(&mut session, &rpc, &mut None, &mut metrics)).unwrap();
            match bonsai::handle(&scan, &mut session) {
                Err(Failure("bonsai_stale", _)) => continue,
                Ok(output) => {
                    assert!(output["active"].as_bool().unwrap());
                    assert!(output["address"].as_str().unwrap().starts_with("tutest1"));
                    assert!(output["totalZatoshis"].is_u64() && output["spendableZatoshis"].is_u64());
                    assert!(!bonsai::has_pending(&session.db).unwrap());
                    println!("{endpoint}: PQ support, both checkpoints, tip {} and ZIP 333 discovery verified", output["height"]);
                    ok = true;
                    break;
                }
                Err(error) => panic!("{endpoint}: {error:?}"),
            }
        }
        assert!(ok, "{endpoint}: tip changed too frequently");
    }
}

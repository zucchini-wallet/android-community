//! Session-local transport reuse. No block, tip or checkpoint responses are cached.
use super::*;
use zcash_client_backend::proto::compact_formats::CompactBlock;

pub(super) const NU8_TESTNET_BLOCK: &str =
    "0000192b58c1243a6fc53a41732593296ceee18de4923a0c354697acbad04b6d";

pub(super) const NU8_RC1_HEIGHT: u32 = 4_727_361;
pub(super) const NU8_RC1_BLOCK: &str =
    "000007071846b5cbd27de23f0cffe446fcbe360731accd8361f7a3c0651e6dfa";
const TESTNET_CHECKPOINTS: [(u32, &str); 2] = [
    (NU8_TESTNET_HEIGHT, NU8_TESTNET_BLOCK),
    (NU8_RC1_HEIGHT, NU8_RC1_BLOCK),
];

pub(super) fn checkpoint_at_height(network: Network, height: u64) -> Option<(u32, &'static str)> {
    if network != Network::Testnet {
        return None;
    }
    TESTNET_CHECKPOINTS.iter().rev().copied().find(|(h, _)| u64::from(*h) <= height)
}

pub(super) const IDENTITY_FRESHNESS: Duration = Duration::from_secs(15);

pub(super) struct Connection {
    pub endpoint: String,
    pub client: CompactTxStreamerClient<tonic::transport::Channel>,
    pub identity: Option<Identity>,
}

pub(super) struct Identity {
    pub info: LightdInfo,
    pub checked_at: Instant,
}

impl Identity {
    pub fn fresh_for(&self, network: Network, tip: u32) -> bool {
        self.checked_at.elapsed() < IDENTITY_FRESHNESS
            && checkpoint_at_height(network, self.info.block_height) == checkpoint_at_height(network, u64::from(tip))
            && supported_branch(network, tip).is_ok_and(|expected| {
                u32::from_str_radix(self.info.consensus_branch_id.trim_start_matches("0x"), 16)
                    == Ok(expected)
            })
    }
}

pub(super) trait Source {
    /// Live endpoints must serve both known public-testnet forks. Historical replay fixtures
    /// can start before activation without advertising themselves as current network servers.
    fn minimum_testnet_height(&self) -> u32 { NU8_RC1_HEIGHT }

    async fn info(&self) -> Result<LightdInfo>;
    async fn tip(&self) -> Result<u32>;
    async fn tree(&self, network: Network, height: u32) -> Result<TreeState>;
    async fn blocks(&self, from: u32, end: u32) -> Result<Vec<CompactBlock>>;
}

pub(super) async fn verify_server(
    network: Network,
    info: &LightdInfo,
    source: &impl Source,
) -> Result<()> {
    validate_server_info(network, info)?;
    if network == Network::Testnet {
        if info.block_height < u64::from(source.minimum_testnet_height()) {
            return Err(Failure("sync_required", "The server has not reached the verified public testnet checkpoints."));
        }
        for (height, expected) in TESTNET_CHECKPOINTS {
            if info.block_height < u64::from(height) { break; }
            // A server can have a current block index but retain a tree from an old fork
            // (or the reverse). Qualify both feeds before trusting a testnet connection.
            let (anchor, blocks) = tokio::try_join!(
                source.tree(network, height),
                source.blocks(height, height),
            )?;
            let compact_matches = matches!(blocks.as_slice(), [block]
                if block.height == u64::from(height) && block.hash.len() == 32 &&
                    block.hash.iter().rev().map(|b| format!("{b:02x}")).collect::<String>() == expected);
            if anchor.network != "test" || anchor.height != u64::from(height)
                || !anchor.hash.eq_ignore_ascii_case(expected) || !compact_matches
            {
                return Err(Failure("network_mismatch", "The server is following a different Zcash testnet chain."));
            }
        }
    }
    Ok(())
}

impl Source for CompactTxStreamerClient<tonic::transport::Channel> {
    async fn info(&self) -> Result<LightdInfo> {
        self.clone()
            .get_lightd_info(Empty {})
            .await
            .map_err(network_error)
            .map(|r| r.into_inner())
    }
    async fn tip(&self) -> Result<u32> {
        u32::try_from(
            self.clone()
                .get_latest_block(ChainSpec {})
                .await
                .map_err(network_error)?
                .into_inner()
                .height,
        )
        .map_err(network_error)
    }
    async fn tree(&self, network: Network, height: u32) -> Result<TreeState> {
        tree_state_at(&mut self.clone(), network, height).await
    }
    async fn blocks(&self, from: u32, end: u32) -> Result<Vec<CompactBlock>> {
        let mut stream = self
            .clone()
            .get_block_range(BlockRange {
                start: Some(BlockId {
                    height: u64::from(from),
                    hash: vec![],
                }),
                end: Some(BlockId {
                    height: u64::from(end),
                    hash: vec![],
                }),
                pool_types: vec![],
            })
            .await
            .map_err(network_error)?
            .into_inner();
        let mut blocks = Vec::new();
        while let Some(block) = stream.message().await.map_err(network_error)? {
            // Preserve the scanner's existing 100-block bound and tonic's message limit.
            if blocks.len() >= 100 {
                return Err(Failure(
                    "invalid_blocks",
                    "The server returned too many blocks.",
                ));
            }
            blocks.push(block);
        }
        Ok(blocks)
    }
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Metrics {
    pub connection_micros: u64,
    pub identity_micros: u64,
    pub tip_micros: u64,
    pub checkpoint_micros: u64,
    pub download_micros: u64,
    pub scan_micros: u64,
    pub snapshot_micros: u64,
    pub encryption_micros: u64,
    pub write_micros: u64,
    pub total_micros: u64,
    pub block_bytes: usize,
    pub snapshot_bytes: usize,
    pub encrypted_bytes: usize,
    pub blocks: usize,
    pub connection_reused: bool,
    pub identity_reused: bool,
    pub persisted: bool,
}

pub(super) fn elapsed(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX)
}

//! Explicit local-only ZIP 333 regular account. No automatic public lookups or
//! background retries. Everything durable lives in the encrypted per-network DB.
use super::sync_rpc::Source;
use super::*;
use serde::Serialize;
use std::fmt::Write as _;
use zcash_client_backend::proto::service::TransparentAddressBlockFilter;

type Client = CompactTxStreamerClient<tonic::transport::Channel>;
pub(super) const KEY: &str = "bonsai_v1";
const LIMIT: u32 = 1 << 21;
const MAX_KEYS: usize = 32;
const MAX_HISTORY: usize = 16 * 1024 * 1024;
const INVALID: Failure = Failure(
    "bonsai_invalid",
    "The Bonsai account or transaction could not be verified.",
);
const OUTDATED: Failure = Failure(
    "bonsai_stale",
    "Sync Zcash and review the Bonsai payment again.",
);
const CONFIRM: Failure = Failure(
    "bonsai_consent",
    "Confirm public address reuse and server discovery before continuing.",
);
const UNAVAILABLE: Failure = Failure(
    "bonsai_unavailable",
    "No compatible Bonsai server is available on this network.",
);
const IN_FLIGHT: Failure = Failure(
    "bonsai_pending",
    "Refresh the pending Bonsai payment before sending again.",
);

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Signed {
    txid: String,
    recipient: String,
    amount_zatoshis: u64,
    fee_zatoshis: u64,
    expiry_height: u32,
    submitted: bool,
    raw: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    network: String,
    account: u32,
    profile: String,
    index: u32,
    address: String,
    reserved: u32,
    pending: Option<Signed>,
    last_confirmed_txid: Option<String>,
}
impl Account {
    fn issue(network: Network, address: String) -> Self {
        Self {
            network: network_name(network).into(),
            account: 0,
            profile: "regular".into(),
            index: 0,
            address,
            reserved: 0,
            pending: None,
            last_confirmed_txid: None,
        }
    }
    fn validate(&self, n: Network) -> Result<()> {
        if self.account != 0
            || self.index != 0
            || self.profile != "regular"
            || self.network != network_name(n)
            || self.address.is_empty()
            || self.reserved > LIMIT
        {
            return Err(INVALID);
        }
        Ok(())
    }
    fn reserve(&mut self, count: u32) -> Result<()> {
        if !(1..=16).contains(&count) {
            return Err(INVALID);
        }
        self.reserved = self
            .reserved
            .checked_add(count)
            .filter(|n| *n <= LIMIT)
            .ok_or(Failure(
                "bonsai_limit",
                "The Bonsai signing limit has been reached.",
            ))?;
        Ok(())
    }
    fn save(&self, s: &mut Session) -> Result<()> {
        self.validate(s.network)?;
        if s.path.is_none() {
            return Err(Failure(
                "bonsai_storage",
                "Save this wallet before using Bonsai.",
            ));
        }
        s.db.set_native_metadata(KEY, &serde_json::to_string(self).map_err(db_error)?)
            .map_err(db_error)?;
        persist(s)
    }
}
fn read(db: &BrowserWalletDb) -> Result<Option<Account>> {
    db.native_metadata(KEY)
        .map_err(db_error)?
        .map(|str| serde_json::from_str(&str).map_err(|_| INVALID))
        .transpose()
}
pub(super) fn has_pending(db: &BrowserWalletDb) -> Result<bool> {
    Ok(read(db)?.is_some_and(|a| a.pending.is_some()))
}
fn status(account: Option<&Account>) -> Value {
    let pending=account.and_then(|a|a.pending.as_ref()).map(|p|json!({
        "txid":p.txid,"recipient":p.recipient,"amountZatoshis":p.amount_zatoshis,"feeZatoshis":p.fee_zatoshis,
        "expiryHeight":p.expiry_height,"status":if p.submitted {"submitted"}else{"unknown"}
    }));
    json!({"active":account.is_some(),"pending":pending,"lastConfirmedTxid":account.and_then(|a|a.last_confirmed_txid.as_ref())})
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Review {
    recipient: String,
    amount_zatoshis: String,
    fee_zatoshis: String,
    change_zatoshis: String,
    review_id: String,
    expiry_height: u32,
    input_count: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    address: String,
    total_zatoshis: String,
    spendable_zatoshis: String,
    next_address: Option<String>,
    review: Option<Review>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignedBytes {
    raw: String,
    txid: String,
    expiry_height: u32,
}
pub(super) struct Proposal {
    id: String,
    created: Instant,
    tip: u32,
    amount: String,
    review: Review,
    endpoint: String,
}
fn units(val: &str) -> Result<u64> {
    val.parse().map_err(|_| INVALID)
}
fn hex(data: &[u8]) -> String {
    let mut out = String::with_capacity(2 * data.len());
    for b in data {
        let _ = write!(out, "{b:02x}");
    }
    out
}
fn decode(raw: &str) -> Result<Vec<u8>> {
    if raw.is_empty() || raw.len() % 2 != 0 || raw.len() > 4 * 1024 * 1024 || !raw.is_ascii() {
        return Err(INVALID);
    }
    (0..raw.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&raw[i..i + 2], 16).map_err(|_| INVALID))
        .collect()
}
fn activation_height(n: Network) -> u32 {
    match n {
        Network::Mainnet => NU8_MAINNET_HEIGHT,
        Network::Testnet => NU8_TESTNET_HEIGHT,
    }
}
pub(super) fn require_activated(n: Network, tip: u32) -> Result<()> {
    if tip < activation_height(n) || supported_branch(n, tip)? != NU8_BRANCH_ID {
        return Err(Failure(
            "bonsai_inactive",
            "Bonsai becomes available after NU8 activation.",
        ));
    }
    Ok(())
}
fn local_tip(s: &mut Session) -> Result<u32> {
    let tip = s.tip.ok_or(OUTDATED)?;
    require_activated(s.network, tip)?;
    if s.db
        .wallet_summary()
        .map_err(db_error)?
        .map(|v| v.fully_scanned_height)
        != Some(tip)
    {
        return Err(OUTDATED);
    }
    Ok(tip)
}
async fn check_anchor(s: &Session, client: &Client, tip: u32) -> Result<()> {
    let expected =
        s.db.native_metadata("last_hash")
            .map_err(db_error)?
            .ok_or(OUTDATED)?;
    let (blocks, current) = tokio::try_join!(client.blocks(tip, tip), client.tip())?;
    if current != tip
        || !matches!(blocks.as_slice(),[b] if b.height==u64::from(tip) && b.hash.len()==32 && hex(&b.hash.iter().rev().copied().collect::<Vec<_>>())==expected)
    {
        return Err(OUTDATED);
    }
    Ok(())
}
fn qualified(n: Network, info: &LightdInfo, tip: u32) -> Result<()> {
    if !info.pq_transparent_support
        || info.chain_name
            != match n {
                Network::Mainnet => "main",
                Network::Testnet => "test",
            }
    {
        return Err(UNAVAILABLE);
    }
    if info.block_height != u64::from(tip) {
        return Err(OUTDATED);
    }
    require_activated(n, tip)
}
async fn open(s: &Session, url: &str, tip: u32) -> Result<Client> {
    let client = Client::connect(url.to_owned())
        .await
        .map_err(network_error)?;
    let info = client.info().await?;
    qualified(s.network, &info, tip)?;
    sync_rpc::verify_server(s.network, &info, &client).await?;
    check_anchor(s, &client, tip).await?;
    Ok(client)
}
fn routes(n: Network, custom: Option<String>) -> Vec<String> {
    if let Some(custom) = custom {
        return vec![custom];
    }
    match n {
        Network::Testnet => vec![
            "https://testnet.lwd.methyl.cc:9067".into(),
            "https://testnet.fastz.cash:443".into(),
            "https://testnet.lwd.zfnd.org:443".into(),
        ],
        Network::Mainnet => endpoints(n).iter().map(|url| (*url).to_owned()).collect(),
    }
}
// Fail over only while qualifying a server. Never repeat a broadcast or
// disclose the same address to multiple servers automatically on a failed scan.
async fn connect(s: &Session, tip: u32) -> Result<(Client, String)> {
    let mut error = UNAVAILABLE;
    for url in routes(
        s.network,
        s.db.native_metadata("rpc_endpoint").map_err(db_error)?,
    ) {
        match tokio::time::timeout(Duration::from_secs(9), open(s, &url, tip)).await {
            Ok(Ok(c)) => return Ok((c, url)),
            Ok(Err(Failure("bonsai_stale", _))) => error = OUTDATED,
            _ => (),
        }
    }
    Err(error)
}
struct Scan {
    report: Report,
    history: String,
    found: bool,
}
async fn history(
    client: &mut Client,
    s: &Session,
    tip: u32,
    account: &Account,
    recipient: &str,
    amount: &str,
) -> Result<Scan> {
    let mut address = account.address.clone();
    let mut history = "[".to_string();
    let mut found = false;
    for index in 0..MAX_KEYS {
        if index > 0 {
            history.push(',')
        }
        history.push('[');
        let mut stream = client
            .get_taddress_transactions(TransparentAddressBlockFilter {
                address,
                range: Some(BlockRange {
                    start: Some(BlockId {
                        height: activation_height(s.network).into(),
                        hash: vec![],
                    }),
                    end: Some(BlockId {
                        height: tip.into(),
                        hash: vec![],
                    }),
                    pool_types: vec![],
                }),
            })
            .await
            .map_err(network_error)?
            .into_inner();
        let mut count = 0;
        while let Some(tx) = stream.message().await.map_err(network_error)? {
            if tx.height < u64::from(activation_height(s.network))
                || tx.height > u64::from(tip)
                || tx.data.is_empty()
                || tx.data.len() > 2 * 1024 * 1024
                || history.len() + tx.data.len() * 2 + 64 > MAX_HISTORY
                || count >= 10_000
            {
                return Err(INVALID);
            }
            let raw = hex(&tx.data);
            found |= account.pending.as_ref().is_some_and(|p| p.raw == raw);
            if count > 0 {
                history.push(',')
            }
            write!(history, r#"{{"height":{},"raw":"{}"}}"#, tx.height, raw)
                .map_err(|_| INVALID)?;
            count += 1;
        }
        history.push_str("]]");
        let output = s
            .vault
            .bonsai_review(s.network, 0, tip, &history, recipient, amount)
            .map_err(|_| {
                Failure(
                    "bonsai_review",
                    "Could not verify the Bonsai history, destination, or available funds.",
                )
            })?;
        let report: Report = serde_json::from_str(&output).map_err(|_| INVALID)?;
        if report.address != account.address {
            return Err(INVALID);
        }
        if let Some(next) = report.next_address {
            address = next;
            history.pop();
        } else {
            check_anchor(s, client, tip).await?;
            return Ok(Scan {
                report,
                history,
                found,
            });
        }
    }
    Err(INVALID)
}

fn validated_bytes(network: Network, tip: u32, p: &Signed) -> Result<Vec<u8>> {
    let bytes = decode(&p.raw)?;
    verify_saved_transaction(network, tip, &bytes)?;
    let tx = Transaction::read(Cursor::new(&bytes), BranchId::Nu8).map_err(|_| INVALID)?;
    if tx.txid().to_string() != p.txid
        || u32::from(tx.expiry_height()) != p.expiry_height
        || p.expiry_height <= tip
    {
        return Err(INVALID);
    }
    Ok(bytes)
}
async fn send(
    client: &mut Client,
    s: &mut Session,
    account: &mut Account,
    tip: u32,
) -> Result<Value> {
    let signed = account.pending.as_ref().ok_or(INVALID)?;
    if signed.submitted {
        return Err(IN_FLIGHT);
    }
    let bytes = validated_bytes(s.network, tip, signed)?;
    // The saved encrypted bytes and reservation must exist *before* the only
    // network write. Ambiguous responses keep the exact bytes for manual retry.
    if s.persisted_changes.is_none() {
        account.save(s)?;
    }
    check_anchor(s, client, tip).await?;
    if let Ok(response) = client
        .send_transaction(RawTransaction {
            data: bytes,
            height: 0,
        })
        .await
    {
        if response.into_inner().error_code == 0 {
            account.pending.as_mut().ok_or(INVALID)?.submitted = true;
            account.save(s)?;
        }
    }
    Ok(status(Some(account)))
}
fn input(r: &Request) -> Result<(&str, String)> {
    let recipient = r
        .recipient
        .as_deref()
        .filter(|v| v.is_ascii() && !v.is_empty() && v.len() <= 1024 && v.trim() == *v)
        .ok_or(INVALID)?;
    let amount = match (r.amount_zatoshis, r.value.as_deref()) {
        (Some(n), None) if n > 0 && n <= 2_100_000_000_000_000 => n.to_string(),
        (None, Some("max")) => "max".to_owned(),
        _ => return Err(INVALID),
    };
    Ok((recipient, amount))
}
fn confirm(r: &Request) -> Result<()> {
    if r.allow_transparent != Some(true)
        || (r.operation != "bonsaiReview" && r.confirm != Some(true))
    {
        return Err(CONFIRM);
    }
    Ok(())
}
fn reconcile(account: &mut Account, tip: u32, found: bool) -> bool {
    if let Some(p) = &account.pending {
        if found {
            account.last_confirmed_txid = Some(p.txid.clone());
        } else if tip.saturating_sub(p.expiry_height) < 1000 {
            return false;
        }
        account.pending = None;
        return true;
    }
    false
}
pub(super) fn handle(r: &Request, s: &mut Session) -> Result<Value> {
    // Swift and JNI may call the bridge with a small executor thread stack.
    // Keep all vault and proof work inside this scope, under the session lock.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("bonsai-wallet".into())
            .stack_size(16 * 1024 * 1024)
            .spawn_scoped(scope, || handle_scoped(r, s))
            .map_err(|_| Failure("bonsai_unavailable", "Could not start the Bonsai wallet."))?
            .join()
            .map_err(|_| {
                Failure(
                    "bonsai_unavailable",
                    "Check Bonsai status before continuing.",
                )
            })?
    })
}
fn handle_scoped(r: &Request, s: &mut Session) -> Result<Value> {
    if r.operation == "bonsaiCancel" {
        if s.bonsai_proposal
            .as_ref()
            .is_some_and(|p| Some(&p.id) == r.proposal_id.as_ref())
        {
            s.bonsai_proposal = None;
            return Ok(json!({"cancelled":true}));
        }
        return Err(OUTDATED);
    }
    let mut existing = read(&s.db)?;
    if let Some(account) = existing.as_ref() {
        account.validate(s.network)?;
    }
    if r.operation == "bonsaiStatus" {
        let mut out = status(existing.as_ref());
        out["activationHeight"] = json!(activation_height(s.network));
        return Ok(out);
    }
    confirm(r)?;
    if r.operation != "bonsaiScan" && existing.is_none() {
        return Err(CONFIRM);
    }
    let tip = local_tip(s)?;
    let address = s
        .vault
        .bonsai_address(s.network, 0, tip)
        .map_err(|_| INVALID)?;
    if let Some(account) = existing.as_ref() {
        if account.address != address {
            return Err(INVALID);
        }
    } else {
        let account = Account::issue(s.network, address);
        account.save(s)?;
        existing = Some(account);
    }
    let mut account = existing.ok_or(INVALID)?;
    // If a previous persist failed, retry before disclosing even an existing address.
    if s.persisted_changes.is_none() {
        account.save(s)?
    }
    runtime()?.block_on(async {
        tokio::time::timeout(NETWORK_TIMEOUT, operation(r, s, &mut account, tip))
            .await
            .map_err(network_error)?
    })
}
async fn operation(r: &Request, s: &mut Session, account: &mut Account, tip: u32) -> Result<Value> {
    match r.operation.as_str() {
        "bonsaiScan" => {
            s.bonsai_proposal = None;
            let (mut client, _) = connect(s, tip).await?;
            let scan = history(&mut client, s, tip, account, "", "").await?;
            if reconcile(account, tip, scan.found) {
                account.save(s)?
            }
            let mut out = status(Some(account));
            out["address"] = json!(account.address);
            out["totalZatoshis"] = json!(units(&scan.report.total_zatoshis)?);
            out["spendableZatoshis"] = json!(units(&scan.report.spendable_zatoshis)?);
            out["height"] = json!(tip);
            Ok(out)
        }
        "bonsaiRetry" => {
            let signed = account.pending.as_ref().ok_or(INVALID)?;
            if signed.submitted
                || r.txid.as_ref() != Some(&signed.txid)
                || tip >= signed.expiry_height
            {
                return Err(IN_FLIGHT);
            }
            let (mut client, _) = connect(s, tip).await?;
            if history(&mut client, s, tip, account, "", "").await?.found {
                reconcile(account, tip, true);
                account.save(s)?;
                return Ok(status(Some(account)));
            }
            send(&mut client, s, account, tip).await
        }
        _ if account.pending.is_some() => Err(IN_FLIGHT),
        "bonsaiReview" => {
            s.bonsai_proposal = None;
            let (recipient, amount) = input(r)?;
            let (mut client, endpoint) = connect(s, tip).await?;
            let scan = history(&mut client, s, tip, account, recipient, &amount).await?;
            let review = scan.report.review.ok_or(INVALID)?;
            if review.recipient != recipient
                || (amount != "max" && review.amount_zatoshis != amount)
                || review.expiry_height <= tip
            {
                return Err(INVALID);
            }
            let id = token();
            let out = json!({"proposalId":id,"recipient":review.recipient,"amountZatoshis":units(&review.amount_zatoshis)?,
                "changeZatoshis":units(&review.change_zatoshis)?,"feeZatoshis":units(&review.fee_zatoshis)?,
                "targetHeight":next_block_height(tip)?,"expiresInSeconds":PROPOSAL_TTL.as_secs()});
            s.bonsai_proposal = Some(Proposal {
                id,
                created: Instant::now(),
                tip,
                amount,
                review,
                endpoint,
            });
            Ok(out)
        }
        "bonsaiApprove" => {
            let p = s.bonsai_proposal.take().ok_or(OUTDATED)?;
            if r.proposal_id.as_ref() != Some(&p.id)
                || p.tip != tip
                || p.created.elapsed() >= PROPOSAL_TTL
                || !routes(
                    s.network,
                    s.db.native_metadata("rpc_endpoint").map_err(db_error)?,
                )
                .contains(&p.endpoint)
            {
                return Err(OUTDATED);
            }
            let mut client = open(s, &p.endpoint, tip).await?;
            let scan =
                history(&mut client, s, tip, account, &p.review.recipient, &p.amount).await?;
            authorize(s, account, tip, p, scan)?;
            send(&mut client, s, account, tip).await
        }
        _ => Err(INVALID),
    }
}

fn authorize(
    s: &mut Session,
    account: &mut Account,
    tip: u32,
    p: Proposal,
    scan: Scan,
) -> Result<()> {
    if account.pending.is_some()
        || p.tip != tip
        || scan.report.address != account.address
        || scan.report.next_address.is_some()
    {
        return Err(OUTDATED);
    }
    if scan.report.review.as_ref() != Some(&p.review) || p.created.elapsed() >= PROPOSAL_TTL {
        return Err(OUTDATED);
    }
    // A crash while signing consumes the reserved upper bound even if no
    // bytes were ever returned. Never roll back regular-key usage.
    account.reserve(p.review.input_count)?;
    account.save(s)?;
    let signed = s
        .vault
        .bonsai_sign(
            s.network,
            0,
            tip,
            &scan.history,
            &p.review.recipient,
            &p.amount,
            &p.review.review_id,
        )
        .map_err(|_| {
            Failure(
                "bonsai_sign",
                "The reviewed Bonsai payment could not be signed.",
            )
        })?;
    let SignedBytes {
        raw,
        txid,
        expiry_height,
    } = serde_json::from_str(&signed).map_err(|_| INVALID)?;
    if expiry_height != p.review.expiry_height {
        return Err(INVALID);
    }
    account.pending = Some(Signed {
        txid,
        raw,
        expiry_height,
        submitted: false,
        recipient: p.review.recipient,
        amount_zatoshis: units(&p.review.amount_zatoshis)?,
        fee_zatoshis: units(&p.review.fee_zatoshis)?,
    });

    validated_bytes(s.network, tip, account.pending.as_ref().ok_or(INVALID)?)?;
    account.save(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn signed() -> Signed {
        Signed {
            txid: "ab".repeat(32),
            recipient: "recipient".into(),
            amount_zatoshis: 45_000,
            fee_zatoshis: 15_000,
            expiry_height: NU8_TESTNET_HEIGHT + 30,
            submitted: false,
            raw: "0000ffaa".into(),
        }
    }
    #[test]
    fn strict_bonsai_capability_activation_and_endpoint_preferences() {
        for (network, chain) in [(Network::Mainnet, "main"), (Network::Testnet, "test")] {
            let activation = activation_height(network);
            assert!(require_activated(network, activation - 1).is_err());
            let mut info = LightdInfo {
                chain_name: chain.into(),
                block_height: activation.into(),
                ..Default::default()
            };
            assert!(qualified(network, &info, activation).is_err());
            info.pq_transparent_support = true;
            qualified(network, &info, activation).unwrap();
            assert!(qualified(network, &info, activation + 1).is_err());
            info.chain_name = "other".into();
            assert!(qualified(network, &info, activation).is_err());
            let private = "https://private.example.org".to_string();
            assert_eq!(routes(network, Some(private.clone())), vec![private]);
        }
    }
    #[test]
    fn consent_and_exact_amount_are_mandatory() {
        for op in ["bonsaiScan", "bonsaiReview", "bonsaiApprove", "bonsaiRetry"] {
            let mut request: Request = serde_json::from_value(json!({"operation":op})).unwrap();
            assert!(confirm(&request).is_err());
            request.allow_transparent = Some(true);
            assert_eq!(confirm(&request).is_ok(), op == "bonsaiReview");
            request.confirm = Some(true);
            confirm(&request).unwrap();
            request.recipient = Some("recipient".to_string());
            assert!(input(&request).is_err());
            request.amount_zatoshis = Some(0);
            assert!(input(&request).is_err());
            request.amount_zatoshis = Some(99_000);
            assert_eq!(input(&request).unwrap().1, "99000");
            request.value = Some("max".to_owned());
            assert!(input(&request).is_err());
            request.amount_zatoshis = None;
            assert_eq!(input(&request).unwrap().1, "max");
        }
    }
    #[test]
    fn pending_survives_db_reload_and_cannot_be_replaced_or_exposed() {
        let mut db = BrowserWalletDb::create(Network::Testnet).unwrap();
        let mut account = Account::issue(Network::Testnet, "tutest1fixture".into());
        assert!(account.validate(Network::Mainnet).is_err());
        assert!(!has_pending(&db).unwrap());
        account.pending = Some(signed());
        let pending = account.pending.as_ref().unwrap();
        let expiry = pending.expiry_height;
        assert!(validated_bytes(Network::Testnet, NU8_TESTNET_HEIGHT, pending).is_err());
        let public = status(Some(&account)).to_string();
        assert!(!public.contains(&pending.raw) && !public.contains(&account.address));
        db.set_native_metadata(KEY, &serde_json::to_string(&account).unwrap())
            .unwrap();
        assert!(has_pending(&db).unwrap());
        let mut loaded = read(&db).unwrap().unwrap();
        assert!(!reconcile(&mut loaded, expiry + 999, false));
        assert!(reconcile(&mut loaded, expiry + 1000, false));
        assert!(loaded.last_confirmed_txid.is_none());
        assert!(reconcile(&mut account, expiry, true));
        assert_eq!(account.last_confirmed_txid, Some(signed().txid));
        db.set_native_metadata(KEY, "{}").unwrap();
        assert!(has_pending(&db).is_err());
    }
    #[test]
    fn signature_limit_is_conservative_across_all_regular_inputs() {
        let mut account = Account::issue(Network::Testnet, "tutest1fixture".into());
        account.reserved = LIMIT - 16;
        assert!(account.reserve(0).is_err());
        assert!(account.reserve(17).is_err());
        account.reserve(16).unwrap();
        assert!(account.reserve(1).is_err());
        assert_eq!(account.reserved, LIMIT);
    }
    // Synthetic v7 outputs to the public BIP-39 example phrase. Never use a
    // network transport or send signed bytes for these fixtures.
    #[test]
    fn funded_bonsai_fixture_signs_and_restores_exact_bytes_without_broadcast() {
        let _guard = session_test_guard();
        let words = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let dir = tempfile::tempdir().unwrap();
        for (n, fixture) in [
            (
                Network::Mainnet,
                include_str!("../tests/fixtures/bonsai/Mainnet.json"),
            ),
            (
                Network::Testnet,
                include_str!("../tests/fixtures/bonsai/Testnet.json"),
            ),
        ] {
            let f: Value = serde_json::from_str(fixture).unwrap();
            let height = f["tip"].as_u64().unwrap() as u32;
            let history = f["history"].as_str().unwrap();
            let recipient = f["recipient"].as_str().unwrap();
            let path = dir.path().join(format!("{}.zdb", network_name(n)));
            let open = || {
                dispatch(
                    &serde_json::from_value(json!({"operation":"import","databasePath":path,
                "network":network_name(n),"mnemonic":words}))
                    .unwrap(),
                )
                .unwrap()
            };
            let id = open()["sessionId"].as_str().unwrap().to_owned();
            let (before, hex_signed, txid) = {
                let mut all = sessions().lock().unwrap();
                let s = all.get_mut(&id).unwrap();
                assert!(s.vault.bonsai_address(n, 0, height - 1).is_err());
                let address = s.vault.bonsai_address(n, 0, height).unwrap();
                assert_eq!(address, f["address"]);
                let mut account = Account::issue(n, address);
                account.save(s).unwrap();
                let quote = s
                    .vault
                    .bonsai_review(n, 0, height, history, recipient, "1000000")
                    .unwrap();
                assert_eq!(serde_json::from_str::<Value>(&quote).unwrap(), f["review"]);
                let proposal = || Proposal {
                    id: token(),
                    endpoint: "fixture".into(),
                    created: Instant::now(),
                    tip: height,
                    amount: "1000000".into(),
                    review: serde_json::from_value(f["review"]["review"].clone()).unwrap(),
                };
                let scan = || Scan {
                    report: serde_json::from_str(&quote).unwrap(),
                    history: history.to_string(),
                    found: false,
                };
                let mut tampered = proposal();
                tampered.review.fee_zatoshis = "1".to_owned();
                assert!(authorize(s, &mut account, height, tampered, scan()).is_err());
                assert_eq!(account.reserved, 0);
                authorize(s, &mut account, height, proposal(), scan()).unwrap();
                assert!(authorize(s, &mut account, height, proposal(), scan()).is_err());
                let p = account.pending.as_ref().unwrap();
                assert_eq!(p.fee_zatoshis, 250000);
                assert_eq!(p.amount_zatoshis, 1000000);
                assert!(validated_bytes(n, p.expiry_height, p).is_err());
                let bytes = validated_bytes(n, height, p).unwrap();
                assert!(has_pending(&s.db).unwrap());
                (bytes, p.raw.clone(), p.txid.clone())
            };
            let close = |id: &str| {
                dispatch(
                    &serde_json::from_value(json!({"operation":"lock","sessionId":id})).unwrap(),
                )
                .unwrap()
            };
            close(&id);
            assert!(
                !fs::read(&path)
                    .unwrap()
                    .windows(hex_signed.len())
                    .any(|w| w == hex_signed.as_bytes())
            );
            let id = open()["sessionId"].as_str().unwrap().to_owned();
            let status = dispatch(
                &serde_json::from_value(json!({"operation":"bonsaiStatus","sessionId":id}))
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(status["activationHeight"], height);
            assert_eq!(status["pending"]["txid"], txid);
            assert_eq!(status["pending"]["status"], "unknown");
            assert!(!status.to_string().contains(&hex_signed));
            let removal = dispatch(
                &serde_json::from_value(json!({"operation":"preflightRemoval","sessionId":id}))
                    .unwrap(),
            );
            assert_eq!(removal.unwrap_err().0, "pending_transaction");
            {
                let mut all = sessions().lock().unwrap();
                let session = all.get_mut(&id).unwrap();
                let mut account = read(&session.db).unwrap().unwrap();
                assert_eq!(account.reserved, 1);
                let p = account.pending.as_ref().unwrap();
                assert_eq!(validated_bytes(n, height, p).unwrap(), before);
                let mut simulated: Value = serde_json::from_str(history).unwrap();
                simulated[0]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"height":height+1,"raw":p.raw}));
                let state = session
                    .vault
                    .bonsai_review(n, 0, height + 1, &simulated.to_string(), "", "")
                    .unwrap();
                let report: Report = serde_json::from_str(&state).unwrap();
                assert_eq!(report.total_zatoshis, "8740000");
                assert!(reconcile(&mut account, height + 1, true));
                account.save(session).unwrap();
                assert!(!has_pending(&session.db).unwrap());
                assert_eq!(account.last_confirmed_txid.as_ref(), Some(&txid));
            }
            close(&id);
        }
    }
}

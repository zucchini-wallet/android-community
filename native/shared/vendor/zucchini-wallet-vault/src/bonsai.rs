//! ZIP 333 regular external keys and ZIP 273 transparent spends.
//! The caller authenticates the chain tip, records consent/issuance, and transports
//! full transaction histories. The vault never accepts a caller's coin amounts,
//! keys, change address, signing message, serialized proposal or fee.
use super::{RecoverySeedVault, VaultError, ZcashNetwork};
use secrecy::ExposeSecret;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use zakura_pq_keys::{
    PqKeyIndex, PqKeyPolicy, PqPublicKeyRecord, PqSignRequest, PqSigner, SeedPqSigner,
    external_discovery_end,
};
use zcash_address::unified::PQ_FORMAT_0;
use zcash_client_backend::pq_transparent::{
    PqTransparentReceiver,
    payment::{self, Destination, PaymentAmount, QuotedPayment, SelectedCoin},
};
use zcash_keys::address::Address;
use zcash_primitives::transaction::{
    Transaction, TxVersion,
    builder::cached_orchard_proving_key,
    components::orchard::bundle_version_for_branch,
    fees::zip317::FeeRule,
    pq::pczt::{KeyOrigin, KeyTree},
    v7::pq_outpoint,
};
use zcash_protocol::{
    TxId,
    consensus::{
        BlockHeight, BranchId, COINBASE_MATURITY_BLOCKS, Network, NetworkConstants, NetworkUpgrade,
        Parameters,
    },
    value::Zatoshis,
};
use zip32::{AccountId, fingerprint::SeedFingerprint};

type Result<T> = std::result::Result<T, VaultError>;
const fn rejected() -> VaultError {
    VaultError::ZcashTransactionAuthorization
}
const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;
const MAX_ROWS: usize = 2_048;
const MAX_KEYS: usize = 32;
const MAX_INPUTS: usize = 16;
// ZIP 333 settlement counts confirmations, including the mined block itself.
// A mined output may be spendable long before it advances the restore window.
const SETTLEMENT_DEPTH: u32 = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row<'a> {
    height: u32,
    raw: &'a str,
}

struct Context<'a> {
    params: Network,
    account: AccountId,
    fingerprint: [u8; 32],
    tip: u32,
    signer: SeedPqSigner<'a>,
}

#[derive(Default)]
struct Indexed {
    keys: Vec<PqPublicKeyRecord>,
    address: String,
    next: Option<String>,
    transactions: BTreeMap<TxId, (u32, Transaction)>,
    candidates: Vec<(u64, SelectedCoin)>,
    total: u64,
    spendable: u64,
}

#[derive(Clone, Copy)]
struct Request<'a> {
    recipient: &'a str,
    amount: &'a str,
}

struct Reviewed {
    quote: QuotedPayment,
    id: String,
    ironwood: bool,
}

impl Indexed {
    fn read_mined(
        &mut self,
        row: &Row<'_>,
        activation: u32,
        tip: u32,
        seen: &mut BTreeSet<TxId>,
    ) -> Result<&Transaction> {
        if !(activation..=tip).contains(&row.height) || row.raw.len() > 4_000_000 {
            return Err(rejected());
        }
        let raw = hex::decode(row.raw).map_err(|_| rejected())?;
        let mut bytes = raw.as_slice();
        let tx = Transaction::read(&mut bytes, BranchId::Nu8).map_err(|_| rejected())?;
        if !bytes.is_empty()
            || tx.version() != TxVersion::V7
            || (u32::from(tx.expiry_height()) != 0 && u32::from(tx.expiry_height()) < row.height)
            || tx.consensus_branch_id() != BranchId::Nu8
        {
            return Err(rejected());
        }
        let id = tx.txid();
        if !seen.insert(id) {
            return Err(rejected());
        }
        // The same transaction can pay or spend multiple watched keys.
        if let Some((height, previous)) = self.transactions.get(&id) {
            let mut original = Vec::new();
            previous.write(&mut original).map_err(|_| rejected())?;
            if *height != row.height || original != raw {
                return Err(rejected());
            }
        } else {
            self.transactions.insert(id, (row.height, tx));
        }

        self.transactions
            .get(&id)
            .map(|(_, tx)| tx)
            .ok_or_else(rejected)
    }
}

impl<'a> Context<'a> {
    fn new(
        vault: &'a RecoverySeedVault,
        network: ZcashNetwork,
        index: u32,
        tip: u32,
    ) -> Result<Self> {
        let params = network.consensus_parameters();
        let account =
            AccountId::try_from(index).map_err(|_| VaultError::InvalidAccountIndex(index))?;
        if tip > u32::MAX - 10_000 || network.consensus_branch_id(tip) != u32::from(BranchId::Nu8) {
            return Err(rejected());
        }
        let fingerprint = SeedFingerprint::from_seed(vault.seed.expose_secret())
            .ok_or_else(rejected)?
            .to_bytes();
        let signer = SeedPqSigner::new(&vault.seed, &params, tip.into()).map_err(|_| rejected())?;
        Ok(Self {
            params,
            account,
            fingerprint,
            tip,
            signer,
        })
    }

    fn derive(&mut self, index: u32) -> Result<(PqPublicKeyRecord, PqTransparentReceiver)> {
        let start = PqKeyIndex::new(index).ok_or_else(rejected)?;
        let end =
            PqKeyIndex::new(index.checked_add(1).ok_or_else(rejected)?).ok_or_else(rejected)?;
        let key = self
            .signer
            .keygen_public(self.account, PqKeyPolicy::first_slice(), start..end)
            .map_err(|_| rejected())?
            .pop()
            .ok_or_else(rejected)?;
        let receiver =
            PqTransparentReceiver::from_provisioned_key(&self.params, &key, self.tip.into())
                .map_err(|_| rejected())?;
        Ok((key, receiver))
    }

    fn key_origin(&self, index: u32) -> KeyOrigin {
        let policy = PqKeyPolicy::first_slice();
        KeyOrigin::new(
            self.fingerprint,
            self.params.coin_type(),
            u32::from(self.account),
            KeyTree::SingleKey { scope: 0 },
            index,
            policy.scheme.code(),
            policy.profile.code(),
        )
    }

    fn parse_history<'h>(&self, history: &'h str) -> Result<(u32, Vec<Vec<Row<'h>>>)> {
        if history.len() > MAX_HISTORY_BYTES {
            return Err(rejected());
        }
        let rows: Vec<Vec<Row<'_>>> = serde_json::from_str(history).map_err(|_| rejected())?;
        if rows.is_empty()
            || rows.len() > MAX_KEYS
            || rows.iter().map(Vec::len).sum::<usize>() > MAX_ROWS
        {
            return Err(rejected());
        }
        let activation = u32::from(
            self.params
                .activation_height(NetworkUpgrade::Nu8)
                .ok_or_else(rejected)?,
        );
        Ok((activation, rows))
    }

    fn advance_window(&mut self, indexed: &mut Indexed, settled: Vec<bool>) -> Result<()> {
        let end = external_discovery_end(settled).index();
        if usize::try_from(end).map_err(|_| rejected())? > MAX_KEYS {
            return Err(rejected());
        }
        let key_count = u32::try_from(indexed.keys.len()).map_err(|_| rejected())?;
        if key_count < end {
            indexed.next = Some(self.derive(key_count)?.1.address());
        }
        Ok(())
    }

    // Scan whole receiver histories, including spends, independently of return order.
    // Full rescans also make a restored seed independent of the old device's cache.
    fn index(&mut self, history: &str) -> Result<Indexed> {
        let (activation, rows) = self.parse_history(history)?;
        let mut indexed = Indexed::default();
        let mut receipts = BTreeMap::new();
        let mut settled = Vec::new();
        let mut histories = vec![];
        for group in rows {
            let index = u32::try_from(indexed.keys.len()).map_err(|_| rejected())?;
            if index >= external_discovery_end(settled.iter().copied()).index() {
                return Err(rejected());
            }
            let (key, receiver) = self.derive(index)?;
            if index == 0 {
                indexed.address = receiver.address();
            }
            indexed.keys.push(key);
            let mut paid = false;
            let mut seen = BTreeSet::new();
            for row in group {
                let tx = indexed.read_mined(&row, activation, self.tip, &mut seen)?;
                let id = tx.txid();
                let offset = tx
                    .transparent_bundle()
                    .map_or(0, |bundle| bundle.vout.len());
                let parts = tx.pq_parts().ok_or_else(rejected)?;
                for (j, coin) in parts.outputs().iter().enumerate() {
                    if coin.format() == PQ_FORMAT_0
                        && coin.scheme() == receiver.scheme().byte()
                        && coin.commitment() == receiver.commitment()
                    {
                        let point = pq_outpoint(id, offset, j).ok_or_else(rejected)?;
                        if receipts.insert(point, (index, *coin)).is_some() {
                            return Err(rejected());
                        }
                        paid |= self.tip + 1 - row.height >= SETTLEMENT_DEPTH;
                    }
                }
            }
            settled.push(paid);
            histories.push(seen);
        }
        self.advance_window(&mut indexed, settled)?;
        let mut spent = BTreeSet::new();
        let mut touched = BTreeSet::new();
        for (point, (index, _)) in &receipts {
            touched.insert((*index, *point.txid()));
        }
        for (id, (height, tx)) in &indexed.transactions {
            for input in tx.pq_parts().ok_or_else(rejected)?.inputs() {
                let point = input.prevout();
                if !spent.insert(point.clone()) {
                    return Err(rejected());
                }
                if let Some((index, _)) = receipts.get(point) {
                    if indexed.transactions[point.txid()].0 > *height {
                        return Err(rejected());
                    }
                    touched.insert((*index, *id));
                }
            }
        }
        for (i, group) in histories.iter().enumerate() {
            let index = u32::try_from(i).map_err(|_| rejected())?;
            if group.iter().any(|id| !touched.contains(&(index, *id))) {
                return Err(rejected());
            }
        }
        for (point, (index, coin)) in receipts {
            if spent.contains(&point) {
                continue;
            }
            let value = coin.value().into_u64();
            indexed.total = indexed.total.checked_add(value).ok_or_else(rejected)?;
            Zatoshis::from_u64(indexed.total).map_err(|_| rejected())?;
            let (height, tx) = &indexed.transactions[point.txid()];
            if value == 0 || (tx.is_coinbase() && self.tip + 1 - *height < COINBASE_MATURITY_BLOCKS)
            {
                continue;
            }
            indexed.spendable += value;
            let key = &indexed.keys[index as usize];
            indexed.candidates.push((
                value,
                SelectedCoin::PqTransparent {
                    outpoint: point,
                    coin,
                    public_key: key.public_key,
                    origin: self.key_origin(index),
                },
            ));
        }
        indexed.candidates.sort_by_key(|c| std::cmp::Reverse(c.0));
        Ok(indexed)
    }
}

impl Context<'_> {
    fn destination(&self, recipient: &str) -> Result<Destination> {
        if recipient.is_empty() || recipient.len() > 1024 || !recipient.is_ascii() {
            return Err(rejected());
        }
        if let Some(Address::Unified(ua)) = Address::decode(&self.params, recipient) {
            if ua.expiry_height().is_some() || ua.expiry_time().is_some() {
                return Err(rejected());
            }
            if let Some(address) = ua.orchard() {
                return Ok(Destination::Ironwood {
                    network: self.params.network_type(),
                    address: *address,
                    ovk: None,
                });
            }
        }
        Destination::from_payment_address(
            &self.params,
            BlockHeight::from_u32(self.tip + 1),
            recipient,
        )
        .map_err(|_| rejected())?
        .ok_or_else(rejected)
    }

    fn prepare(&self, indexed: &Indexed, request: Request<'_>) -> Result<Reviewed> {
        if indexed.next.is_some() || request.amount.len() > 20 {
            return Err(rejected());
        }
        let dest = self.destination(request.recipient)?;
        let ironwood = matches!(dest, Destination::Ironwood { .. });
        let amount = if request.amount == "max" {
            PaymentAmount::Max
        } else {
            let n = request.amount.parse::<u64>().map_err(|_| rejected())?;
            if n == 0 || n.to_string() != request.amount {
                return Err(rejected());
            }
            PaymentAmount::Exact(Zatoshis::from_u64(n).map_err(|_| rejected())?)
        };
        let mut inputs = Vec::new();
        let mut best: Option<QuotedPayment> = None;
        for (_, coin) in &indexed.candidates {
            let SelectedCoin::PqTransparent { outpoint, .. } = coin else {
                return Err(rejected());
            };
            if indexed.transactions[outpoint.txid()].1.is_coinbase()
                && !(ironwood && matches!(amount, PaymentAmount::Max))
            {
                continue;
            }
            inputs.push(coin.clone());
            if inputs.len() > MAX_INPUTS {
                if matches!(amount, PaymentAmount::Max) {
                    return Err(rejected());
                }
                break;
            }
            let quote = match payment::propose(
                &self.params,
                (self.tip + 1).into(),
                &inputs,
                &dest,
                amount,
                None,
                &FeeRule::standard(),
            ) {
                Ok(q) => q,
                Err(payment::PaymentError::InsufficientFunds) => continue,
                Err(_) => return Err(rejected()),
            };
            if best
                .as_ref()
                .is_none_or(|old| old.recipient_value < quote.recipient_value)
            {
                best = Some(quote);
            }
            if matches!(amount, PaymentAmount::Exact(_)) {
                break;
            }
        }
        let quote = best.ok_or_else(rejected)?;
        let coins: Vec<_> = quote
            .pczt
            .pq_transparent()
            .inputs()
            .iter()
            .map(|input| {
                (
                    input.prevout_txid().to_string(),
                    input.prevout_index(),
                    indexed.transactions[input.prevout_txid()].0,
                )
            })
            .collect();
        // Rebuild a fresh local proposal at approval. Bind the human-reviewed effects
        // and outpoints, excluding randomized shielded proof and encryption bytes.
        let effects = json!([
            "zucchini/bonsai/review/v1",
            self.params.coin_type(),
            u32::from(self.account),
            indexed.address,
            self.tip,
            request.recipient,
            request.amount,
            coins,
            u32::from(quote.pczt.expiry_height()),
            quote.recipient_value.into_u64(),
            quote.change_value.into_u64(),
            quote.fee.into_u64()
        ]);
        let id = hex::encode(Sha256::digest(effects.to_string().as_bytes()));
        Ok(Reviewed {
            quote,
            id,
            ironwood,
        })
    }

    fn authorize(&mut self, indexed: Indexed, reviewed: Reviewed) -> Result<String> {
        let mut pczt = reviewed.quote.pczt;
        let funding: Vec<_> = indexed
            .transactions
            .into_values()
            .map(|(_, tx)| tx)
            .collect();
        pczt.verify_spent_coins(&funding).map_err(|_| rejected())?;
        pczt.finalize_io().map_err(|_| rejected())?;
        if reviewed.ironwood {
            let version = bundle_version_for_branch(BranchId::Nu8, orchard::ValuePool::Ironwood)
                .ok_or_else(rejected)?;
            pczt.prove(
                cached_orchard_proving_key(version.circuit_version()).map_err(|_| rejected())?,
            )
            .map_err(|_| rejected())?;
        }
        let fingerprint = self.fingerprint;
        pczt.sign_bonsai_by_origin(&fingerprint, |req, origin| {
            let key = indexed.keys.get(origin.index() as usize).ok_or(())?;
            if &self.key_origin(origin.index()) != origin || req.public_key() != key.public_key {
                return Err(());
            }
            let result = self
                .signer
                .sign(&[PqSignRequest {
                    origin: key.origin,
                    message: req.digest().to_vec(),
                    ctx: req.signing_context().to_vec(),
                }])
                .map_err(|_| ())?;
            Ok::<_, ()>(Some(result.into_iter().next().ok_or(())?.0))
        })
        .map_err(|_| rejected())?;
        let tx = pczt
            .finalize()
            .map_err(|_| rejected())?
            .extract()
            .map_err(|_| rejected())?;
        let mut raw = vec![];
        tx.write(&mut raw).map_err(|_| rejected())?;
        if tx.version() != TxVersion::V7
            || tx.consensus_branch_id() != BranchId::Nu8
            || u32::from(tx.expiry_height()) <= self.tip
            || raw.len() > 2_000_000
        {
            return Err(rejected());
        }
        Ok(json!({"raw":hex::encode(raw),"txid":tx.txid().to_string(),"expiryHeight":u32::from(tx.expiry_height())}).to_string())
    }
}
impl RecoverySeedVault {
    /// Returns this account's first regular external ZIP 333 receiver.
    /// # Errors
    /// Rejects unsupported networks, heights and accounts.
    pub fn bonsai_address(&self, network: ZcashNetwork, index: u32, tip: u32) -> Result<String> {
        Ok(Context::new(self, network, index, tip)?
            .derive(0)?
            .1
            .address())
    }

    /// Scan the contiguous discovery window, optionally quoting an exact spend.
    /// # Errors
    /// Rejects malformed histories, unsupported receivers and unaffordable spends.
    pub fn bonsai_review(
        &self,
        network: ZcashNetwork,
        index: u32,
        tip: u32,
        history: &str,
        recipient: &str,
        amount: &str,
    ) -> Result<String> {
        let mut ctx = Context::new(self, network, index, tip)?;
        let indexed = ctx.index(history)?;
        let review = if indexed.next.is_some() || (recipient.is_empty() && amount.is_empty()) {
            Value::Null
        } else {
            let reviewed = ctx.prepare(&indexed, Request { recipient, amount })?;
            let quote = reviewed.quote;
            json!({"recipient":recipient,"amountZatoshis":quote.recipient_value.into_u64().to_string(),
                "feeZatoshis":quote.fee.into_u64().to_string(),"changeZatoshis":quote.change_value.into_u64().to_string(),
                "reviewId":reviewed.id,"expiryHeight":u32::from(quote.pczt.expiry_height()),"inputCount":quote.pczt.pq_transparent().inputs().len()})
        };
        Ok(json!({"address":indexed.address,"totalZatoshis":indexed.total.to_string(),"spendableZatoshis":indexed.spendable.to_string(),
                  "nextAddress":indexed.next,"review":review}).to_string())
    }

    /// Sign only the locally reconstructed, previously reviewed transaction.
    /// # Errors
    /// Rejects incomplete scans, changed effects or a failed proof/signature.
    #[allow(clippy::too_many_arguments)]
    pub fn bonsai_sign(
        &self,
        network: ZcashNetwork,
        index: u32,
        tip: u32,
        history: &str,
        recipient: &str,
        amount: &str,
        id: &str,
    ) -> Result<String> {
        let mut ctx = Context::new(self, network, index, tip)?;
        let indexed = ctx.index(history)?;
        let reviewed = ctx.prepare(&indexed, Request { recipient, amount })?;
        if reviewed.id != id {
            return Err(rejected());
        }
        ctx.authorize(indexed, reviewed)
    }
}

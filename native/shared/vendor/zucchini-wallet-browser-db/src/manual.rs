//! Wallet-initiated sends. Never infer transparent spending authority from a recipient.
use super::*;
use transparent::keys::{IncomingViewingKey, TransparentKeyScope};
use zcash_client_backend::data_api::{
    InputSource,
    wallet::{
        input_selection::{LockFilter, SpendPolicy, TransparentSpendPolicy},
        propose_transfer,
    },
};
use zcash_primitives::transaction::fees::{FeeRule, transparent::InputSize, zip317};
use zucchini_wallet_vault::RecoverySeedVault;

type ResultDb<T> = Result<T, BrowserWalletDbError>;
fn invalid() -> BrowserWalletDbError {
    BrowserWalletDbError::Protocol("The selected source cannot fund this payment".into())
}
fn fail(e: impl fmt::Display) -> BrowserWalletDbError {
    BrowserWalletDbError::Protocol(e.to_string())
}
type ManualProposal = Proposal<StandardFeeRule, ReceivedNoteId>;
impl BrowserWalletDb {
    fn legacy_address(&self) -> ResultDb<TransparentAddress> {
        let db = wallet_database(&self.connection, zcash_network(self.network));
        db.get_account(single_account_id(&db)?)
            .map_err(fail)?
            .ok_or_else(invalid)?
            .ufvk()
            .and_then(|k| k.p2pkh())
            .ok_or_else(invalid)?
            .derive_external_ivk()
            .map(|ivk| ivk.default_address().0)
            .map_err(|_| invalid())
    }

    fn available_public(
        &self,
        address: &TransparentAddress,
        filter: CoinbaseFilter,
    ) -> ResultDb<(BlockHeight, u64, usize)> {
        let db = wallet_database(&self.connection, zcash_network(self.network));
        let next = u32::from(db.chain_height().map_err(fail)?.ok_or_else(invalid)?)
            .checked_add(1)
            .ok_or_else(invalid)?;
        let outputs = db
            .get_spendable_transparent_outputs(
                address,
                next.into(),
                ConfirmationsPolicy::default(),
                filter,
                LockFilter::Policy(&LockedInputPolicy::Exclude),
            )
            .map_err(fail)?;
        let total = outputs
            .iter()
            .try_fold(0u64, |sum, o| sum.checked_add(o.value().into_u64()))
            .ok_or_else(invalid)?;
        Ok((BlockHeight::from_u32(next), total, outputs.len()))
    }

    /// Returns only unlocked non-coinbase outputs at the primary external P2PKH address.
    ///
    /// # Errors
    /// Requires a wallet account and chain tip.
    pub fn legacy_spendable_zatoshis(&self) -> ResultDb<u64> {
        self.available_public(&self.legacy_address()?, CoinbaseFilter::NonCoinbaseOnly)
            .map(|x| x.1)
    }

    fn public_max(&self, address: &Address) -> ResultDb<u64> {
        let (target, total, count) =
            self.available_public(&self.legacy_address()?, CoinbaseFilter::NonCoinbaseOnly)?;
        // A candidate only. The actual selected proposal must agree exactly, with no change.
        let (outputs, sapling, shielded) = match address {
            Address::Transparent(_) => (vec![zip317::P2PKH_STANDARD_OUTPUT_SIZE], 0, 0),
            Address::Sapling(_) => (vec![], 2, 0),
            Address::Unified(_) => (vec![], 0, 2),
            Address::Tex(_) => return Err(invalid()),
        };
        let fee = zip317::FeeRule::standard()
            .fee_required(
                &zcash_network(self.network),
                target,
                (0..count).map(|_| InputSize::STANDARD_P2PKH),
                outputs,
                0,
                sapling,
                shielded,
                0,
            )
            .map_err(fail)?;
        total
            .checked_sub(fee.into_u64())
            .filter(|v| *v > 0)
            .ok_or_else(invalid)
    }

    fn public_proposal(
        &mut self,
        address: &Address,
        amount: Zatoshis,
        memo: Option<MemoBytes>,
        max: bool,
    ) -> ResultDb<ManualProposal> {
        let params = zcash_network(self.network);
        let source = self.legacy_address()?;
        let expected = if max {
            Some(self.legacy_spendable_zatoshis()?)
        } else {
            None
        };
        // A TEX invoice pays the corresponding P2PKH output. Convert ONLY inside
        // this explicit, single-address, non-coinbase, transparent-only policy.
        let dest = match address {
            Address::Tex(data) => Address::Transparent(TransparentAddress::PublicKeyHash(*data)),
            other => other.clone(),
        };
        let payment = zip321::Payment::new(
            dest.to_zcash_address(&params),
            Some(amount),
            memo,
            None,
            None,
            vec![],
        )
        .map_err(fail)?;
        let request = TransactionRequest::new(vec![payment]).map_err(fail)?;
        let mut db = wallet_database(&mut self.connection, params);
        let account = single_account_id(&db)?;
        let policy = SpendPolicy::shielded_pools([])
            .with_transparent(TransparentSpendPolicy::from_one_address(source));
        let proposal =
            propose_transfer::<_, _, _, _, zcash_client_sqlite::wallet::commitment_tree::Error>(
                &mut db,
                &params,
                account,
                &GreedyInputSelector::new(),
                &SingleOutputChangeStrategy::new(
                    StandardFeeRule::Zip317,
                    None,
                    ShieldedPool::Ironwood,
                    DustOutputPolicy::default(),
                ),
                request,
                ConfirmationsPolicy::default(),
                &policy,
                None,
                None,
            )
            .map_err(fail)?;
        let step = proposal.steps().first();
        if proposal.steps().len() != 1
            || step.shielded_inputs().is_some()
            || step.transparent_inputs().is_empty()
            || step
                .transparent_inputs()
                .iter()
                .any(|o| o.recipient_address() != &source)
            || expected.is_some_and(|total| {
                !step.balance().proposed_change().is_empty()
                    || amount
                        .into_u64()
                        .checked_add(step.balance().fee_required().into_u64())
                        != Some(total)
            })
        {
            return Err(invalid());
        }
        Ok(proposal)
    }

    /// Create a manual send with an explicit source. Website and automated sends
    /// continue using the single-transaction shielded interface.
    ///
    /// # Errors
    /// Rejects ambiguous requests, unsupported source/recipient combinations and stale funds.
    pub fn propose_manual_transfer(
        &mut self,
        recipient: &str,
        amount_zatoshis: Option<u64>,
        memo_utf8: Option<&[u8]>,
        send_max: bool,
        from_transparent: bool,
    ) -> ResultDb<BrowserZcashTransferProposal> {
        let params = zcash_network(self.network);
        let fallback = if send_max {
            if amount_zatoshis.is_some() || recipient.starts_with("zcash:") {
                return Err(invalid());
            }
            let dest = Address::decode(&params, recipient).ok_or_else(invalid)?;
            if matches!(dest, Address::Tex(_)) {
                return Err(fail("Enter an exact amount for an exchange address"));
            }
            if !from_transparent {
                return self.propose_max_transfer(recipient, memo_utf8);
            }
            Some(self.public_max(&dest)?)
        } else {
            amount_zatoshis
        };
        let (address, amount, memo, memo_text) =
            parse_transfer_request(params, recipient, fallback, memo_utf8)?;
        if matches!(address, Address::Tex(_)) && memo.is_some() {
            return Err(fail("An exchange address cannot receive a memo"));
        }
        let encoded = address.encode(&params);
        if from_transparent {
            let proposal = self.public_proposal(&address, amount, memo, send_max)?;
            let review =
                transfer_review_from_proposal(&proposal, encoded, amount, memo_text, send_max)?;
            return Ok(BrowserZcashTransferProposal { proposal, review });
        }
        if !matches!(address, Address::Tex(_)) {
            return self.propose_transfer(recipient, amount_zatoshis, memo_utf8);
        }
        let mut db = wallet_database(&mut self.connection, params);
        let account = single_account_id(&db)?;
        let proposal = propose_standard_transfer_to_address::<
            _,
            _,
            zcash_client_sqlite::wallet::commitment_tree::Error,
        >(
            &mut db,
            &params,
            StandardFeeRule::Zip317,
            account,
            ConfirmationsPolicy::default(),
            &address,
            amount,
            None,
            None,
            ShieldedPool::Ironwood,
            None,
            None,
        )
        .map_err(fail)?;
        let review = exchange_review(&proposal, encoded, amount.into_u64())?;
        Ok(BrowserZcashTransferProposal { proposal, review })
    }

    /// Prove both linked transactions and check the actual signed outpoint and payment.
    ///
    /// # Errors
    /// Rejects anything except the reviewed two-step payment from this account.
    pub fn authorize_tex_transfer(
        &mut self,
        proposal: &BrowserZcashTransferProposal,
        vault: &RecoverySeedVault,
    ) -> ResultDb<(
        BrowserZcashAuthorizedTransaction,
        BrowserZcashAuthorizedTransaction,
    )> {
        let params = zcash_network(self.network);
        let review = &proposal.review;
        let Some(Address::Tex(data)) = Address::decode(&params, &review.recipient) else {
            return Err(invalid());
        };
        if review.second_fee_zatoshis.is_none() {
            return Err(invalid());
        }
        let mut db = wallet_database(&mut self.connection, params);
        let ufvk = vault
            .zcash_unified_full_viewing_key(self.network, 0)
            .map_err(fail)?;
        if db.get_account_for_ufvk(&ufvk).map_err(fail)?.is_none() {
            return Err(invalid());
        }
        let [parent, child] = vault
            .authorize_tex_exchange(self.network, 0, &mut db, &proposal.proposal)
            .map_err(fail)?;
        let load = |id: TxId| -> ResultDb<_> {
            let txid = id.to_string();
            let raw_transaction = self.transaction_bytes(&txid)?;
            let tx = parse_mined_transaction(
                params,
                BlockHeight::from_u32(review.target_height),
                &raw_transaction,
            )?;
            if tx.txid() != id {
                return Err(invalid());
            }
            Ok((
                tx,
                BrowserZcashAuthorizedTransaction {
                    txid,
                    raw_transaction,
                },
            ))
        };
        let (first, a) = load(parent)?;
        let (last, b) = load(child)?;
        let x = first.transparent_bundle().ok_or_else(invalid)?;
        let y = last.transparent_bundle().ok_or_else(invalid)?;
        let first_fee = first
            .fee_paid(|_| Ok::<_, zcash_protocol::value::BalanceError>(None))
            .map_err(fail)?
            .map(Zatoshis::into_u64);
        if first_fee != review.first_fee_zatoshis
            || first.expiry_height() != last.expiry_height()
            || !x.vin.is_empty()
            || x.vout.len() != 1
            || y.vin.len() != 1
            || y.vout.len() != 1
            || y.vin[0].prevout() != &OutPoint::new(*parent.as_ref(), 0)
            || y.vout[0].recipient_address() != Some(TransparentAddress::PublicKeyHash(data))
            || y.vout[0].value().into_u64() != review.amount_zatoshis
            || x.vout[0]
                .value()
                .into_u64()
                .checked_sub(review.amount_zatoshis)
                != review.second_fee_zatoshis
            || last.sapling_bundle().is_some()
            || last.orchard_bundle().is_some()
            || last.ironwood_bundle().is_some()
        {
            return Err(invalid());
        }
        Ok((a, b))
    }

    /// Authorize a reviewed shielding transaction, selecting the refund key only
    /// for an address in the wallet's ZIP 320 scope.
    ///
    /// # Errors
    /// Fails closed if the selected address is not a recognized wallet address.
    pub fn authorize_shielding_pczt(
        &self,
        proposal: &BrowserZcashShieldingProposal,
        vault: &RecoverySeedVault,
        pczt: pczt::Pczt,
    ) -> ResultDb<pczt::Pczt> {
        let params = zcash_network(self.network);
        let addr = TransparentAddress::decode(&params, &proposal.review.from_address)
            .map_err(|_| invalid())?;
        if addr == self.legacy_address()? {
            return vault
                .authorize_zcash_pczt(self.network, 0, pczt)
                .map_err(fail);
        }
        let db = wallet_database(&self.connection, params);
        let meta = db
            .get_transparent_address_metadata(single_account_id(&db)?, &addr)
            .map_err(fail)?
            .ok_or_else(invalid)?;
        if meta.scope() != Some(TransparentKeyScope::EPHEMERAL) {
            return Err(invalid());
        }
        let child = meta.address_index().ok_or_else(invalid)?.index();
        vault
            .authorize_tex_refund_pczt(self.network, 0, child, pczt)
            .map_err(fail)
    }

    /// List issued return receivers. Include the deterministic recovery gap only
    /// after separate consent. No networking is performed here.
    ///
    /// # Errors
    /// Returns an error if the one-account invariant or key scope fails.
    pub fn tex_receivers(&self, include_gap: bool) -> ResultDb<Vec<String>> {
        let params = zcash_network(self.network);
        let db = wallet_database(&self.connection, params);
        let account = single_account_id(&db)?;
        // Known but unexposed addresses are not returned by the production
        // WalletRead API. Use the pinned SQLite schema, read-only, like history.
        let mut stmt=self.connection.prepare_cached("SELECT cached_transparent_receiver_address FROM addresses WHERE key_scope=2 AND cached_transparent_receiver_address IS NOT NULL AND (?1 OR exposed_at_height IS NOT NULL) ORDER BY transparent_child_index")?;
        let rows = stmt.query_map([include_gap], |r| r.get::<_, String>(0))?;
        let mut result = vec![];
        for row in rows {
            let address = row?;
            let decoded = TransparentAddress::decode(&params, &address).map_err(|_| invalid())?;
            let meta = db
                .get_transparent_address_metadata(account, &decoded)
                .map_err(fail)?
                .ok_or_else(invalid)?;
            if meta.scope() != Some(TransparentKeyScope::EPHEMERAL) {
                return Err(invalid());
            }
            result.push(address);
        }
        Ok(result)
    }

    /// Each spendable return must be shielded separately. The backend excludes
    /// spent, reserved and potentially in-flight internal exchange outputs.
    ///
    /// # Errors
    /// Fails on stale or malformed wallet data.
    pub fn tex_refunds(&self) -> ResultDb<Vec<(String, u64)>> {
        let mut values = vec![];
        for address in self.tex_receivers(false)? {
            let addr = TransparentAddress::decode(&zcash_network(self.network), &address)
                .map_err(|_| invalid())?;
            let (_, amount, _) =
                self.available_public(&addr, CoinbaseFilter::AllTransparentOutputs)?;
            if amount > 0 {
                values.push((address, amount));
            }
        }
        Ok(values)
    }
}

fn exchange_review(
    proposal: &ManualProposal,
    recipient: String,
    amount_zatoshis: u64,
) -> ResultDb<BrowserZcashTransferReview> {
    let first = proposal.steps().first();
    let last = proposal.steps().last();
    let a = first.balance().fee_required().into_u64();
    let b = last.balance().fee_required().into_u64();
    let bridge = first
        .balance()
        .proposed_change()
        .iter()
        .find(|c| c.is_ephemeral())
        .ok_or_else(invalid)?;
    if proposal.steps().len() != 2
        || first.shielded_inputs().is_none()
        || !first.transparent_inputs().is_empty()
        || !first.payment_pools().is_empty()
        || last.payment_pools().get(&0) != Some(&PoolType::TRANSPARENT)
        || last.prior_step_inputs().len() != 1
        || bridge.value().into_u64().checked_sub(b) != Some(amount_zatoshis)
    {
        return Err(invalid());
    }
    let source_pools = [PoolType::SAPLING, PoolType::ORCHARD, PoolType::IRONWOOD]
        .into_iter()
        .filter(|p| first.input_count_in_pool(*p) > 0)
        .map(pool_name)
        .collect();
    let change_pools = first
        .balance()
        .proposed_change()
        .iter()
        .filter(|c| !c.is_ephemeral())
        .map(|c| pool_name(c.output_pool()))
        .collect();
    // Up to 512 bytes for the single signed P2PKH input and output.
    let estimated_size_bytes = None;
    Ok(BrowserZcashTransferReview {
        recipient,
        amount_zatoshis,
        memo: None,
        fee_zatoshis: a.checked_add(b).ok_or_else(invalid)?,
        first_fee_zatoshis: Some(a),
        second_fee_zatoshis: Some(b),
        target_height: proposal.min_target_height().into(),
        estimated_size_bytes,
        source_pools,
        destination_pool: pool_name(PoolType::TRANSPARENT),
        change_pools,
        send_max: false,
    })
}

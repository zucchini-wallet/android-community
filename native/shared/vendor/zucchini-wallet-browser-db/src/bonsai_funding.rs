//! Manual unshielding to a single ZIP 273 address. Ordinary UAs, legacy
//! transparent sends and TEX never get routed through this builder.
use super::*;
use orchard::keys::Scope;
use std::{cmp::Reverse, collections::HashMap};
use zcash_client_backend::{
    data_api::{
        InputSource, SentTransaction, SentTransactionOutput, TargetValue, WalletCommitmentTrees,
        wallet::input_selection::LockFilter,
    },
    pq_transparent::payment::{
        self, Change, Destination, PaymentAmount, PaymentError, QuotedPayment, SelectedCoin,
    },
    wallet::{Note, Recipient},
};
use zcash_primitives::transaction::{components::orchard::ACTION_SIZE, fees::zip317::FeeRule};
use zcash_protocol::consensus::{
    NU8_GLOBAL_SHIELDED_BUDGET, NU8_ORCHARD_PROTOCOL_BLOCK_ACTION_LIMIT, NetworkUpgrade, Parameters,
};
use zucchini_wallet_vault::RecoverySeedVault;

type ResultDb<T> = Result<T, BrowserWalletDbError>;
fn invalid() -> BrowserWalletDbError {
    BrowserWalletDbError::Protocol("Invalid or stale Ironwood to Bonsai payment".into())
}
fn insufficient() -> BrowserWalletDbError {
    BrowserWalletDbError::Protocol(
        "Insufficient spendable Ironwood for this payment and fee".into(),
    )
}
fn fail(e: impl fmt::Display) -> BrowserWalletDbError {
    BrowserWalletDbError::Protocol(e.to_string())
}

/// Retains the exact reviewed effects. Paths, note plaintexts, and proving
/// requests are rebuilt locally at signing and never returned to the client.
#[derive(Clone, PartialEq, Eq)]
pub struct BrowserBonsaiFundingProposal {
    review: BrowserZcashTransferReview,
    change: u64,
    tip_hash: [u8; 32],
    spends: BTreeSet<[u8; 32]>,
}
impl fmt::Debug for BrowserBonsaiFundingProposal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserBonsaiFundingProposal")
            .finish_non_exhaustive()
    }
}
impl BrowserBonsaiFundingProposal {
    #[must_use]
    pub fn review(&self) -> &BrowserZcashTransferReview {
        &self.review
    }
    #[must_use]
    pub fn change_zatoshis(&self) -> u64 {
        self.change
    }
}

fn select(
    coins: &[SelectedCoin],
    mut price: impl FnMut(&[SelectedCoin]) -> Result<QuotedPayment, PaymentError>,
    amount: PaymentAmount,
) -> ResultDb<QuotedPayment> {
    let mut best: Option<QuotedPayment> = None;
    let mut available = 0u64;
    for (i, coin) in coins.iter().enumerate() {
        let SelectedCoin::Ironwood { note, .. } = coin else {
            return Err(invalid());
        };
        available = available
            .checked_add(note.value().inner())
            .ok_or_else(invalid)?;
        let count = match amount {
            PaymentAmount::Exact(n) if available <= n.into_u64() => continue,
            PaymentAmount::Exact(_) => i + 1,
            PaymentAmount::Max => coins.len() - i,
        };
        match price(&coins[..count]) {
            Ok(next) if matches!(amount, PaymentAmount::Exact(_)) => return Ok(next),
            Ok(next) => {
                if best
                    .as_ref()
                    .is_some_and(|q| q.recipient_value >= next.recipient_value)
                {
                    break;
                }
                best = Some(next);
            }
            Err(PaymentError::InsufficientFunds) if best.is_some() => break,
            Err(PaymentError::InsufficientFunds) => {}
            Err(_) => return Err(invalid()),
        }
    }
    best.ok_or_else(insufficient)
}

impl BrowserWalletDb {
    /// True only for a standalone canonical Bonsai address on this network.
    #[must_use]
    pub fn is_bonsai_recipient(&self, recipient: &str) -> bool {
        let params = zcash_network(self.network);
        params
            .activation_height(NetworkUpgrade::Nu8)
            .is_some_and(|activation| {
                matches!(Destination::from_payment_address(&params,activation,recipient),
                Ok(Some(Destination::PqTransparent(r))) if r.address()==recipient)
            })
    }

    /// Spendable Ironwood only, after confirmation and pending-spend exclusions.
    /// # Errors
    /// Returns an error for an unreadable database or missing account.
    pub fn ironwood_spendable_zatoshis(&self) -> ResultDb<u64> {
        let db = wallet_database(&self.connection, zcash_network(self.network));
        let Some(summary) = db
            .get_wallet_summary(ConfirmationsPolicy::default())
            .map_err(fail)?
        else {
            return Ok(0);
        };
        let balance = summary
            .account_balances()
            .get(&single_account_id(&db)?)
            .ok_or_else(invalid)?;
        Ok(balance.ironwood_balance().spendable_value().into_u64())
    }

    /// # Errors
    /// Rejects ambiguous amounts, unsupported recipients and insufficient funds.
    pub fn propose_ironwood_bonsai(
        &mut self,
        recipient: &str,
        amount_zatoshis: Option<u64>,
        send_max: bool,
    ) -> ResultDb<BrowserBonsaiFundingProposal> {
        self.quote_bonsai(recipient, amount_zatoshis, send_max)
            .map(|p| p.0)
    }

    fn ironwood_inputs(&mut self, next: BlockHeight) -> ResultDb<(Vec<SelectedCoin>, Change)> {
        let params = zcash_network(self.network);
        let mut db = wallet_database(&mut self.connection, params);
        let account = single_account_id(&db)?;
        let policy = ConfirmationsPolicy::default();
        let fvk = db
            .get_account(account)
            .map_err(fail)?
            .and_then(|a| a.ufvk()?.orchard().cloned())
            .ok_or_else(invalid)?;
        let mut notes = db
            .select_spendable_notes(
                account,
                TargetValue::AllFunds(MaxSpendMode::MaxSpendable),
                &[ShieldedPool::Ironwood],
                next.into(),
                policy,
                &[],
                LockFilter::Policy(&LockedInputPolicy::Exclude),
            )
            .map_err(fail)?
            .take_ironwood();
        notes.retain(|n| n.one_time_key_id().is_none());
        if notes.is_empty() {
            return Err(insufficient());
        }
        notes.sort_by_key(|n| {
            (
                Reverse(n.note().value().inner()),
                n.note_commitment_tree_position(),
            )
        });
        notes.truncate(NU8_GLOBAL_SHIELDED_BUDGET.min(NU8_ORCHARD_PROTOCOL_BLOCK_ACTION_LIMIT));
        let (target, anchor) = db
            .get_target_and_anchor_heights(policy.trusted())
            .map_err(fail)?
            .ok_or_else(insufficient)?;
        if BlockHeight::from(target) != next {
            return Err(invalid());
        }
        // Only Ironwood witnesses are required. A sender does not need to publish
        // its own Bonsai address list to pay a public receiver.
        let paths = db
            .with_ironwood_tree_mut(|tree| {
                notes
                    .iter()
                    .map(|n| {
                        tree.witness_at_checkpoint_id_caching(
                            n.note_commitment_tree_position(),
                            &anchor,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        let coins = notes
            .iter()
            .zip(paths)
            .map(|(n, p)| {
                Ok(SelectedCoin::Ironwood {
                    note: *n.note(),
                    path: p.ok_or_else(invalid)?.into(),
                    fvk: fvk.clone(),
                })
            })
            .collect::<ResultDb<Vec<_>>>()?;
        let change = Change::Ironwood {
            network: params.network_type(),
            address: fvk.address_at(0u32, Scope::Internal),
            ovk: Some(fvk.to_ovk(Scope::Internal)),
        };
        Ok((coins, change))
    }

    fn quote_bonsai(
        &mut self,
        recipient: &str,
        amount_zatoshis: Option<u64>,
        send_max: bool,
    ) -> ResultDb<(BrowserBonsaiFundingProposal, QuotedPayment)> {
        let amount = match (amount_zatoshis, send_max) {
            (None, true) => PaymentAmount::Max,
            (Some(n), false) if n > 0 => {
                PaymentAmount::Exact(Zatoshis::from_u64(n).map_err(|_| invalid())?)
            }
            _ => return Err(invalid()),
        };
        let params = zcash_network(self.network);
        let tip = self
            .wallet_summary()?
            .ok_or_else(invalid)?
            .fully_scanned_height;
        let db = wallet_database(&self.connection, params);
        let next = BlockHeight::from_u32(
            u32::from(db.chain_height().map_err(fail)?.ok_or_else(invalid)?)
                .checked_add(1)
                .ok_or_else(invalid)?,
        );
        if !params.is_nu_active(NetworkUpgrade::Nu8, tip.into()) || u32::from(next) - 1 != tip {
            return Err(BrowserWalletDbError::Protocol(
                "Sync past the NU8 activation block to use Bonsai.".into(),
            ));
        }
        let tip_hash = db
            .get_block_hash(tip.into())
            .map_err(fail)?
            .ok_or_else(invalid)?
            .0;
        let dest = Destination::from_payment_address(&params, next, recipient)
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        if !matches!(&dest,Destination::PqTransparent(r) if r.address()==recipient) {
            return Err(invalid());
        }
        let (coins, change) = self.ironwood_inputs(next)?;
        let quote = select(
            &coins,
            |inputs| {
                payment::propose(
                    &params,
                    next,
                    inputs,
                    &dest,
                    amount,
                    Some(&change),
                    &FeeRule::standard(),
                )
            },
            amount,
        )?;
        let spends = quote
            .pczt
            .ironwood_spend_nullifiers()
            .map_err(|_| invalid())?
            .into_iter()
            .map(orchard::note::Nullifier::to_bytes)
            .collect::<BTreeSet<_>>();
        let actions = spends.len().max(2);
        let limit =
            512 + orchard::Proof::expected_proof_size(actions) + actions * (ACTION_SIZE + 64);
        let change = quote.change_value.into_u64();
        let fee = quote.pczt.fee().map_err(|_| invalid())?;
        if spends.is_empty()
            || fee != quote.fee
            || limit > zcash_protocol::constants::MAX_BLOCK_BYTES
            || (send_max && change != 0)
            || amount_zatoshis.is_some_and(|a| a != quote.recipient_value.into_u64())
        {
            return Err(invalid());
        }
        let review = BrowserZcashTransferReview {
            recipient: recipient.into(),
            amount_zatoshis: quote.recipient_value.into_u64(),
            memo: None,
            fee_zatoshis: fee.into_u64(),
            first_fee_zatoshis: None,
            second_fee_zatoshis: None,
            target_height: next.into(),
            estimated_size_bytes: Some(u32::try_from(limit).map_err(|_| invalid())?),
            source_pools: vec!["ironwood".into()],
            destination_pool: "transparent".into(),
            change_pools: if change > 0 {
                vec!["ironwood".into()]
            } else {
                vec![]
            },
            send_max,
        };
        Ok((
            BrowserBonsaiFundingProposal {
                review,
                change,
                tip_hash,
                spends,
            },
            quote,
        ))
    }

    /// Store the signed transaction, spent nullifiers, recipient and shielded change
    /// atomically. Submission always uses the original stored bytes.
    /// # Errors
    /// Refuses a changed tip, input set, destination, amount, fee, key or change.
    pub fn authorize_ironwood_bonsai(
        &mut self,
        proposal: &BrowserBonsaiFundingProposal,
        vault: &RecoverySeedVault,
    ) -> ResultDb<BrowserZcashAuthorizedTransaction> {
        let review = &proposal.review;
        let (fresh, quote) = self.quote_bonsai(
            &review.recipient,
            (!review.send_max).then_some(review.amount_zatoshis),
            review.send_max,
        )?;
        if &fresh != proposal {
            return Err(invalid());
        }
        let params = zcash_network(self.network);
        let mut db = wallet_database(&mut self.connection, params);
        let account = single_account_id(&db)?;
        let ufvk = vault
            .zcash_unified_full_viewing_key(self.network, 0)
            .map_err(fail)?;
        if db.get_account_for_ufvk(&ufvk).map_err(fail)?.is_none() {
            return Err(invalid());
        }
        let address = Address::decode(&params, &review.recipient).ok_or_else(invalid)?;
        let target = BlockHeight::from_u32(review.target_height);
        let fee = quote.fee;
        let mut outputs = vec![SentTransactionOutput::from_parts(
            0,
            Recipient::External {
                recipient_address: address.to_zcash_address(&params),
                output_pool: PoolType::Transparent,
            },
            quote.recipient_value,
            None,
        )];
        let tx = vault
            .sign_ironwood_bonsai(self.network, target, &review.recipient, quote)
            .map_err(fail)?;
        let mut raw_transaction = Vec::new();
        tx.write(&mut raw_transaction).map_err(fail)?;
        if raw_transaction.len() > review.estimated_size_bytes.ok_or_else(invalid)? as usize {
            return Err(invalid());
        }
        let decoded = zcash_client_backend::decrypt_transaction(
            &params,
            None,
            Some(target - 1),
            &tx,
            &HashMap::from([(account, ufvk)]),
        );
        let changes = decoded.ironwood_outputs();
        if changes.len() != usize::from(proposal.change > 0) {
            return Err(invalid());
        }
        for output in changes {
            let (note, pool) = *output.note();
            if note.value().inner() != proposal.change || pool != orchard::ValuePool::Ironwood {
                return Err(invalid());
            }
            outputs.push(SentTransactionOutput::from_parts(
                output.index(),
                Recipient::InternalShielded {
                    receiving_account: account,
                    external_address: None,
                    note: Box::new(Note::Orchard { note, pool }),
                },
                Zatoshis::from_u64(proposal.change).map_err(|_| invalid())?,
                Some(output.memo().clone()),
            ));
        }
        let sent = SentTransaction::new(
            &tx,
            BrowserClock.now().into(),
            target.into(),
            account,
            &outputs,
            fee,
            &[],
        );
        db.store_transactions_to_be_sent(&[sent]).map_err(fail)?;
        Ok(BrowserZcashAuthorizedTransaction {
            txid: tx.txid().to_string(),
            raw_transaction,
        })
    }
}

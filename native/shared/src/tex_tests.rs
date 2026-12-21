//! Synthetic, offline NU8 fixtures. The only transport used here is a test closure.
use super::*;
use orchard::{
    keys::Scope as OrchardScope,
    note::Nullifier as OrchardNullifier,
    note_encryption::{OrchardDomain, testing::fake_compact_action},
    value::NoteValue as OrchardNoteValue,
};
use zcash_client_backend::proto::{
    compact_formats::{ChainMetadata, CompactBlock, CompactOrchardAction, CompactTx},
    service::GetAddressUtxosReply,
};
use zcash_keys::encoding::AddressCodec;
use zcash_note_encryption::ShieldedOutput;
use zcash_script::script;

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn funded(path: PathBuf) -> Session {
    test_session(path, false)
}

fn test_session(path: PathBuf, ironwood: bool) -> Session {
    let network = Network::Mainnet;
    let vault = RecoverySeedVault::from_mnemonic(WORDS, "").unwrap();
    let viewing_key = vault.zcash_unified_full_viewing_key(network, 0).unwrap();
    let account = vault.zcash_account(network, 0).unwrap();
    let checkpoint_height = 3_685_000u64;
    let checkpoint = TreeState {
        network: "main".to_owned(),
        height: checkpoint_height,
        hash: "00".repeat(32),
        ..TreeState::default()
    }
    .encode_to_vec();
    let orchard_key = viewing_key.orchard().unwrap();
    let orchard_address = orchard_key.address_at(0u32, OrchardScope::External);
    let nullifier: OrchardNullifier = Option::from(OrchardNullifier::from_bytes(&[0; 32])).unwrap();
    let compact_action = if ironwood {
        use orchard::{
            note::{ExtractedNoteCommitment, Note, NoteVersion, RandomSeed, Rho},
            note_encryption::{IronwoodDomain, IronwoodNoteEncryption},
        };
        use zcash_note_encryption::Domain;
        let rho = Rho::from_bytes(&nullifier.to_bytes()).unwrap();
        let seed = RandomSeed::from_bytes([0x37; 32], &rho).unwrap();
        let note = Note::from_parts(
            orchard_address,
            OrchardNoteValue::from_raw(500_000),
            rho,
            seed,
            NoteVersion::V3,
        )
        .unwrap();
        let enc = IronwoodNoteEncryption::new(None, note, [0; 512]);
        CompactOrchardAction {
            nullifier: nullifier.to_bytes().to_vec(),
            cmx: ExtractedNoteCommitment::from(note.commitment())
                .to_bytes()
                .to_vec(),
            ephemeral_key: IronwoodDomain::epk_bytes(enc.epk()).0.to_vec(),
            ciphertext: enc.encrypt_note_plaintext()[..52].to_vec(),
        }
    } else {
        let (action, _) = fake_compact_action(
            &mut rand::rng(),
            nullifier,
            orchard_address,
            OrchardNoteValue::from_raw(500_000),
            None,
        );
        CompactOrchardAction {
            nullifier: action.nullifier().to_bytes().to_vec(),
            cmx: action.cmx().to_bytes().to_vec(),
            ephemeral_key: ShieldedOutput::<OrchardDomain, 52>::ephemeral_key(&action)
                .0
                .to_vec(),
            ciphertext: ShieldedOutput::<OrchardDomain, 52>::enc_ciphertext(&action)[..52].to_vec(),
        }
    };
    let mut previous_hash = vec![0; 32];
    let mut blocks = Vec::new();
    for height in (checkpoint_height + 1)..=(checkpoint_height + 12) {
        let hash = vec![u8::try_from(height - checkpoint_height).unwrap(); 32];
        let mut block = CompactBlock {
            chain_metadata: Some(ChainMetadata {
                ironwood_commitment_tree_size: u32::from(ironwood),
                orchard_commitment_tree_size: u32::from(!ironwood),
                sapling_commitment_tree_size: 0,
            }),
            hash: hash.clone(),
            height,
            prev_hash: previous_hash,
            ..CompactBlock::default()
        };
        if height == checkpoint_height + 1 {
            block.vtx.push(CompactTx {
                actions: if ironwood {
                    vec![]
                } else {
                    vec![compact_action.clone()]
                },
                ironwood_actions: if ironwood {
                    vec![compact_action.clone()]
                } else {
                    vec![]
                },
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
    assert_eq!(
        if ironwood {
            summary.ironwood_balance_zatoshis
        } else {
            summary.orchard_balance_zatoshis
        },
        500_000
    );
    assert_eq!(summary.shielded_spendable_balance_zatoshis, 500_000);

    let mut session = Session {
        vault,
        db: database,
        network,
        address: account.unified_address,
        path: Some(path),
        birthday: checkpoint_height as u32 + 1,
        generation: 0,
        tip: Some(checkpoint_height as u32 + 12),
        last_sync: Some(Instant::now()),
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
    persist(&mut session).unwrap();
    session
}

fn request(s: &Session, public: bool) -> Request {
    serde_json::from_value(json!({
        "operation":"proposeManual", "amountZatoshis":120_000,
        "recipient":Address::Tex([0x3b;20]).encode(&s.network.consensus_parameters()),
        "sourcePool":if public {"transparent"} else {"shielded"}, "allowTransparent":true
    }))
    .unwrap()
}

fn reopen(s: &mut Session) {
    let bytes = fs::read(s.path.as_ref().unwrap()).unwrap();
    let snapshot = s
        .vault
        .decrypt_zcash_database_snapshot(s.network, 0, &bytes)
        .unwrap();
    s.db = BrowserWalletDb::restore(s.network, &snapshot.database).unwrap();
    s.generation = snapshot.generation;
    s.proposal = None;
}

#[test]
fn requires_consent_manual_context_and_exact_amount() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = funded(dir.path().join("private"));
    let mut r = request(&s, false);
    r.allow_transparent = None;
    assert_eq!(
        propose(&r, &mut s).unwrap_err().0,
        "transparent_disclosure_required"
    );
    assert_eq!(
        scan_refunds(&r, &mut s).unwrap_err().0,
        "privacy_consent_required"
    );
    r.allow_transparent = Some(true);
    r.memo = Some("private note".into());
    assert_eq!(propose(&r, &mut s).unwrap_err().0, "invalid_request");
    r.memo = None;
    r.amount_zatoshis = None;
    r.operation = "proposeManualMax".into();
    assert_eq!(propose(&r, &mut s).unwrap_err().0, "invalid_request");
    r.context_kind = Some("swap_deposit".into());
    assert_eq!(propose(&r, &mut s).unwrap_err().0, "invalid_context");
    assert_eq!(
        propose(&request(&s, true), &mut s).unwrap_err().0,
        "transparent_sync_required"
    );
    assert!(s.proposal.is_none());
}

#[test]
fn legacy_tex_review_is_direct_with_its_own_balance() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = funded(dir.path().join("legacy"));
    let r = request(&s, true);
    let address = s
        .vault
        .zcash_account(s.network, 0)
        .unwrap()
        .transparent_address;
    let source = transparent::address::TransparentAddress::decode(
        &s.network.consensus_parameters(),
        &address,
    )
    .unwrap();
    let output = GetAddressUtxosReply {
        pq: None,
        address: address.clone(),
        txid: vec![0x44; 32],
        index: 0,
        script: script::Evaluable::to_bytes(&source.script()),
        value_zat: 425_000,
        height: 3_685_001,
    };
    s.db.import_transparent_utxos(&[output.encode_to_vec()])
        .unwrap();
    s.db.set_native_metadata("transparent_enabled", "true")
        .unwrap();
    s.db.set_native_metadata("transparent_height", "3685012")
        .unwrap();
    assert_eq!(
        public_status(&mut s).unwrap()["legacySpendableZatoshis"],
        425_000
    );
    let result = propose(&r, &mut s).unwrap();
    assert_eq!(result["sourceAddress"], address);
    assert_eq!(result["sourcePools"], json!(["transparent"]));
    assert_eq!(result["destinationPool"], "transparent");
    assert!(result["firstFeeZatoshis"].is_null() && result["secondFeeZatoshis"].is_null());
    let ProposalValue::Transfer(transfer) = s.proposal.take().unwrap().value else {
        panic!()
    };
    let pczt = s.db.create_transfer_pczt(&transfer).unwrap();
    validate_pczt_for_target(
        &s.network.consensus_parameters(),
        BlockHeight::from_u32(3_685_013),
        &pczt,
    )
    .unwrap();
    let signed = s.vault.authorize_zcash_pczt(s.network, 0, pczt).unwrap();
    let proven = BrowserWalletDb::prove_transfer(signed).unwrap();
    let tx = s.db.store_authorized_transfer(proven).unwrap();
    verify_saved_transaction(s.network, 3_685_012, &tx.raw_transaction).unwrap();
    let parsed = Transaction::read(&tx.raw_transaction[..], BranchId::Nu8).unwrap();
    let public = parsed.transparent_bundle().unwrap();
    assert_eq!(public.vin.len(), 1);
    assert_eq!(public.vout[0].value().into_u64(), 120_000);
    assert_eq!(
        public.vout[0].recipient_address(),
        Some(transparent::address::TransparentAddress::PublicKeyHash(
            [0x3b; 20]
        ))
    );
    assert!(pending(&s.db).unwrap().is_none());
}

#[test]
fn interrupted_pair_reopens_with_identical_transactions_and_durable_stage() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = funded(dir.path().join("pair"));
    let r = request(&s, false);
    let result = propose(&r, &mut s).unwrap();
    assert_eq!(result["sourcePools"], json!(["orchard"]));
    assert_eq!(result["destinationPool"], "transparent");
    assert_eq!(
        result["firstFeeZatoshis"].as_u64().unwrap()
            + result["secondFeeZatoshis"].as_u64().unwrap(),
        result["feeZatoshis"].as_u64().unwrap()
    );
    let ProposalValue::Transfer(transfer) = s.proposal.take().unwrap().value else {
        panic!()
    };
    let pair = sign_pair(&mut s, &transfer, 3_685_012).unwrap();
    let funding = pair.funding.clone();
    let delivery = pair.delivery.clone();
    let first = s.db.transaction_bytes(&funding).unwrap();
    let second = s.db.transaction_bytes(&delivery).unwrap();
    let error = deliver(&mut s, pair, false, |_, id, raw, retry| {
        assert!(!retry);
        assert_eq!(id, funding);
        assert_eq!(raw, first);
        Err(RECOVER)
    })
    .unwrap_err();
    assert_eq!(error.0, "submission_unknown");
    reopen(&mut s);
    assert_eq!(
        public_status(&mut s).unwrap()["lastSubmissionTxid"],
        delivery
    );
    assert_eq!(propose(&r, &mut s).unwrap_err().0, "submission_unknown");
    let pair = pending(&s.db).unwrap().unwrap();
    assert_eq!(pair.stage, Stage::Funding);
    let error = deliver(&mut s, pair, true, |_, id, raw, retry| {
        assert!(retry);
        if id == funding {
            assert_eq!(raw, first);
            Ok(())
        } else {
            assert_eq!(id, delivery);
            assert_eq!(raw, second);
            Err(RECOVER)
        }
    })
    .unwrap_err();
    assert_eq!(error.0, "submission_unknown");
    reopen(&mut s);
    let pair = pending(&s.db).unwrap().unwrap();
    assert_eq!(pair.stage, Stage::Delivery);
    let expiry = saved_expiry(&s.db).unwrap().unwrap();
    assert_eq!(expiry, pair.expiry);
    assert_eq!(
        reconcile_submission_expiry(
            "submission_unknown",
            true,
            Some(expiry),
            Some(expiry),
            expiry + 1
        ),
        None
    );
    assert_eq!(
        reconcile_submission_expiry(
            "submission_unknown",
            true,
            Some(expiry),
            Some(expiry + 1),
            expiry + 1
        ),
        Some("expired")
    );
    s.db.set_native_metadata("submission_status", "expired")
        .unwrap();
    assert_eq!(public_status(&mut s).unwrap()["lastTexStage"], "expired");
    reopen(&mut s);
    let mut bad = pending(&s.db).unwrap().unwrap();
    bad.digest[0] ^= 1;
    assert_eq!(
        deliver(&mut s, bad, true, |_, _, _, _| panic!(
            "incorrect data sent"
        ))
        .unwrap_err()
        .0,
        "submission_unknown"
    );
    let mut count = 0;
    let response = deliver(&mut s, pair, true, |_, id, raw, retry| {
        count += 1;
        assert!(retry);
        if count == 1 {
            assert_eq!(id, funding);
            assert_eq!(raw, first)
        } else {
            assert_eq!(id, delivery);
            assert_eq!(raw, second)
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(count, 2);
    assert_eq!(response["txid"], delivery);
    reopen(&mut s);
    assert!(pending(&s.db).unwrap().is_none());
    assert_eq!(
        public_status(&mut s).unwrap()["lastSubmissionStatus"],
        "submitted"
    );
}

#[test]
fn bonsai_funding_never_falls_back_to_older_pools_or_external_contexts() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = funded(dir.path().join("older"));
    let mut r = request(&s, false);
    r.recipient = Some(
        s.vault
            .bonsai_address(s.network, 0, s.tip.unwrap())
            .unwrap(),
    );
    assert_eq!(
        public_status(&mut s).unwrap()["ironwoodSpendableZatoshis"],
        0
    );
    r.allow_transparent = None;
    assert_eq!(
        propose(&r, &mut s).unwrap_err().0,
        "transparent_disclosure_required"
    );
    r.allow_transparent = Some(true);
    r.context_kind = Some("swap".to_owned());
    assert_eq!(propose(&r, &mut s).unwrap_err().0, "invalid_context");
    r.context_kind = None;
    r.memo = Some("not public".to_owned());
    assert_eq!(propose(&r, &mut s).unwrap_err().0, "invalid_request");
    r.memo = None;
    r.source_pool = Some("transparent".to_owned());
    assert_eq!(propose(&r, &mut s).unwrap_err().0, "invalid_request");
    r.source_pool = Some("shielded".to_owned());
    assert_eq!(propose(&r, &mut s).unwrap_err().0, "insufficient_funds");
    assert!(s.proposal.is_none());
}

#[test]
fn shielded_to_own_bonsai_preserves_signed_v7_fee_change_and_retry_after_reopen() {
    use zcash_primitives::transaction::TxVersion;
    use zcash_protocol::value::BalanceError;
    let dir = tempfile::tempdir().unwrap();
    for maximum in [false, true] {
        let mut s = test_session(dir.path().join(format!("pq-{}", maximum)), true);
        let mut r = request(&s, false);
        let tip = s.tip.unwrap();
        let addr = s.vault.bonsai_address(s.network, 0, tip).unwrap();
        r.recipient = Some(addr.clone());
        if maximum {
            r.operation = "proposeManualMax".to_owned();
            r.amount_zatoshis = None;
        }
        assert_eq!(
            public_status(&mut s).unwrap()["ironwoodSpendableZatoshis"],
            500_000
        );
        let review = propose(&r, &mut s).unwrap();
        assert_eq!(review["recipient"], addr);
        assert_eq!(review["sourcePools"], json!(["ironwood"]));
        assert_eq!(review["bonsaiDestination"], true);
        assert_eq!(review["destinationPool"], "transparent");
        assert_eq!(review["sendMax"], maximum);
        let amount = review["amountZatoshis"].as_u64().unwrap();
        let change = review["changeZatoshis"].as_u64().unwrap();
        let fee = review["feeZatoshis"].as_u64().unwrap();
        assert_eq!(amount + change + fee, 500_000);
        if maximum {
            assert_eq!(change, 0);
        } else {
            assert_eq!(amount, 120_000);
            assert!(change > 0);
        }
        let ProposalValue::IronwoodBonsai(proposal) = s.proposal.take().unwrap().value else {
            panic!()
        };
        assert!(sign_bonsai(&mut s, &proposal, tip + 1).is_err());
        let signed = sign_bonsai(&mut s, &proposal, tip).unwrap();
        // Interruption after authorization and encrypted persistence, before broadcast.
        reopen(&mut s);
        let saved = s.db.transaction_bytes(&signed.txid).unwrap();
        assert_eq!(saved, signed.raw_transaction);
        let tx = Transaction::read(&saved[..], BranchId::Nu8).unwrap();
        assert_eq!(tx.version(), TxVersion::V7);
        assert_eq!(tx.txid().to_string(), signed.txid);
        assert_eq!(
            tx.fee_paid::<BalanceError, _>(|_| panic!())
                .unwrap()
                .unwrap()
                .into_u64(),
            fee
        );
        verify_saved_transaction(s.network, tip, &saved).unwrap();
        assert!(verify_saved_transaction(s.network, tx.expiry_height().into(), &saved).is_err());
        let status = public_status(&mut s).unwrap();
        assert_eq!(status["lastSubmissionTxid"], signed.txid);
        assert_eq!(status["lastSubmissionStatus"], "submission_unknown");
        assert_eq!(status["ironwoodSpendableZatoshis"], 0);
        assert_eq!(propose(&r, &mut s).unwrap_err().0, "submission_unknown");
    }
}

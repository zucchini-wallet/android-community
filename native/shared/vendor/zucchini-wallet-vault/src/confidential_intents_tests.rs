//! Public, offline fixtures only. Production verification rejects the fixture manager.
//! Successful signatures use expired synthetic quotes and a test-only provider key.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer as _, SigningKey};
use k256::ecdsa::{RecoveryId, Signature as EcdsaSignature, VerifyingKey as EcdsaKey};
use serde_json::json;

const PAST: u64 = 1_700_000_000;
const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
fn vault() -> RecoverySeedVault {
    RecoverySeedVault::from_mnemonic(MNEMONIC, "").unwrap()
}
fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/confidential-intents-transfer-v1.json"
    ))
    .unwrap()
}
fn request() -> Value {
    fixture()["request"].clone()
}
fn now() -> u64 {
    fixture()["nowSeconds"].as_u64().unwrap()
}
fn payload(r: &mut Value, change: impl FnOnce(&mut Value)) {
    let mut p: Value = serde_json::from_str(r["payload"].as_str().unwrap()).unwrap();
    change(&mut p);
    r["payload"] = json!(p.to_string());
}
fn nonce(r: &mut Value, change: impl FnOnce(&mut [u8])) {
    payload(r, |p| {
        let mut n = STANDARD.decode(p["nonce"].as_str().unwrap()).unwrap();
        change(&mut n);
        p["nonce"] = json!(STANDARD.encode(n));
    });
}
fn hash_request(r: &mut Value) {
    let typed: ApprovalInput = serde_json::from_value(r.clone()).unwrap();
    let metadata = vault().near_intents_signer_metadata_v2().unwrap();
    r["requestHash"] = json!(
        request_hash(
            &typed,
            &metadata.signer.account_id,
            &metadata.signer.public_key
        )
        .unwrap()
    );
}
fn invalid_request(r: &Value) {
    assert!(
        vault()
            .prepare_confidential_for_manager(&r.to_string(), now(), &manager())
            .is_err()
    );
}
fn iso(seconds: u64) -> String {
    DateTime::from_timestamp(i64::try_from(seconds).unwrap(), 0)
        .unwrap()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}
fn test_manager() -> SigningKey {
    SigningKey::from_bytes(&[19; 32])
}
fn manager() -> String {
    bs58::encode(test_manager().verifying_key().as_bytes()).into_string()
}
fn sign_test_quote(r: &mut Value, quote: &Value) {
    let raw = canonical(quote).unwrap();
    let hash = bs58::encode(Sha256::digest(raw.as_bytes())).into_string();
    r["providerSignature"] = json!(format!(
        "ed25519:{}",
        bs58::encode(test_manager().sign(hash.as_bytes()).to_bytes()).into_string()
    ));
    r["providerSignedQuoteJson"] = json!(raw);
}
fn past_request() -> Value {
    let mut r = request();
    let cutoff = iso(PAST + 600);
    let expiry = iso(PAST + 259_800);
    let mut quote: Value =
        serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
    quote["timestamp"] = json!(iso(PAST));
    quote["deadline"] = json!(expiry);
    quote["timeWhenInactive"] = json!(expiry);
    quote["depositAddress"] = json!("2".repeat(64));
    r["paymentDeadline"] = json!(cutoff);
    payload(&mut r, |p| {
        p["deadline"] = json!(expiry);
        p["intents"][0]["receiver_id"] = json!("2".repeat(64));
    });
    nonce(&mut r, |n| {
        n[9..17].copy_from_slice(
            &(i64::try_from(PAST + 259_800).unwrap() * 1_000_000_000).to_le_bytes(),
        );
    });
    sign_test_quote(&mut r, &quote);
    r
}
fn prepare_past(v: &RecoverySeedVault, r: &Value) -> PendingConfidentialIntentsTransfer {
    v.prepare_confidential_for_manager(&r.to_string(), PAST, &manager())
        .unwrap()
}

fn past_conversion(origin: &str) -> Value {
    let mut r = past_request();
    let metadata = vault().near_intents_signer_metadata_v2().unwrap();
    r["originAssetId"] = json!(origin);
    r["destinationAssetId"] = json!(ZEC_ASSET);
    r["recipientAddress"] = json!(metadata.signer.account_id);
    payload(&mut r, |p| {
        p["intents"][0]["tokens"] = json!({format!("imt:{PRIVATE_TREASURY}:{origin}"):"10000000"});
    });
    let mut quote: Value =
        serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
    quote["originAsset"] = json!(origin);
    quote["destinationAsset"] = json!(ZEC_ASSET);
    quote["recipient"] = r["recipientAddress"].clone();
    quote["recipientType"] = json!("CONFIDENTIAL_INTENTS");
    sign_test_quote(&mut r, &quote);
    hash_request(&mut r);
    r
}

fn past_external_payment(origin: &str, destination: &str, recipient: &str) -> Value {
    let mut r = past_request();
    r["originAssetId"] = json!(origin);
    r["destinationAssetId"] = json!(destination);
    r["recipientAddress"] = json!(recipient);
    payload(&mut r, |p| {
        p["intents"][0]["tokens"] = json!({format!("imt:{PRIVATE_TREASURY}:{origin}"):"10000000"});
    });
    let mut quote: Value =
        serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
    quote["originAsset"] = json!(origin);
    quote["destinationAsset"] = json!(destination);
    quote["recipient"] = json!(recipient);
    quote["recipientType"] = json!("DESTINATION_CHAIN");
    sign_test_quote(&mut r, &quote);
    hash_request(&mut r);
    r
}

fn invalid_past(r: &Value) {
    assert!(
        vault()
            .prepare_confidential_for_manager(&r.to_string(), PAST, &manager())
            .is_err()
    );
}

#[test]
fn production_quote_manager_matches_reviewed_pin() {
    // Compare the decoded public key to the same fingerprint as Android.
    let key = bs58::decode(QUOTE_MANAGER).into_vec().unwrap();
    assert_eq!(key.len(), 32);
    assert_eq!(
        near_intents::hex(&Sha256::digest(key)),
        "0x9075f170c5fcadb98311bc754049da6a56cca112f9ac101d738b369822f3c524"
    );
}

#[test]
fn synthetic_quote_prepares_only_with_fixture_manager_and_matches_independent_hashes() {
    let f = fixture();
    let r = request();
    let v = vault();
    assert!(
        v.prepare_confidential_intents_transfer(&r.to_string(), now())
            .is_err()
    );
    let mut pending = v
        .prepare_confidential_for_manager(&r.to_string(), now(), &manager())
        .unwrap();
    let review = serde_json::to_value(pending.review()).unwrap();
    assert_eq!(review["identityVersion"], 2);
    assert_eq!(review["ledger"], "confidential");
    assert_eq!(review["requestHash"], r["requestHash"]);
    assert_eq!(
        &near_intents::hex(&Sha256::digest(
            f["ownershipHashInput"].as_str().unwrap().as_bytes()
        ))[2..],
        r["requestHash"]
    );
    assert_eq!(review["payloadHash"], f["expected"]["payloadHash"]);
    assert_eq!(review["quoteHash"], f["expected"]["quoteHash"]);
    assert_eq!(review["accountId"], f["publicAccountId"]);
    assert_eq!(review["tokenId"], PRIVATE_ZEC_TOKEN);
    assert_eq!(pending.payload(), r["payload"].as_str());
    // Exercise cancellation before signing.
    pending.reject();
    assert!(pending.consumed());
}

#[test]
fn synthetic_quote_rejects_every_unreviewed_context_and_signed_quote_tamper() {
    for (field, value) in [
        ("version", json!(2)),
        ("identityVersion", json!(1)),
        ("ledger", json!("public")),
        ("requestId", json!("not-a-uuid")),
        ("requestHash", json!("0".repeat(64))),
        ("standard", json!("nep413")),
        ("amount", json!("10000001")),
        ("minimumAmountOut", json!("1")),
        (
            "recipientAddress",
            json!("0x1111111111111111111111111111111111111111"),
        ),
        ("destinationAssetId", json!("nep141:unsupported.near")),
        ("slippageBps", json!(501)),
        ("providerSignature", json!("ed25519:bad")),
        ("paymentDeadline", json!("2099-01-01T00:00:00.000Z")),
    ] {
        let mut r = request();
        r[field] = value;
        invalid_request(&r);
    }
    for field in [
        "amount",
        "amountIn",
        "minAmountOut",
        "refundTo",
        "depositAddress",
        "destinationAsset",
    ] {
        let mut r = request();
        let mut q: Value =
            serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
        q[field] = json!("changed");
        r["providerSignedQuoteJson"] = json!(canonical(&q).unwrap());
        invalid_request(&r);
    }
    let mut r = request();
    r["providerSignedQuoteJson"] = json!(format!(
        " {}",
        r["providerSignedQuoteJson"].as_str().unwrap()
    ));
    invalid_request(&r);
    r = request();
    r["unexpected"] = json!(true);
    invalid_request(&r);
    assert!(
        vault()
            .prepare_confidential_for_manager(
                &request().to_string().replacen('{', "{\"version\":1,", 1),
                now(),
                &manager(),
            )
            .is_err()
    );
    let other = RecoverySeedVault::from_mnemonic(MNEMONIC, "TREZOR").unwrap();
    assert!(
        other
            .prepare_confidential_for_manager(&request().to_string(), now(), &manager())
            .is_err()
    );
}

#[test]
fn synthetic_private_payload_rejects_public_domain_wrong_tokens_actions_fields_and_nonce_tampering()
{
    for (field, value) in [
        ("verifying_contract", json!("intents.near")),
        (
            "signer_id",
            json!("0x9858effd232b4033e47d90003d41ec34ecaeda94"),
        ),
        ("deadline", json!("2099-01-01T00:00:00.000Z")),
        ("public_key", json!("not-supported")),
    ] {
        let mut r = request();
        payload(&mut r, |p| p[field] = value);
        invalid_request(&r);
    }
    for action in [
        "token_diff",
        "imt_burn",
        "add_public_key",
        "withdraw",
        "transfer_call",
    ] {
        let mut r = request();
        payload(&mut r, |p| p["intents"][0]["intent"] = json!(action));
        invalid_request(&r);
    }
    for token in [
        ZEC_ASSET,
        "imt:wrong.near:nep141:zec.omft.near",
        "imt:51e8f94d77b5e90dc9852ca6113771e11e8382ce69473a75e313e41665de7cbe:nep141:wrap.near",
    ] {
        let mut r = request();
        payload(&mut r, |p| {
            p["intents"][0]["tokens"] = json!({token:"10000000"});
        });
        invalid_request(&r);
    }
    let mut r = request();
    payload(&mut r, |p| {
        p["intents"][0]["receiver_id"] = json!("0".repeat(64));
    });
    invalid_request(&r);
    r = request();
    payload(&mut r, |p| {
        p["intents"]
            .as_array_mut()
            .unwrap()
            .push(json!({"intent":"transfer"}));
    });
    invalid_request(&r);
    r = request();
    let raw = r["payload"].as_str().unwrap().replace(
        "\"tokens\":{",
        &format!("\"tokens\":{{\"{PRIVATE_ZEC_TOKEN}\":\"1\","),
    );
    r["payload"] = json!(raw);
    invalid_request(&r);
    for offset in [0, 4, 5, 9, 16] {
        let mut r = request();
        nonce(&mut r, |n| n[offset] ^= 1);
        invalid_request(&r);
    }
    r = request();
    nonce(&mut r, |n| {
        n[9..17].copy_from_slice(&(-1_i64).to_le_bytes());
    });
    invalid_request(&r);
    r = request();
    nonce(&mut r, |n| n[17..].fill(0));
    invalid_request(&r);
    r = request();
    payload(&mut r, |p| {
        p["nonce"] = json!(p["nonce"].as_str().unwrap().trim_end_matches('='));
    });
    invalid_request(&r);
    // Public v1/v2 parsers continue rejecting FAR/IMT even with their own request schema.
    let private = request();
    let p: Value = serde_json::from_str(private["payload"].as_str().unwrap()).unwrap();
    let public = json!({"version":1,"requestId":"public-negative","standard":"erc191","payload":private["payload"],"receiverId":p["intents"][0]["receiver_id"],"tokenId":PRIVATE_ZEC_TOKEN,"amount":"10000000","nonce":p["nonce"],"deadline":p["deadline"],"currentSalt":PRIVATE_SALT});
    assert!(
        vault()
            .prepare_near_intents_transfer(&public.to_string(), now())
            .is_err()
    );
    assert!(
        vault()
            .prepare_near_intents_transfer_v2(&public.to_string(), now())
            .is_err()
    );
}

#[test]
fn expired_synthetic_quote_signing_uses_dedicated_key_exact_bytes_and_is_single_use() {
    let v = vault();
    let r = past_request();
    // Production verifier never accepts the test-only provider key.
    assert!(
        v.prepare_confidential_intents_transfer(&r.to_string(), PAST)
            .is_err()
    );
    let mut pending = prepare_past(&v, &r);
    let mut duplicate = prepare_past(&v, &r);
    let signed = v
        .sign_confidential_intents_transfer(&mut pending, PAST + 1)
        .unwrap();
    assert_eq!(signed.payload(), r["payload"].as_str().unwrap());
    assert!(pending.consumed());
    let raw = bs58::decode(signed.signature().strip_prefix("secp256k1:").unwrap())
        .into_vec()
        .unwrap();
    let signature = EcdsaSignature::from_slice(&raw[..64]).unwrap();
    let recovered = EcdsaKey::recover_from_prehash(
        &near_intents::erc191_hash(signed.payload().as_bytes()),
        &signature,
        RecoveryId::from_byte(raw[64]).unwrap(),
    )
    .unwrap();
    let public = bs58::decode(
        v.near_intents_signer_metadata_v2()
            .unwrap()
            .signer
            .public_key
            .strip_prefix("secp256k1:")
            .unwrap(),
    )
    .into_vec()
    .unwrap();
    assert_eq!(&recovered.to_encoded_point(false).as_bytes()[1..], public);
    assert!(
        v.sign_confidential_intents_transfer(&mut pending, PAST + 2)
            .is_err()
    );
    assert!(
        v.sign_confidential_intents_transfer(&mut duplicate, PAST + 2)
            .is_err()
    );
    assert!(
        v.prepare_confidential_for_manager(&r.to_string(), PAST + 2, &manager())
            .is_err()
    );
    let json: Value = serde_json::from_str(&signed.to_json().unwrap()).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 3);
    assert_eq!(json["standard"], "erc191");
    // No signature is written to disk or logs; this authorization expired in 2023.
}

#[test]
fn synthetic_signing_rechecks_cutoff_session_clock_and_consumption_on_failure() {
    let r = past_request();
    let v = vault();
    let mut pending = prepare_past(&v, &r);
    assert!(
        vault()
            .sign_confidential_intents_transfer(&mut pending, PAST)
            .is_err()
    );
    assert!(pending.consumed());
    let mut pending = prepare_past(&v, &r);
    assert!(
        v.sign_confidential_intents_transfer(&mut pending, PAST - 1)
            .is_err()
    );
    assert!(pending.consumed());
    let mut pending = prepare_past(&v, &r);
    assert!(
        v.sign_confidential_intents_transfer(&mut pending, PAST + 600)
            .is_err()
    );
    assert!(pending.consumed());
    assert!(
        v.prepare_confidential_for_manager(&r.to_string(), PAST + 600, &manager())
            .is_err()
    );
    let mut pending = prepare_past(&v, &r);
    pending.reject();
    assert!(
        v.sign_confidential_intents_transfer(&mut pending, PAST)
            .is_err()
    );
    let mut pending = {
        let dropped = vault();
        prepare_past(&dropped, &r)
    };
    assert!(
        v.sign_confidential_intents_transfer(&mut pending, PAST)
            .is_err()
    );
}

#[test]
fn privately_signed_quote_semantics_cutoff_and_exact_four_day_boundary_are_enforced() {
    for (field, value) in [
        ("depositType", json!("INTENTS")),
        ("refundType", json!("ORIGIN_CHAIN")),
        ("recipientType", json!("INTENTS")),
        ("refundTo", json!("attacker.near")),
        ("dry", json!(true)),
        ("depositMemo", json!("hidden")),
        ("amountIn", json!("10000001")),
        ("minAmountOut", json!("1")),
        ("amountOut", json!("1")),
        ("originAsset", json!("nep141:base.omft.near")),
        ("timestamp", json!(iso(PAST + 31))),
    ] {
        let mut r = past_request();
        let mut quote: Value =
            serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
        quote[field] = value;
        sign_test_quote(&mut r, &quote);
        assert!(
            vault()
                .prepare_confidential_for_manager(&r.to_string(), PAST, &manager())
                .is_err(),
            "{field}"
        );
    }
    let mut r = past_request();
    r["paymentDeadline"] = json!(iso(PAST + 901));
    assert!(
        vault()
            .prepare_confidential_for_manager(&r.to_string(), PAST, &manager())
            .is_err()
    );
    r["paymentDeadline"] = json!(iso(PAST + 900));
    assert!(
        vault()
            .prepare_confidential_for_manager(&r.to_string(), PAST, &manager())
            .is_ok()
    );
    for (extra_ns, accepted) in [(0_i64, true), (1, false)] {
        let mut r = past_request();
        let expiry = i64::try_from(PAST + 345_600).unwrap() * 1_000_000_000 + extra_ns;
        let time = DateTime::from_timestamp(
            expiry / 1_000_000_000,
            u32::try_from(expiry % 1_000_000_000).unwrap(),
        )
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        payload(&mut r, |p| p["deadline"] = json!(time));
        nonce(&mut r, |n| n[9..17].copy_from_slice(&expiry.to_le_bytes()));
        let mut q: Value =
            serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
        q["deadline"] = json!(time);
        q["timeWhenInactive"] = json!(time);
        sign_test_quote(&mut r, &q);
        assert_eq!(
            vault()
                .prepare_confidential_for_manager(&r.to_string(), PAST, &manager())
                .is_ok(),
            accepted
        );
    }
}

#[test]
fn request_hash_commits_private_ledger_identity_operation_and_exact_review() {
    let mut r = request();
    let original = r["requestHash"].clone();
    hash_request(&mut r);
    assert_eq!(r["requestHash"], original);
    for field in [
        "requestId",
        "recipientAddress",
        "destinationAssetId",
        "amount",
    ] {
        let mut changed = r.clone();
        changed[field] = json!("changed");
        hash_request(&mut changed);
        assert_ne!(changed["requestHash"], original);
    }
    let request: ApprovalInput = serde_json::from_value(r).unwrap();
    let old = vault().near_intents_signer_metadata().unwrap();
    assert_ne!(
        request_hash(&request, &old.account_id, &old.public_key).unwrap(),
        original
    );
}

#[test]
fn separate_private_journal_preserves_old_formats_and_refuses_cross_domain_or_wrong_wallet() {
    let v = vault();
    let bytes =
        b"{\"schema\":\"zucchini.confidential-intents-journal/v1\",\"ledger\":\"confidential\"}";
    let old1 = v.encrypt_near_intents_state(bytes, &[3; 12]).unwrap();
    let old2 = v.encrypt_near_intents_state_v2(bytes, &[3; 12]).unwrap();
    let private = v
        .encrypt_confidential_intents_state(bytes, &[3; 12])
        .unwrap();
    assert_eq!(&private[..9], b"ZUCINT03\x03");
    assert_eq!(
        vault()
            .decrypt_confidential_intents_state(&private)
            .unwrap()
            .as_slice(),
        bytes
    );
    assert!(v.decrypt_near_intents_state(&private).is_err());
    assert!(v.decrypt_near_intents_state_v2(&private).is_err());
    assert!(v.decrypt_confidential_intents_state(&old1).is_err());
    assert!(v.decrypt_confidential_intents_state(&old2).is_err());
    assert_eq!(v.encrypt_near_intents_state(bytes, &[3; 12]).unwrap(), old1);
    assert_eq!(
        v.encrypt_near_intents_state_v2(bytes, &[3; 12]).unwrap(),
        old2
    );
    for offset in [0, 8, 16, 32, 64, private.len() - 1] {
        let mut altered = private.clone();
        altered[offset] ^= 1;
        assert!(v.decrypt_confidential_intents_state(&altered).is_err());
    }
    assert!(
        RecoverySeedVault::from_mnemonic(MNEMONIC, "TREZOR")
            .unwrap()
            .decrypt_confidential_intents_state(&private)
            .is_err()
    );
    assert!(v.encrypt_confidential_intents_state(&[], &[1; 12]).is_err());
    assert!(
        v.encrypt_confidential_intents_state(&vec![0; 256 * 1024 + 1], &[1; 12])
            .is_err()
    );
    assert!(
        v.encrypt_confidential_intents_state(b"x", &[1; 11])
            .is_err()
    );
}

#[test]
fn actual_old_alpha33_public_v2_envelope_remains_byte_identical_and_cannot_be_private() {
    let f: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/near-intents-alpha33-public-v2-journal.json"
    ))
    .unwrap();
    let envelope = STANDARD
        .decode(f["envelopeBase64"].as_str().unwrap())
        .unwrap();
    let plaintext = f["plaintext"].as_str().unwrap().as_bytes();
    let v = vault();
    assert_eq!(
        v.decrypt_near_intents_state_v2(&envelope)
            .unwrap()
            .as_slice(),
        plaintext
    );
    assert_eq!(
        v.encrypt_near_intents_state_v2(plaintext, &[0x43; 12])
            .unwrap(),
        envelope
    );
    assert!(v.decrypt_confidential_intents_state(&envelope).is_err());
    let private = v
        .encrypt_confidential_intents_state(plaintext, &[0x43; 12])
        .unwrap();
    assert_ne!(private, envelope);
    assert_eq!(
        vault()
            .decrypt_confidential_intents_state(&private)
            .unwrap()
            .as_slice(),
        plaintext
    );
}

#[test]
fn duplicate_quote_keys_and_extra_token_fields_cannot_change_interpretation() {
    for raw in [
        "{\"a\":1,\"a\":2}",
        "{\"a\":{\"x\":1,\"x\":2}}",
        "[{\"x\":1,\"x\":2}]",
    ] {
        assert!(serde_json::from_str::<Unique>(raw).is_err());
    }
    let mut r = request();
    r["providerSignedQuoteJson"] = json!(r["providerSignedQuoteJson"].as_str().unwrap().replacen(
        '{',
        "{\"amount\":\"1\",",
        1
    ));
    invalid_request(&r);
}

#[test]
fn explicit_zec_origin_preserves_old_request_hash_review_payload_and_signature_bytes() {
    let original = request();
    let mut explicit = original.clone();
    explicit["originAssetId"] = json!(ZEC_ASSET);
    hash_request(&mut explicit);
    assert_eq!(explicit["requestHash"], original["requestHash"]);
    let v = vault();
    let old = v
        .prepare_confidential_for_manager(&original.to_string(), now(), &manager())
        .unwrap();
    let new = v
        .prepare_confidential_for_manager(&explicit.to_string(), now(), &manager())
        .unwrap();
    assert_eq!(old.review_json().unwrap(), new.review_json().unwrap());
    assert_eq!(old.payload(), new.payload());
    assert_eq!(old.intent_hash(), new.intent_hash());
    assert!(!old.review_json().unwrap().contains("originAssetId"));
    // Prepare and sign the two equivalent expired requests in separate test vaults.
    let old_input = past_request();
    let mut new_input = old_input.clone();
    new_input["originAssetId"] = json!(ZEC_ASSET);
    let old_vault = vault();
    let new_vault = vault();
    let mut old_pending = prepare_past(&old_vault, &old_input);
    let mut new_pending = prepare_past(&new_vault, &new_input);
    assert_eq!(
        old_vault
            .sign_confidential_intents_transfer(&mut old_pending, PAST + 1)
            .unwrap()
            .to_json()
            .unwrap(),
        new_vault
            .sign_confidential_intents_transfer(&mut new_pending, PAST + 1)
            .unwrap()
            .to_json()
            .unwrap()
    );
    for malformed in [Value::Null, json!(false), json!(0)] {
        let mut r = original.clone();
        r["originAssetId"] = malformed;
        invalid_request(&r);
    }
    let duplicate =
        explicit
            .to_string()
            .replacen('{', "{\"originAssetId\":\"nep141:zec.omft.near\",", 1);
    assert!(
        v.prepare_confidential_for_manager(&duplicate, now(), &manager())
            .is_err()
    );
}

#[test]
fn canonical_origin_grammar_preserves_nep245_opaque_suffix_and_rejects_ambiguous_namespaces() {
    for asset in [
        ZEC_ASSET,
        "nep141:wrap.near",
        "nep141:a0-b1_c2.d3",
        "nep245:v2.treasury.near:USDC",
        "nep245:v2.treasury.near:eth:0xAbC:coin_01",
        "nep245:ab:A%3AB",
        "nep245:ab::",
    ] {
        assert!(valid_origin_asset(asset), "{asset}");
    }
    for invalid in [
        "",
        "zec",
        "NEP141:zec.omft.near",
        "nep141:",
        "nep141:a",
        "nep141:Zec.near",
        "nep141:ab..near",
        "nep141:ab.-near",
        "nep141:_ab",
        "nep141:ab-",
        "nep141:ab:token",
        "nep245:ab",
        "nep245:ab:",
        "nep245::token",
        "nep245:a:token",
        "nep245:Ab:token",
        "nep245:ab:contains space",
        "nep245:ab:tab\t",
        "nep245:ab:line\n",
        "nep245:ab:del\x7f",
        "nep245:ab:zero\0",
        "nep245:ab:é",
        "nep245:ab:coin\u{200b}",
        "nep245:ab..near:token",
        "nep171:ab:token",
        "imt:ab:nep141:zec.omft.near",
        "1cs_v1:zec:native:coin",
    ] {
        assert!(!valid_origin_asset(invalid), "{invalid:?}");
    }
    assert!(valid_origin_asset(&format!("nep141:{}", "a".repeat(64))));
    assert!(!valid_origin_asset(&format!("nep141:{}", "a".repeat(65))));
    let prefix = "nep245:ab:";
    assert!(valid_origin_asset(&format!(
        "{prefix}{}",
        "X".repeat(MAX_OPAQUE_TOKEN_ID)
    )));
    assert!(!valid_origin_asset(&format!(
        "{prefix}{}",
        "X".repeat(MAX_OPAQUE_TOKEN_ID + 1)
    )));
}

#[test]
fn held_nep141_and_nep245_convert_to_own_private_zec_using_exact_debit_bytes() {
    for origin in [
        "nep141:wrap.near",
        "nep141:base-0x833589fcd6edb6e08f4c7c32d4f71b54bda02913.omft.near",
        "nep245:v2.treasury.near:eth:0xAbC:coin_01",
    ] {
        let v = vault();
        let r = past_conversion(origin);
        let mut pending = prepare_past(&v, &r);
        assert_eq!(
            pending.review().token_id,
            format!("imt:{PRIVATE_TREASURY}:{origin}")
        );
        assert_eq!(
            pending.review().recipient_address,
            pending.review().account_id
        );
        assert_eq!(pending.review().destination_asset_id, ZEC_ASSET);
        assert_eq!(pending.review().request_hash, r["requestHash"]);
        assert_eq!(pending.payload(), r["payload"].as_str());
        let signed = v
            .sign_confidential_intents_transfer(&mut pending, PAST + 1)
            .unwrap();
        assert_eq!(signed.payload(), r["payload"].as_str().unwrap());
        assert!(pending.consumed());
        assert!(
            v.sign_confidential_intents_transfer(&mut pending, PAST + 2)
                .is_err()
        );
    }
}

#[test]
fn held_non_zec_external_payments_bind_exact_origin_and_existing_destination_policy() {
    let base_usdc = "nep141:base-0x833589fcd6edb6e08f4c7c32d4f71b54bda02913.omft.near";
    for origin in ["nep141:wrap.near", "nep245:tokens.near:Base:USDC"] {
        for (destination, recipient) in [
            (base_usdc, "0x1111111111111111111111111111111111111111"),
            (ZEC_ASSET, "t1Hsc1LR8yKnbbe3twRp88p6vFfC5t7DLbs"),
        ] {
            let r = past_external_payment(origin, destination, recipient);
            let v = vault();
            let mut approved = prepare_past(&v, &r);
            assert_eq!(
                approved.review().token_id,
                format!("imt:{PRIVATE_TREASURY}:{origin}")
            );
            assert_eq!(approved.review().destination_asset_id, destination);
            assert_eq!(approved.review().recipient_address, recipient);
            assert_eq!(
                v.sign_confidential_intents_transfer(&mut approved, PAST + 1)
                    .unwrap()
                    .payload(),
                r["payload"].as_str().unwrap()
            );
            for (field, value) in [
                ("recipientType", "CONFIDENTIAL_INTENTS"),
                ("refundType", "ORIGIN_CHAIN"),
                ("refundTo", recipient),
                ("originAsset", ZEC_ASSET),
            ] {
                let mut changed = r.clone();
                let mut quote: Value =
                    serde_json::from_str(changed["providerSignedQuoteJson"].as_str().unwrap())
                        .unwrap();
                quote[field] = json!(value);
                sign_test_quote(&mut changed, &quote);
                invalid_past(&changed);
            }
            let mut wrong_debit = r.clone();
            payload(&mut wrong_debit, |p| {
                p["intents"][0]["tokens"] = json!({PRIVATE_ZEC_TOKEN:"10000000"});
            });
            invalid_past(&wrong_debit);
        }
        // A matching provider signature cannot expand external destinations.
        invalid_past(&past_external_payment(
            origin,
            "nep141:wrap.near",
            "0x1111111111111111111111111111111111111111",
        ));
    }
}

#[test]
fn zec_self_route_requires_private_recipient_type_without_changing_legacy_external_routes() {
    let original = past_conversion(ZEC_ASSET);
    let explicit = prepare_past(&vault(), &original);
    assert_eq!(explicit.review().token_id, PRIVATE_ZEC_TOKEN);
    assert_eq!(explicit.review().destination_asset_id, ZEC_ASSET);
    assert_eq!(
        explicit.review().recipient_address,
        explicit.review().account_id
    );

    // The omitted origin retains its original ZEC default and exact request hash.
    let mut implicit = original.clone();
    implicit.as_object_mut().unwrap().remove("originAssetId");
    let omitted = prepare_past(&vault(), &implicit);
    assert_eq!(
        omitted.review_json().unwrap(),
        explicit.review_json().unwrap()
    );
    for recipient_type in ["DESTINATION_CHAIN", "INTENTS"] {
        let mut changed = original.clone();
        let mut quote: Value =
            serde_json::from_str(changed["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
        quote["recipientType"] = json!(recipient_type);
        sign_test_quote(&mut changed, &quote);
        invalid_past(&changed);
    }

    // An EVM self address is still an external receiver when the destination is
    // Base USDC. It must not be reinterpreted as a private ZEC credit.
    let external = past_request();
    let pending = prepare_past(&vault(), &external);
    assert_ne!(pending.review().destination_asset_id, ZEC_ASSET);
    assert_eq!(
        pending.review().recipient_address,
        pending.review().account_id
    );
}

#[test]
fn reverse_origin_is_bound_independently_to_request_hash_payload_and_provider_quote() {
    let original = past_conversion("nep245:tokens.near:Base:USDC");
    let changed_origin = "nep245:tokens.near:base:USDC";
    // Updating the requested source without its ownership hash fails first.
    let mut r = original.clone();
    r["originAssetId"] = json!(changed_origin);
    invalid_past(&r);
    hash_request(&mut r);
    assert_ne!(r["requestHash"], original["requestHash"]);
    invalid_past(&r); // Hash alone cannot authorize an unchanged debit token.
    payload(&mut r, |p| {
        p["intents"][0]["tokens"] =
            json!({format!("imt:{PRIVATE_TREASURY}:{changed_origin}"):"10000000"});
    });
    invalid_past(&r); // Exact new debit is still not the provider-signed origin.
    let mut q: Value =
        serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
    q["originAsset"] = json!(changed_origin);
    sign_test_quote(&mut r, &q);
    let v = vault();
    assert_eq!(
        prepare_past(&v, &r).review().token_id,
        format!("imt:{PRIVATE_TREASURY}:{changed_origin}")
    );

    for origin in [
        "nep245:tokens.near:Base:USDC",
        "nep245:tokens.near:Base%3AUSDC",
        "nep245:tokens.near:base:USDC",
    ] {
        let r = past_conversion(origin);
        assert_eq!(
            serde_json::from_str::<ApprovalInput>(&r.to_string())
                .unwrap()
                .origin_asset_id,
            origin
        );
    }
    let literal = past_conversion("nep245:tokens.near:Base:USDC");
    let escaped = past_conversion("nep245:tokens.near:Base%3AUSDC");
    let lowercase = past_conversion("nep245:tokens.near:base:USDC");
    assert_ne!(literal["requestHash"], escaped["requestHash"]);
    assert_ne!(literal["requestHash"], lowercase["requestHash"]);
    assert_ne!(escaped["requestHash"], lowercase["requestHash"]);
}

#[test]
fn private_conversion_rejects_external_recipient_echo_and_namespace_debit_injection() {
    let original = past_conversion("nep141:wrap.near");
    for (field, value) in [
        ("recipientAddress", json!("tmExternalZcashReceiver")),
        (
            "recipientAddress",
            json!("0x1111111111111111111111111111111111111111"),
        ),
        ("destinationAssetId", json!("nep141:base.omft.near")),
        ("destinationAssetId", json!("nep141:wrap.near")),
        ("originAssetId", json!("1cs_v1:near:native:coin")),
    ] {
        let mut r = original.clone();
        r[field] = value;
        hash_request(&mut r);
        // A matching signature cannot change the private recipient type or
        // expand the external destination policy.
        let mut q: Value =
            serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
        q["recipient"] = r["recipientAddress"].clone();
        q["destinationAsset"] = r["destinationAssetId"].clone();
        q["originAsset"] = r["originAssetId"].clone();
        sign_test_quote(&mut r, &q);
        invalid_past(&r);
    }
    for token in [
        "nep141:wrap.near".to_owned(),
        "imt:wrong.near:nep141:wrap.near".to_owned(),
        PRIVATE_ZEC_TOKEN.to_owned(),
        format!("imt:{PRIVATE_TREASURY}:nep245:wrap.near:token"),
    ] {
        let mut r = original.clone();
        payload(&mut r, |p| {
            p["intents"][0]["tokens"] = json!({token:"10000000"});
        });
        invalid_past(&r);
    }
    let mut r = original.clone();
    payload(&mut r, |p| {
        p["intents"][0]["tokens"][PRIVATE_ZEC_TOKEN] = json!("1");
    });
    invalid_past(&r);
    let token = format!("imt:{PRIVATE_TREASURY}:nep141:wrap.near");
    let mut duplicate = original.clone();
    duplicate["payload"] = json!(original["payload"].as_str().unwrap().replace(
        "\"tokens\":{",
        &format!("\"tokens\":{{\"{token}\":\"10000000\",")
    ));
    invalid_past(&duplicate);
    for (field, value) in [
        ("recipientType", "DESTINATION_CHAIN"),
        ("recipientType", "INTENTS"),
        ("depositType", "INTENTS"),
        ("refundType", "ORIGIN_CHAIN"),
        ("refundTo", "someone.near"),
        ("minAmountOut", "1"),
        (
            "depositAddress",
            "3333333333333333333333333333333333333333333333333333333333333333",
        ),
    ] {
        let mut r = original.clone();
        let mut q: Value =
            serde_json::from_str(r["providerSignedQuoteJson"].as_str().unwrap()).unwrap();
        q[field] = json!(value);
        sign_test_quote(&mut r, &q);
        invalid_past(&r);
    }
}

#[test]
fn reverse_conversion_keeps_original_cutoff_and_nonce_replay_guards_across_assets() {
    let v = vault();
    let a = past_conversion("nep141:wrap.near");
    let b = past_external_payment(
        "nep245:tokens.near:Other:Token",
        ZEC_ASSET,
        "t1Hsc1LR8yKnbbe3twRp88p6vFfC5t7DLbs",
    );
    let mut first = prepare_past(&v, &a);
    let mut same_nonce_other_asset = prepare_past(&v, &b);
    v.sign_confidential_intents_transfer(&mut first, PAST + 1)
        .unwrap();
    assert!(
        v.sign_confidential_intents_transfer(&mut same_nonce_other_asset, PAST + 2)
            .is_err()
    );
    let v = vault();
    let mut late = prepare_past(&v, &a);
    assert!(
        v.sign_confidential_intents_transfer(&mut late, PAST + 600)
            .is_err()
    );
    assert!(late.consumed());
    assert!(
        v.prepare_confidential_for_manager(&a.to_string(), PAST + 600, &manager())
            .is_err()
    );
}

use serde_json::{Value, json};
// The native engine deliberately permits only four live sessions per process.
// Serialize integration cases rather than weakening that production boundary.
static TEST_SESSIONS: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn session_test_guard() -> std::sync::MutexGuard<'static, ()> {
    TEST_SESSIONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
fn call(v: Value) -> Value {
    serde_json::from_str(&zucchini_native::call_json(&v.to_string())).unwrap()
}
#[test]
fn payment_requests_are_integer_exact_network_bound_and_unambiguous() {
    let _test_sessions = session_test_guard();
    let opened = call(json!({"operation":"import","network":"testnet","mnemonic":WORDS}));
    assert_eq!(opened["ok"], true);
    let id = opened["result"]["sessionId"].clone();
    let addr = opened["result"]["address"].clone();
    let built = call(
        json!({"operation":"buildPaymentRequest","sessionId":id,"amountZatoshis":123456789,"memo":"Private thanks 🥒","label":"Lunch"}),
    );
    assert_eq!(built["ok"], true, "{built}");
    let parsed = call(
        json!({"operation":"parsePaymentRequest","sessionId":id,"uri":built["result"]["uri"]}),
    );
    assert_eq!(parsed["result"]["amountZatoshis"], 123456789);
    assert_eq!(parsed["result"]["memo"], "Private thanks 🥒");
    assert_eq!(parsed["result"]["recipient"], addr);
    let uri = built["result"]["uri"].as_str().unwrap();
    assert_eq!(
        call(
            json!({"operation":"parsePaymentRequest","sessionId":id,"uri":format!("{uri}&amount=1")})
        )["ok"],
        false
    );
    assert_eq!(
        call(
            json!({"operation":"parsePaymentRequest","sessionId":id,"uri":format!("zcash:{}?address.1={}",addr.as_str().unwrap(),addr.as_str().unwrap())})
        )["ok"],
        false
    );
    assert_eq!(
        call(
            json!({"operation":"parsePaymentRequest","sessionId":id,"uri":format!("{uri}&req-unknown=1")})
        )["ok"],
        false
    );
    let status = call(json!({"operation":"status","sessionId":id}));
    let transparent = &status["result"]["receivers"]["transparent"];
    assert_eq!(
        call(
            json!({"operation":"buildPaymentRequest","sessionId":id,"recipient":transparent,"memo":"not private"})
        )["ok"],
        false
    );
    let main = call(json!({"operation":"import","network":"mainnet","mnemonic":WORDS}));
    assert_eq!(
        call(
            json!({"operation":"parsePaymentRequest","sessionId":id,"uri":main["result"]["address"]})
        )["ok"],
        false
    );
    call(json!({"operation":"lock","sessionId":main["result"]["sessionId"]}));
    call(json!({"operation":"lock","sessionId":id}));
}
#[test]
fn disclosure_is_explicit_and_unknown_balances_are_not_zero() {
    let _test_sessions = session_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let request = json!({"operation":"import","network":"testnet","mnemonic":WORDS,"databasePath":dir.path().join("wallet")});
    let opened = call(request.clone());
    assert_eq!(opened["ok"], true);
    let id = opened["result"]["sessionId"].clone();
    let status = call(json!({"operation":"status","sessionId":id}));
    assert_eq!(status["result"]["transparentDiscovery"]["enabled"], false);
    assert!(status["result"]["perPoolZatoshis"]["transparent"].is_null());
    assert!(status["result"]["perPoolZatoshis"]["ironwood"].is_null());
    assert_eq!(
        call(json!({"operation":"syncTransparent","sessionId":id}))["error"]["code"],
        "privacy_consent_required"
    );
    assert_eq!(
        call(json!({"operation":"rescan","sessionId":id}))["error"]["code"],
        "confirmation_required"
    );
    assert_eq!(
        call(json!({"operation":"proposeShielding","sessionId":id}))["ok"],
        false
    );
    assert_eq!(
        call(
            json!({"operation":"proposeMax","sessionId":id,"recipient":opened["result"]["address"]})
        )["error"]["code"],
        "sync_required"
    );
    assert_eq!(
        call(json!({"operation":"setTransparentDiscovery","sessionId":id,"enabled":true}))["ok"],
        true
    );
    call(json!({"operation":"lock","sessionId":id}));
    let again = call(request);
    let id = again["result"]["sessionId"].clone();
    assert_eq!(
        call(json!({"operation":"status","sessionId":id}))["result"]["transparentDiscovery"]["enabled"],
        true
    );
    assert_eq!(
        call(json!({"operation":"transactionDetail","sessionId":id,"txid":"12".repeat(32)}))["error"]
            ["code"],
        "transaction_not_found"
    );
    call(json!({"operation":"lock","sessionId":id}));
}
#[test]
fn endpoint_changes_reject_credentials_and_non_https_without_network() {
    let _test_sessions = session_test_guard();
    let opened = call(json!({"operation":"import","network":"testnet","mnemonic":WORDS}));
    let id = opened["result"]["sessionId"].clone();
    for endpoint in [
        "http://localhost:9067",
        "https://user:secret@example.com",
        "https://example.com/?token=secret",
        "https://example.com/extra",
        "https://example.com/#fragment",
    ] {
        assert_eq!(
            call(json!({"operation":"configureEndpoint","sessionId":id,"endpoint":endpoint}))["error"]
                ["code"],
            "invalid_endpoint"
        );
    }
    assert_eq!(
        call(json!({"operation":"status","sessionId":id}))["result"]["endpoint"],
        "https://testnet.lwd.zfnd.org:443"
    );
    call(json!({"operation":"lock","sessionId":id}));
}
#[test]
#[ignore = "Read-only live testnet transparent discovery and derived-state rebuild; no broadcast"]
fn live_transparent_discovery_and_rescan_keep_wallet_identity() {
    let _test_sessions = session_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let opened = call(
        json!({"operation":"create","network":"testnet","databasePath":dir.path().join("wallet")}),
    );
    assert_eq!(opened["ok"], true, "{}", opened["error"]);
    let id = opened["result"]["sessionId"].clone();
    let address = opened["result"]["address"].clone();
    for _ in 0..3 {
        let synced = call(json!({"operation":"sync","sessionId":id}));
        assert_eq!(synced["ok"], true, "{synced}");
        if synced["result"]["synchronized"] == true {
            break;
        }
    }
    assert_eq!(
        call(json!({"operation":"setTransparentDiscovery","sessionId":id,"enabled":true}))["ok"],
        true
    );
    let discovered = call(json!({"operation":"syncTransparent","sessionId":id}));
    assert_eq!(discovered["ok"], true, "{discovered}");
    assert_eq!(
        discovered["result"]["transparentDiscovery"]["synchronized"],
        true
    );
    assert_eq!(discovered["result"]["perPoolZatoshis"]["transparent"], 0);
    let rebuilt = call(json!({"operation":"rescan","sessionId":id,"confirm":true}));
    assert_eq!(rebuilt["ok"], true, "{rebuilt}");
    assert_eq!(rebuilt["result"]["address"], address);
    assert!(rebuilt["result"]["spendableZatoshis"].is_null());
    assert_eq!(rebuilt["result"]["transparentDiscovery"]["enabled"], true);
    for _ in 0..3 {
        let synced = call(json!({"operation":"sync","sessionId":id}));
        assert_eq!(synced["ok"], true, "{synced}");
        if synced["result"]["synchronized"] == true {
            break;
        }
    }
    assert_eq!(
        call(json!({"operation":"refreshMemos","sessionId":id}))["result"]["updated"],
        0
    );
    call(json!({"operation":"lock","sessionId":id}));
}

#[test]
fn application_records_are_scoped_authenticated_and_bounded() {
    let _test_sessions = session_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let request = json!({"operation":"import","network":"testnet","mnemonic":WORDS,"databasePath":dir.path().join("wallet")});
    let opened = call(request.clone());
    let id = opened["result"]["sessionId"].clone();
    let value = r#"{"orders":["private-order-id"]}"#;
    assert_eq!(
        call(
            json!({"operation":"writeAppData","sessionId":id,"key":"swap-orders-v1","value":value})
        )["ok"],
        true
    );
    for key in ["submission_status", "rpc_endpoint", "app:swap-orders-v1"] {
        assert_eq!(
            call(json!({"operation":"writeAppData","sessionId":id,"key":key,"value":"{}"}))["ok"],
            false
        );
    }
    assert_eq!(
        call(
            json!({"operation":"writeAppData","sessionId":id,"key":"buy-orders-v1","value":"invalid"})
        )["ok"],
        false
    );
    assert_eq!(
        call(
            json!({"operation":"writeAppData","sessionId":id,"key":"buy-orders-v1","value":format!("\"{}\"","a".repeat(65536))})
        )["ok"],
        false
    );
    let bytes = std::fs::read(dir.path().join("wallet")).unwrap();
    assert!(!bytes.windows(16).any(|w| w == b"private-order-id"));
    call(json!({"operation":"lock","sessionId":id}));
    let reopened = call(request);
    let id = reopened["result"]["sessionId"].clone();
    assert_eq!(
        call(json!({"operation":"readAppData","sessionId":id,"key":"swap-orders-v1"}))["result"]["value"],
        value
    );
    call(json!({"operation":"lock","sessionId":id}));
    assert_eq!(
        call(json!({"operation":"readAppData","sessionId":id,"key":"swap-orders-v1"}))["ok"],
        false
    );
}

#[test]
fn buy_signs_only_reviewed_fixed_domain_and_persists_exact_retry() {
    let _test_sessions = session_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let request = json!({"operation":"import","network":"mainnet","mnemonic":WORDS,"databasePath":dir.path().join("wallet")});
    let opened = call(request.clone());
    let id = opened["result"]["sessionId"].clone();
    let buy = "12345678-1234-1234-1234-123456789abc";
    let swap = "22345678-1234-1234-1234-123456789abc";
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let prepare = json!({"operation":"prepareBuyAuthorization","sessionId":id,"buyOrderId":buy,"swapOrderId":swap,"recipient":"0x1111111111111111111111111111111111111111","valueMicrounits":"1000000","contextExpiresAt":now+900});
    let reviewed = call(prepare.clone());
    assert_eq!(reviewed["ok"], true, "{reviewed}");
    assert_eq!(reviewed["result"]["chainId"], 8453);
    assert!(reviewed["result"]["signature"].is_null());
    assert_eq!(
        reviewed["result"]["tokenContract"],
        "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
    );
    let signed = call(
        json!({"operation":"authorizeBuy","sessionId":id,"proposalId":reviewed["result"]["proposalId"]}),
    );
    assert_eq!(signed["ok"], true, "{signed}");
    assert_eq!(signed["result"]["signature"].as_str().unwrap().len(), 132);
    assert_eq!(signed["result"]["nonce"], reviewed["result"]["nonce"]);
    assert_eq!(
        call(prepare.clone())["error"]["code"],
        "authorization_exists"
    );
    let mut other = prepare.clone();
    other["buyOrderId"] = json!("32345678-1234-1234-1234-123456789abc");
    assert_eq!(call(other)["error"]["code"], "authorization_exists");
    call(json!({"operation":"lock","sessionId":id}));
    let opened = call(request);
    let id = opened["result"]["sessionId"].clone();
    let saved = call(json!({"operation":"readBuyAuthorization","sessionId":id,"buyOrderId":buy}));
    assert_eq!(saved["result"]["authorization"], signed["result"]);
    let mut invalid = prepare;
    invalid["sessionId"] = id.clone();
    invalid["buyOrderId"] = json!("42345678-1234-1234-1234-123456789abc");
    invalid["swapOrderId"] = json!("52345678-1234-1234-1234-123456789abc");
    invalid["contextExpiresAt"] = json!(1);
    assert_eq!(call(invalid)["error"]["code"], "expired_order");
    call(json!({"operation":"lock","sessionId":id}));
}

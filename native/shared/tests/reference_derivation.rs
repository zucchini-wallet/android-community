// Expected UAs captured from the unmodified upstream Zucchini vault at
// ba0ce2994cab595655c063583bc7faee6e9da540, using the published BIP-39 test mnemonic.
use serde_json::{Value, json};
#[test]
fn matches_extension_upstream_address_derivation() {
    let words = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    for (network, expected) in [
        (
            "mainnet",
            "u1vu0zkreyef83369fn3dr94zkg2djqlcgtghxf2jmdcdmxp2z4l70dlh6yfdf5v33cteezva2c528syqtmu7uxgzss6fumh3tzjumnqh45z3yewkqplrfdz4f68aahg8x35yknyf7vjh4wy5sn4cc8edkxlef2p4q8ez6e0xuzrmr4rzff54m5t5whyzdgfg2cujtjdjlx2zqu46h7ty",
        ),
        (
            "testnet",
            "utest159hstd8zs5leyp7y0s8rmxtqa4cnxuch8q9h7a43rqzuwmvf6vwahh6txh893d32uwylf2wldftzhu9v5l0xrjx44ug5h5m40e4cjjjwjxsee3neqcxl05ke0t7xkad0qllskv7nt75ynxrzh8n76ypfqeult2dd8qhyz7ypz53f0ahjc4rnpmmm0dlqv35hc65tqy8053ztz6ll9al",
        ),
    ] {
        let result: Value = serde_json::from_str(&zucchini_native::call_json(
            &json!({"operation":"import","network":network,"mnemonic":words}).to_string(),
        ))
        .unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["result"]["address"], expected);
        zucchini_native::call_json(
            &json!({"operation":"lock","sessionId":result["result"]["sessionId"]}).to_string(),
        );
    }
}

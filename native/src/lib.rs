// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Zucchini contributors
mod gateway_keys;
use bip39::{Language, Mnemonic};
use jni::{
    JNIEnv,
    objects::{JByteArray, JObject},
    sys::jbyteArray,
};
use zeroize::Zeroizing;
use zucchini_wallet_vault::{RecoverySeedVault, ZcashNetwork};

fn generate() -> Result<Zeroizing<String>, &'static str> {
    let mut entropy = Zeroizing::new([0_u8; 32]);
    getrandom::getrandom(entropy.as_mut()).map_err(|_| "Secure randomness is unavailable")?;
    let words = Mnemonic::from_entropy_in(Language::English, entropy.as_ref())
        .map_err(|_| "Could not generate recovery phrase")?;
    Ok(Zeroizing::new(words.to_string()))
}

// The first Android builds stored the account-zero testnet address alongside the phrase.
fn address(phrase: &[u8]) -> Result<String, &'static str> {
    let phrase = std::str::from_utf8(phrase).map_err(|_| "Invalid recovery phrase")?;
    let vault =
        RecoverySeedVault::from_mnemonic(phrase, "").map_err(|_| "Invalid recovery phrase")?;
    vault
        .zcash_account(ZcashNetwork::Testnet, 0)
        .map(|account| account.unified_address)
        .map_err(|_| "Could not derive unified address")
}

fn return_bytes(env: &mut JNIEnv<'_>, value: Result<impl AsRef<[u8]>, &'static str>) -> jbyteArray {
    match value {
        Ok(bytes) => match env.byte_array_from_slice(bytes.as_ref()) {
            Ok(array) => array.into_raw(),
            Err(_) => {
                let _ = env.throw_new(
                    "java/lang/IllegalStateException",
                    "Unable to return wallet result",
                );
                std::ptr::null_mut()
            }
        },
        Err(message) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", message);
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_xyz_zucchinifi_wallet_WalletEngine_generateBytes(
    mut env: JNIEnv<'_>,
    _class: JObject<'_>,
) -> jbyteArray {
    match generate() {
        Ok(phrase) => return_bytes(&mut env, Ok(phrase.as_bytes())),
        Err(message) => {
            let _ = env.throw_new("java/lang/IllegalStateException", message);
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_xyz_zucchinifi_wallet_WalletEngine_addressBytes(
    mut env: JNIEnv<'_>,
    _class: JObject<'_>,
    phrase: JByteArray<'_>,
) -> jbyteArray {
    let result = env
        .convert_byte_array(&phrase)
        .map(Zeroizing::new)
        .map_err(|_| "Invalid recovery phrase")
        .and_then(|bytes| address(&bytes));
    return_bytes(&mut env, result)
}

// Keep the Android boundary byte-based: no modified UTF-8, C string allocations,
// raw pointers owned by Kotlin, or logs of inputs that can contain seed words.
#[unsafe(no_mangle)]
pub extern "system" fn Java_xyz_zucchinifi_wallet_NativeBridge_callBytes(
    mut env: JNIEnv<'_>,
    _object: JObject<'_>,
    request: JByteArray<'_>,
) -> jbyteArray {
    let size = env.get_array_length(&request).unwrap_or(-1);
    if !(1..=131_072).contains(&size) {
        return return_bytes(&mut env, Ok(br#"{"ok":false,"error":{"code":"invalid_request","message":"Invalid wallet request size."}}"#));
    }
    let result = env.convert_byte_array(request)
        .map(Zeroizing::new)
        .map_err(|_| "Could not read wallet request")
        .and_then(|bytes| {
            let request = std::str::from_utf8(&bytes).map_err(|_| "Invalid wallet request encoding")?;
            let reply = std::panic::catch_unwind(|| zucchini_native::call_json(request))
                .unwrap_or_else(|_| r#"{"ok":false,"error":{"code":"engine_unavailable","message":"Restart the wallet application."}}"#.into());
            Ok(Zeroizing::new(reply.into_bytes()))
        });
    match result {
        Ok(bytes) => return_bytes(&mut env, Ok(bytes.as_slice())),
        Err(message) => return_bytes(&mut env, Err::<&[u8], _>(message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_testnet_account_zero_receivers_from_the_legacy_wallet_fixture() {
        let phrase = b"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        assert_eq!(
            address(phrase).unwrap(),
            concat!(
                "utest159hstd8zs5leyp7y0s8rmxtqa4cnxuch8q9h7a43rqzuwmvf6v",
                "wahh6txh893d32uwylf2wldftzhu9v5l0xrjx44ug5h5m40e4cjjjwjxsee3neqcxl05ke0t7xkad0qll",
                "skv7nt75ynxrzh8n76ypfqeult2dd8qhyz7ypz53f0ahjc4rnpmmm0dlqv35hc65tqy8053ztz6ll9al"
            ),
        );
    }

    #[test]
    #[ignore = "Read-only live mainnet sync from a newly generated account"]
    fn freshly_created_mainnet_wallet_reaches_tip() {
        use serde_json::{Value, json};
        let call = |request: Value| -> Value {
            let response: Value = serde_json::from_str(&zucchini_native::call_json(&request.to_string())).unwrap();
            assert_eq!(response["ok"], true, "{}", response["error"]);
            response["result"].clone()
        };
        let session = call(json!({"operation":"create","network":"mainnet"}))["sessionId"].clone();
        let mut synced = false;
        for _ in 0..4 {
            let state = call(json!({"operation":"sync","sessionId":session}));
            if state["synchronized"] == true {
                synced = true;
                break;
            }
        }
        call(json!({"operation":"lock","sessionId":session}));
        assert!(synced, "fresh mainnet wallet did not reach the chain tip");
    }

    #[test]
    fn malformed_imports_do_not_derive_an_address() {
        for phrase in [&[0xff][..], b"", b"unrecognized", &b"abandon ".repeat(12)] {
            assert!(address(phrase).is_err());
        }
    }
}

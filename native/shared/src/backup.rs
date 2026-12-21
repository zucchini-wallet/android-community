//! Portable extension-compatible backups. All cryptography is the existing vault format.
use super::{Failure, Request, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;
use zucchini_wallet_vault::{decrypt_vault, encrypt_vault, VAULT_NONCE_LENGTH, VAULT_SALT_LENGTH};
const MAX_BACKUP: usize = 64 * 1024;
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Backup { exported_at_epoch_ms: u64, schema: String, vault: Vault, version: u32 }
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Vault { created_at_epoch_ms: u64, engine_api_version: String, envelope_base64: String, schema: String, version: u32 }
fn invalid() -> Failure { Failure("backup_authentication", "The backup or password could not be verified. No wallet was replaced.") }
pub(super) fn handle(r: &Request) -> Result<Value> {
    let password = r.password.as_deref().ok_or_else(invalid)?;
    if password.is_empty() || password.len() > 1024 { return Err(invalid()); }
    match r.operation.as_str() {
        "exportBackup" => {
            if password.chars().count() < 12 { return Err(Failure("backup_password", "Use at least 12 characters for your backup password.")); }
            let words = r.mnemonic.as_deref().ok_or_else(invalid)?;
            let mut salt = [0u8; VAULT_SALT_LENGTH]; let mut nonce = [0u8; VAULT_NONCE_LENGTH];
            OsRng.fill_bytes(&mut salt); OsRng.fill_bytes(&mut nonce);
            let envelope = encrypt_vault(words.as_bytes(), password.as_bytes(), &salt, &nonce).map_err(|_| invalid())?;
            let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| invalid())?.as_millis()).map_err(|_| invalid())?;
            let backup = Backup { exported_at_epoch_ms: now, schema: "zucchini.encrypted-wallet-backup".into(), version: 1,
                vault: Vault { created_at_epoch_ms: now, engine_api_version: "0.1.0-alpha.24".into(), envelope_base64: STANDARD.encode(envelope), schema: "zucchini.encrypted-vault".into(), version: 1 } };
            let text = serde_json::to_string(&backup).map_err(|_| invalid())?;
            Ok(json!({"backup":text}))
        },
        "importBackup" => {
            let text = r.backup.as_deref().ok_or_else(invalid)?;
            if text.is_empty() || text.len() > MAX_BACKUP { return Err(invalid()); }
            let backup: Backup = serde_json::from_str(text).map_err(|_| invalid())?;
            let version = backup.vault.engine_api_version.strip_prefix("0.1.0-alpha.").and_then(|v| v.parse::<u32>().ok());
            if backup.schema != "zucchini.encrypted-wallet-backup" || backup.version != 1 || backup.exported_at_epoch_ms == 0 || backup.vault.created_at_epoch_ms == 0
                || backup.vault.schema != "zucchini.encrypted-vault" || backup.vault.version != 1 || !version.is_some_and(|v| (8..=24).contains(&v)) { return Err(invalid()); }
            let envelope = STANDARD.decode(&backup.vault.envelope_base64).map_err(|_| invalid())?;
            let words = decrypt_vault(&envelope, password.as_bytes()).map_err(|_| invalid())?;
            let phrase = Zeroizing::new(String::from_utf8(words.to_vec()).map_err(|_| invalid())?);
            Ok(json!({"mnemonic":phrase.as_str()}))
        },
        _ => Err(invalid())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn request(value: Value) -> Request { serde_json::from_value(value).unwrap() }
    #[test]
    fn portable_backup_authenticates_and_is_extension_v1() {
        let words = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let r = request(json!({"operation":"exportBackup", "mnemonic":words,"password":"a disposable test password"}));
        let value = handle(&r).unwrap_or_else(|_| panic!("export failed"));
        let text = value["backup"].as_str().unwrap();
        assert!(!text.contains(words));
        let b: Backup = serde_json::from_str(text).unwrap();
        let envelope = STANDARD.decode(b.vault.envelope_base64).unwrap();
        assert_eq!(&envelope[..8], b"ZUCVAULT");
        assert_eq!(decrypt_vault(&envelope, b"a disposable test password").unwrap().as_slice(), words.as_bytes());
        let good = request(json!({"operation":"importBackup","backup":text,"password":"a disposable test password"}));
        assert_eq!(handle(&good).unwrap_or_else(|_| panic!("import failed"))["mnemonic"], words);
        let bad = request(json!({"operation":"importBackup","backup":text,"password":"incorrect password"}));
        assert!(handle(&bad).is_err());
        let malformed = request(json!({"operation":"importBackup","backup":"{}","password":"a disposable test password"}));
        assert!(handle(&malformed).is_err());
    }
}

//! Account-scoped Intents recovery storage, independent of the Zcash network cache.
//! No wallet secret or encryption key leaves RecoverySeedVault.
use super::*;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs::File;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

const SCHEMA: &str = "zucchini.near-intents-journal/v1";
const MAX_BYTES: usize = 256 * 1024;
const MAX_RECORDS: usize = 128;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Authorization {
    pub request_id: String,
    pub review: Value,
    pub signed_data: Value,
    pub status: String,
    pub created_at: u64,
    pub updated_at: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Journal {
    schema: String,
    version: u32,
    network: String,
    pub account_id: String,
    pub orders: BTreeMap<String, Value>,
    pub authorizations: BTreeMap<String, Authorization>,
}

impl Journal {
    fn empty(account_id: String, version: u32, confidential: bool) -> Self {
        Self {
            schema: if confidential {
                "zucchini.confidential-intents-journal/v1".into()
            } else if version == 1 {
                SCHEMA.into()
            } else {
                "zucchini.near-intents-journal/v2".into()
            },
            version,
            network: "mainnet".into(),
            account_id,
            orders: BTreeMap::new(),
            authorizations: BTreeMap::new(),
        }
    }
    fn validate(&self, account_id: &str, version: u32, confidential: bool) -> Result<()> {
        if self.schema
            != (if confidential {
                "zucchini.confidential-intents-journal/v1"
            } else if version == 1 {
                SCHEMA
            } else {
                "zucchini.near-intents-journal/v2"
            })
            || self.version != version
            || self.network != "mainnet"
            || self.account_id != account_id
            || self.orders.len() > MAX_RECORDS
            || self.authorizations.len() > MAX_RECORDS
            || self
                .orders
                .iter()
                .any(|(key, value)| !valid_id(key) || !value.is_object())
            || self.authorizations.iter().any(|(key, value)| {
                !valid_id(key)
                    || value.request_id != *key
                    || !value.review.is_object()
                    || !value.signed_data.is_object()
                    || ![
                        "signed",
                        "submitted",
                        "processing",
                        "success",
                        "refunded",
                        "failed",
                        "inert",
                    ]
                    .contains(&value.status.as_str())
                    || value.updated_at < value.created_at
            })
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn has_unresolved(&self) -> bool {
        // A failed/expired submission can still contain a live spending capability.
        self.authorizations
            .values()
            .any(|record| !["success", "refunded", "inert"].contains(&record.status.as_str()))
    }
}

pub(super) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}
fn invalid() -> Failure {
    Failure(
        "intents_journal_invalid",
        "The saved Intents history could not be verified. Keep this wallet and recover the existing operation.",
    )
}

pub(super) fn account_id_for_version(s: &Session, version: u32) -> Result<String> {
    match version {
        1 => Ok(s
            .vault
            .evm_account(0)
            .map_err(vault_error)?
            .address
            .to_ascii_lowercase()),
        2 => Ok(s
            .vault
            .near_intents_signer_metadata_v2()
            .map_err(vault_error)?
            .signer
            .account_id),
        _ => Err(invalid()),
    }
}
#[cfg(test)]
pub(super) fn path(s: &Session) -> Result<PathBuf> {
    path_for_version(s, 1)
}
#[cfg(test)]
pub(super) fn path_for_version(s: &Session, version: u32) -> Result<PathBuf> {
    path_for_profile(s, version, false)
}
pub(super) fn path_for_profile(s: &Session, version: u32, confidential: bool) -> Result<PathBuf> {
    if confidential && version != 2 {
        return Err(invalid());
    }
    let account = account_id_for_version(s, version)?;
    if account.len() != 42
        || !account.starts_with("0x")
        || !account[2..].bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(invalid());
    }
    let parent = s
        .path
        .as_ref()
        .and_then(|path| path.parent())
        .ok_or(Failure(
            "wallet_storage",
            "Save this wallet before using Intents.",
        ))?;
    let prefix = if confidential {
        "intents-confidential-v1-mainnet"
    } else if version == 1 {
        "intents-mainnet"
    } else {
        "intents-v2-mainnet"
    };
    Ok(parent.join(format!("{prefix}-{}.state", &account[2..])))
}

/// An exclusive filesystem lock covers read/check/sign/save, including other app processes.
pub(super) struct LockedJournal {
    _lock: File,
    path: PathBuf,
    identity_version: u32,
    confidential: bool,
    pub journal: Journal,
}
impl LockedJournal {
    #[cfg(test)]
    pub fn open(s: &Session) -> Result<Self> {
        Self::open_version(s, 1)
    }
    #[cfg(test)]
    pub fn open_version(s: &Session, version: u32) -> Result<Self> {
        Self::open_profile(s, version, false)
    }
    pub fn open_profile(s: &Session, version: u32, confidential: bool) -> Result<Self> {
        let path = path_for_profile(s, version, confidential)?;
        let lock_path = path.with_extension("lock");
        if let Ok(metadata) = fs::symlink_metadata(&lock_path)
            && !metadata.file_type().is_file()
        {
            return Err(invalid());
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&lock_path)
            .map_err(io_error)?;
        let opened = lock.metadata().map_err(io_error)?;
        let entry = fs::symlink_metadata(&lock_path).map_err(io_error)?;
        if !entry.file_type().is_file()
            || opened.ino() != entry.ino()
            || opened.dev() != entry.dev()
        {
            return Err(invalid());
        }
        lock.try_lock().map_err(|_| {
            Failure(
                "intents_busy",
                "Another wallet window is updating Intents. Try again shortly.",
            )
        })?;
        let account = account_id_for_version(s, version)?;
        let journal = match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Journal::empty(account.clone(), version, confidential)
            }
            Err(error) => return Err(io_error(error)),
            Ok(metadata) => {
                if !metadata.file_type().is_file() || metadata.len() > (MAX_BYTES + 4096) as u64 {
                    return Err(invalid());
                }
                let envelope = fs::read(&path).map_err(io_error)?;
                let plaintext = if confidential {
                    s.vault.decrypt_confidential_intents_state(&envelope)
                } else if version == 1 {
                    s.vault.decrypt_near_intents_state(&envelope)
                } else {
                    s.vault.decrypt_near_intents_state_v2(&envelope)
                }
                .map_err(|_| invalid())?;
                if plaintext.len() > MAX_BYTES {
                    return Err(invalid());
                }
                serde_json::from_slice::<Journal>(&plaintext).map_err(|_| invalid())?
            }
        };
        journal.validate(&account, version, confidential)?;
        Ok(Self {
            _lock: lock,
            path,
            identity_version: version,
            confidential,
            journal,
        })
    }
    pub fn save(&mut self, s: &Session) -> Result<()> {
        if self.journal.orders.len() > MAX_RECORDS
            || self.journal.authorizations.len() > MAX_RECORDS
        {
            return Err(Failure(
                "intents_history_full",
                "Intents history is full. Open History to remove completed entries you no longer need.",
            ));
        }
        self.journal.validate(
            &account_id_for_version(s, self.identity_version)?,
            self.identity_version,
            self.confidential,
        )?;
        let plaintext = Zeroizing::new(serde_json::to_vec(&self.journal).map_err(|_| invalid())?);
        if plaintext.len() > MAX_BYTES {
            return Err(Failure(
                "intents_history_full",
                "Intents history is full. Open History to remove completed entries you no longer need.",
            ));
        }
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let envelope = if self.confidential {
            s.vault
                .encrypt_confidential_intents_state(&plaintext, &nonce)
        } else if self.identity_version == 1 {
            s.vault.encrypt_near_intents_state(&plaintext, &nonce)
        } else {
            s.vault.encrypt_near_intents_state_v2(&plaintext, &nonce)
        }
        .map_err(|_| invalid())?;
        let temporary = self.path.with_extension(format!("{}.tmp", token()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)
                .map_err(io_error)?;
            file.write_all(&envelope).map_err(io_error)?;
            file.sync_all().map_err(io_error)?;
            fs::rename(&temporary, &self.path).map_err(io_error)?;
            File::open(self.path.parent().ok_or_else(invalid)?)
                .map_err(io_error)?
                .sync_all()
                .map_err(io_error)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
    pub fn ensure_removable(&self) -> Result<()> {
        if self.journal.has_unresolved()
            || self.journal.orders.values().any(|wrapper| {
                let order = &wrapper["operation"];
                !order_terminal(wrapper)
                    && ((order["kind"] == "pay"
                        && (!order["authorization"].is_null()
                            || wrapper["authorizationRequested"] == true))
                        || (order["kind"] == "fund"
                            && (has_origin_transaction(wrapper)
                                || [
                                    "PROCESSING",
                                    "KNOWN_DEPOSIT_TX",
                                    "INCOMPLETE_DEPOSIT",
                                    "SUCCESS",
                                ]
                                .contains(
                                    &order["evidence"]["providerStatus"]
                                        .as_str()
                                        .unwrap_or_default(),
                                ))))
            })
        {
            return Err(Failure(
                "intents_recovery_required",
                "Recover pending Intents payments before removing this wallet.",
            ));
        }
        Ok(())
    }
    pub fn remove(self) -> Result<()> {
        self.ensure_removable()?;
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(error)),
        }
    }
}

pub(super) fn has_origin_transaction(wrapper: &Value) -> bool {
    wrapper["operation"]["evidence"]["fundingTransactionHash"]
        .as_str()
        .is_some()
        || wrapper["originTransactionHash"].as_str().is_some()
        || wrapper["originTransactionHashes"]
            .as_array()
            .is_some_and(|values| !values.is_empty())
}

pub(super) fn private_conversion(order: &Value) -> bool {
    order["ledger"] == "confidential"
        && order["identityVersion"] == 2
        && order["kind"] == "pay"
        && order["request"]["destinationAssetId"] == "nep141:zec.omft.near"
        && order["request"]["recipientAddress"] == order["accountId"]
}
pub(super) fn private_confirmation(order: &Value, status: &str) -> bool {
    let evidence = &order["evidence"];
    let proof = &evidence["confirmation"];
    let asset = if status == "REFUNDED" {
        &order["request"]["originAssetId"]
    } else {
        &order["request"]["destinationAssetId"]
    };
    order["ledger"] == "confidential"
        && order["identityVersion"] == 2
        && proof["kind"] == "provider_confirmed_private"
        && proof["status"] == status
        && proof["accountId"] == order["accountId"]
        && proof["assetId"] == *asset
        && proof["amountAtomic"].as_str().is_some_and(|n| {
            let canonical = !n.is_empty()
                && !n.starts_with('0')
                && n.len() <= 39
                && n.bytes().all(|c| c.is_ascii_digit());
            let bound = if status == "SUCCESS" {
                &order["quote"]["minimumAmountOutAtomic"]
            } else {
                &order["request"]["amountAtomic"]
            };
            canonical
                && n.parse::<u128>()
                    .ok()
                    .zip(bound.as_str().and_then(|v| v.parse::<u128>().ok()))
                    .is_some_and(|(amount, bound)| {
                        if status == "SUCCESS" {
                            amount >= bound && bound > 0
                        } else {
                            amount <= bound
                        }
                    })
        })
        && proof["observedAtEpochSeconds"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= intents::funding_clock().unwrap_or(0).saturating_add(30))
}
pub(super) fn order_terminal(wrapper: &Value) -> bool {
    let order = &wrapper["operation"];
    let evidence = &order["evidence"];
    if evidence["safeToRetry"] != true {
        return false;
    }
    let has_hashes = |field: &str| {
        evidence[field]
            .as_array()
            .is_some_and(|values| !values.is_empty())
    };
    let unsigned_unused = order["authorization"].is_null()
        && wrapper["authorizationRequested"] != true
        && wrapper["localFunding"].is_null()
        && !has_origin_transaction(wrapper)
        && evidence["providerStatus"]
            .as_str()
            .is_none_or(|status| status == "PENDING_DEPOSIT");
    match order["state"].as_str().unwrap_or_default() {
        "COMPLETE" => {
            evidence["providerStatus"] == "SUCCESS"
                && (if order["kind"] == "fund" || private_conversion(order) {
                    (evidence["nearTransactionHash"].as_str().is_some()
                        && order["ledger"] != "confidential")
                        || private_confirmation(order, "SUCCESS")
                } else {
                    has_hashes("destinationTransactionHashes")
                })
        }
        "REFUNDED" => {
            evidence["providerStatus"] == "REFUNDED"
                && (if order["ledger"] == "confidential" {
                    private_confirmation(order, "REFUNDED")
                } else {
                    has_hashes("refundTransactionHashes")
                })
        }
        "EXPIRED" => {
            if order["ledger"] == "confidential" {
                unsigned_unused
            } else {
                order["kind"] == "pay" || !has_origin_transaction(wrapper)
            }
        }
        "FAILED" => unsigned_unused,
        "CANCELLED" => order["authorization"].is_null() && !has_origin_transaction(wrapper),
        _ => false,
    }
}

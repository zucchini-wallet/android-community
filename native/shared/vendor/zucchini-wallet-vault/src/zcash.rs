use bip32::{DerivationPath, XPrv};
use k256::ecdsa::SigningKey;
use orchard::keys::{
    FullViewingKey as OrchardFullViewingKey, Scope, SpendAuthorizingKey,
    SpendingKey as OrchardSpendingKey,
};
use pczt::roles::{
    signer::{Error as SignerError, Signer},
    updater::Updater,
};
use ripemd::Ripemd160;
use sapling::zip32::ExtendedSpendingKey as SaplingSpendingKey;
use sha2::{Digest, Sha256};
use zcash_address::{
    ToAddress, ZcashAddress,
    unified::{Address as UnifiedAddress, Encoding, Receiver, Revision, Uitem},
};
use zcash_keys::keys::{UnifiedFullViewingKey, UnifiedSpendingKey};
use zcash_protocol::consensus::{NetworkConstants, Parameters};
use zip32::{AccountId, ChildIndex, DiversifierIndex};
use zucchini_wallet_core::Network;

use crate::{MAX_ACCOUNT_INDEX, VaultError};

/// Public Zcash account metadata safe to return to an application UI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ZcashAccount {
    pub account_index: u32,
    pub network: Network,
    pub sapling_address: String,
    pub transparent_address: String,
    pub unified_address: String,
}

pub(crate) fn account(
    seed: &[u8],
    network: Network,
    index: u32,
) -> Result<ZcashAccount, VaultError> {
    if index > MAX_ACCOUNT_INDEX {
        return Err(VaultError::InvalidAccountIndex(index));
    }
    let account_id =
        AccountId::try_from(index).map_err(|_| VaultError::InvalidAccountIndex(index))?;
    let parameters = network.consensus_parameters();
    let coin_type = parameters.coin_type();

    let orchard_spending_key = OrchardSpendingKey::from_zip32_seed(seed, coin_type, account_id)
        .map_err(|_| VaultError::ZcashDerivation)?;
    let orchard_viewing_key = OrchardFullViewingKey::from(&orchard_spending_key);
    let orchard_address = orchard_viewing_key.address_at(DiversifierIndex::new(), Scope::External);

    let sapling_spending_key = SaplingSpendingKey::from_path(
        &SaplingSpendingKey::master(seed),
        &[
            ChildIndex::hardened(32),
            ChildIndex::hardened(coin_type),
            account_id.into(),
        ],
    );
    let (_, sapling_address) = sapling_spending_key.default_address();
    let transparent_receiver = transparent_receiver(seed, coin_type, index)?;

    let unified_address = UnifiedAddress::try_from_items(Revision::R0, vec![
        Uitem::Data(Receiver::Orchard(orchard_address.to_raw_address_bytes())),
        Uitem::Data(Receiver::Sapling(sapling_address.to_bytes())),
        Uitem::Data(Receiver::P2pkh(transparent_receiver)),
    ])
    .map_err(|_| VaultError::ZcashDerivation)?;
    let network_type = parameters.network_type();
    let sapling_address =
        ZcashAddress::from_sapling(network_type, sapling_address.to_bytes()).encode();
    let transparent_address =
        ZcashAddress::from_transparent_p2pkh(network_type, transparent_receiver).encode();
    let unified_address = ZcashAddress::from_unified(network_type, unified_address).encode();

    Ok(ZcashAccount {
        account_index: index,
        network,
        sapling_address,
        transparent_address,
        unified_address,
    })
}

pub(crate) fn unified_full_viewing_key(
    seed: &[u8],
    network: Network,
    index: u32,
) -> Result<UnifiedFullViewingKey, VaultError> {
    unified_spending_key(seed, network, index).map(|key| key.to_unified_full_viewing_key())
}

pub(super) fn unified_spending_key(
    seed: &[u8],
    network: Network,
    index: u32,
) -> Result<UnifiedSpendingKey, VaultError> {
    if index > MAX_ACCOUNT_INDEX {
        return Err(VaultError::InvalidAccountIndex(index));
    }
    let account_id =
        AccountId::try_from(index).map_err(|_| VaultError::InvalidAccountIndex(index))?;
    UnifiedSpendingKey::from_seed(&network.consensus_parameters(), seed, account_id)
        .map_err(|_| VaultError::ZcashDerivation)
}

pub(crate) fn authorize_zcash_pczt(
    seed: &[u8],
    network: Network,
    index: u32,
    pczt: pczt::Pczt,
) -> Result<pczt::Pczt, VaultError> {
    authorize_scoped_pczt(seed, network, index, pczt, None)
}

pub(super) fn authorize_scoped_pczt(
    seed: &[u8],
    network: Network,
    index: u32,
    pczt: pczt::Pczt,
    refund_child: Option<u32>,
) -> Result<pczt::Pczt, VaultError> {
    let usk = unified_spending_key(seed, network, index)?;
    let transparent_private_key =
        scoped_private_key(seed, network.consensus_parameters().coin_type(), index, refund_child)?;
    let transparent_spending_key =
        secp256k1::SecretKey::from_secret_bytes(transparent_private_key.to_bytes().into())
            .map_err(|_| VaultError::ZcashDerivation)?;
    let sapling_ask = &usk.sapling().expsk.ask;
    let sapling_proof_generation_key = usk.sapling().expsk.proof_generation_key();
    let sapling_spends = pczt
        .sapling()
        .spends()
        .iter()
        .enumerate()
        .map(|(spend_index, _)| spend_index)
        .collect::<Vec<_>>();
    let pczt = Updater::new(pczt)
        .update_sapling_with(|mut updater| {
            for spend_index in sapling_spends {
                updater.update_spend_with(spend_index, |mut spend| {
                    spend.set_proof_generation_key(sapling_proof_generation_key.clone())
                })?;
            }
            Ok(())
        })
        .map_err(|_| VaultError::ZcashTransactionAuthorization)?
        .finish();
    let orchard_ask = SpendAuthorizingKey::from(usk.orchard());
    let mut signer = Signer::new(pczt).map_err(|_| VaultError::ZcashTransactionAuthorization)?;
    sign_transparent_bundle(&mut signer, &transparent_spending_key)?;
    sign_sapling_bundle(&mut signer, sapling_ask)?;
    sign_orchard_bundle(&mut signer, &orchard_ask, false)?;
    sign_orchard_bundle(&mut signer, &orchard_ask, true)?;
    Ok(signer.finish())
}

fn sign_transparent_bundle(
    signer: &mut Signer,
    spending_key: &secp256k1::SecretKey,
) -> Result<(), VaultError> {
    for index in 0.. {
        match signer.sign_transparent(index, spending_key) {
            Err(SignerError::InvalidIndex) => break,
            Ok(()) => {}
            Err(_) => return Err(VaultError::ZcashTransactionAuthorization),
        }
    }
    Ok(())
}

fn sign_sapling_bundle(
    signer: &mut Signer,
    ask: &sapling::keys::SpendAuthorizingKey,
) -> Result<(), VaultError> {
    for index in 0.. {
        match signer.sign_sapling(index, ask) {
            Err(SignerError::InvalidIndex) => break,
            Ok(())
            | Err(SignerError::SaplingSign(sapling::pczt::SignerError::WrongSpendAuthorizingKey)) =>
                {}
            Err(_) => return Err(VaultError::ZcashTransactionAuthorization),
        }
    }
    Ok(())
}

fn sign_orchard_bundle(
    signer: &mut Signer,
    ask: &SpendAuthorizingKey,
    ironwood: bool,
) -> Result<(), VaultError> {
    for index in 0.. {
        let result = if ironwood {
            signer.sign_ironwood(index, ask)
        } else {
            signer.sign_orchard(index, ask)
        };
        match result {
            Err(SignerError::InvalidIndex) => break,
            Ok(())
            | Err(
                SignerError::OrchardSign(orchard::pczt::SignerError::WrongSpendAuthorizingKey)
                | SignerError::IronwoodSign(orchard::pczt::SignerError::WrongSpendAuthorizingKey),
            ) => {}
            Err(_) => return Err(VaultError::ZcashTransactionAuthorization),
        }
    }
    Ok(())
}

fn transparent_receiver(seed: &[u8], coin_type: u32, index: u32) -> Result<[u8; 20], VaultError> {
    let private_key = transparent_private_key(seed, coin_type, index)?;
    let signer =
        SigningKey::from_slice(&private_key.to_bytes()).map_err(|_| VaultError::ZcashDerivation)?;
    let encoded = signer.verifying_key().to_encoded_point(true);
    let hash = Ripemd160::digest(Sha256::digest(encoded.as_bytes()));
    Ok(hash.into())
}

fn transparent_private_key(seed: &[u8], coin_type: u32, index: u32) -> Result<XPrv, VaultError> {
    scoped_private_key(seed, coin_type, index, None)
}

fn scoped_private_key(seed: &[u8], coin_type: u32, index: u32, refund_child: Option<u32>) -> Result<XPrv, VaultError> {
    let (scope, child) = match refund_child {
        Some(child) if child < 1 << 31 => (2, child),
        Some(_) => return Err(VaultError::ZcashDerivation),
        None => (0, 0),
    };
    let derivation_path = format!("m/44'/{coin_type}'/{index}'/{scope}/{child}");
    let parsed_path = derivation_path
        .parse::<DerivationPath>()
        .map_err(|_| VaultError::ZcashDerivation)?;
    XPrv::derive_from_path(seed, &parsed_path).map_err(|_| VaultError::ZcashDerivation)
}

#[cfg(test)]
mod tests {
    use crate::{RecoverySeedVault, ZcashNetwork};

    const FIXTURE_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn derives_network_specific_unified_and_transparent_addresses() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");

        let mainnet = vault
            .zcash_account(ZcashNetwork::Mainnet, 0)
            .expect("mainnet account should derive");
        let testnet = vault
            .zcash_account(ZcashNetwork::Testnet, 0)
            .expect("testnet account should derive");

        assert!(mainnet.unified_address.starts_with("u1"));
        assert!(mainnet.sapling_address.starts_with("zs1"));
        assert!(mainnet.transparent_address.starts_with("t1"));
        assert!(testnet.unified_address.starts_with("utest1"));
        assert!(testnet.sapling_address.starts_with("ztestsapling1"));
        assert!(testnet.transparent_address.starts_with("tm"));
        assert_ne!(mainnet.unified_address, testnet.unified_address);
        assert_ne!(mainnet.sapling_address, testnet.sapling_address);
        assert_ne!(mainnet.transparent_address, testnet.transparent_address);
    }

    #[test]
    fn derivation_is_deterministic_and_account_scoped() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");

        let first = vault
            .zcash_account(ZcashNetwork::Mainnet, 0)
            .expect("account zero should derive");
        let repeated = vault
            .zcash_account(ZcashNetwork::Mainnet, 0)
            .expect("account zero should derive again");
        let second = vault
            .zcash_account(ZcashNetwork::Mainnet, 1)
            .expect("account one should derive");

        assert_eq!(first, repeated);
        assert_ne!(first.unified_address, second.unified_address);
        assert_ne!(first.sapling_address, second.sapling_address);
        assert_ne!(first.transparent_address, second.transparent_address);
    }
}

use bip32::{DerivationPath, XPrv};
use k256::ecdsa::{SigningKey, VerifyingKey};
use sha3::{Digest, Keccak256};

use crate::{MAX_ACCOUNT_INDEX, VaultError};

/// EIP-155 chain ID for Base mainnet.
pub const BASE_MAINNET_CHAIN_ID: u64 = 8_453;

/// Canonical native USDC proxy on Base mainnet.
pub const BASE_USDC_CONTRACT: [u8; 20] = [
    0x83, 0x35, 0x89, 0xfc, 0xd6, 0xed, 0xb6, 0xe0, 0x8f, 0x4c, 0x7c, 0x32, 0xd4, 0xf7, 0x1b, 0x54,
    0xbd, 0xa0, 0x29, 0x13,
];

/// Live EIP-712 domain separator returned by Base USDC (`USD Coin`, version `2`).
pub const BASE_USDC_DOMAIN_SEPARATOR: [u8; 32] = [
    0x02, 0xfa, 0x72, 0x65, 0xe7, 0xc5, 0xd8, 0x11, 0x18, 0x67, 0x37, 0x27, 0x95, 0x76, 0x99, 0xe4,
    0xd6, 0x8f, 0x74, 0xcd, 0x74, 0xb7, 0xdb, 0x77, 0xda, 0x71, 0x0f, 0xe8, 0xa2, 0xc7, 0x83, 0x4f,
];

/// Base Sepolia USDC (`USDC`, version `2`), verified on chain.
pub const BASE_SEPOLIA_USDC_DOMAIN_SEPARATOR: [u8; 32] = [
    0x71, 0xf1, 0x7a, 0x3b, 0x2f, 0xf3, 0x73, 0xb8, 0x03, 0xd7, 0x0a, 0x5a, 0x07, 0xc0, 0x46, 0xc1,
    0xa2, 0xbc, 0x8e, 0x89, 0xc0, 0x9e, 0xf7, 0x22, 0xfc, 0xb0, 0x47, 0xab, 0xe9, 0x4c, 0x98, 0x18,
];

/// Longest authorization lifetime accepted at the signing boundary.
pub const MAX_BASE_USDC_AUTHORIZATION_WINDOW_SECONDS: u64 = 15 * 60;

const TRANSFER_WITH_AUTHORIZATION_TYPE: &[u8] = b"TransferWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)";

/// Public metadata for a deterministically derived EVM account.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EvmAccount {
    pub address: String,
    pub derivation_path: String,
}

/// Recoverable 65-byte EIP-191 signature.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EvmPersonalSignature([u8; 65]);

impl EvmPersonalSignature {
    /// Returns `r || s || v` bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 65] {
        &self.0
    }
}

/// Fixed fields for one Base USDC EIP-3009 transfer authorization.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BaseUsdcTransferAuthorization {
    pub to: [u8; 20],
    pub value: [u8; 32],
    pub valid_after: u64,
    pub valid_before: u64,
    pub nonce: [u8; 32],
}

/// Reviewed Buy settlement fields. The payer is derived inside the vault.
/// The caller must pin the adapter deployment before exposing this approval flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BaseBuySettlement {
    pub chain_id: u64,
    pub adapter: [u8; 20],
    pub purchase_id: [u8; 32],
    pub conversion_id: [u8; 32],
    pub deposit: [u8; 20],
    pub total: [u8; 32],
    pub service_fee: u64,
    pub valid_after: u64,
    pub valid_before: u64,
    pub salt: [u8; 32],
}

pub const BUY_SERVICE_FEE_TREASURY: [u8; 20] = [
    0xfb, 0x83, 0x0e, 0xcd, 0x5e, 0x07, 0x68, 0x48, 0xda, 0x90, 0x0c, 0x67, 0x75, 0x06, 0x74, 0x53,
    0xe2, 0x1c, 0xdb, 0xb3,
];
const BUY_SETTLEMENT_TERMS_TYPE: &[u8] = b"BuySettlement(uint256 chainId,address adapter,address payer,bytes32 purchaseId,bytes32 conversionId,address deposit,address treasury,uint256 total,uint256 serviceFee,uint256 validAfter,uint256 validBefore,bytes32 salt)";
const RECEIVE_WITH_AUTHORIZATION_TYPE: &[u8] = b"ReceiveWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)";

impl BaseBuySettlement {
    /// Computes the contract's commitment from the reviewed terms and derived payer.
    /// # Errors
    /// Rejects invalid destinations, fee amounts, identifiers and validity windows.
    pub fn authorization_nonce(&self, payer: &[u8; 20]) -> Result<[u8; 32], VaultError> {
        let mut fee = [0_u8; 32];
        fee[24..].copy_from_slice(&self.service_fee.to_be_bytes());
        if ![BASE_MAINNET_CHAIN_ID, 84_532].contains(&self.chain_id)
            || self.adapter == [0; 20]
            || *payer == [0; 20]
            || self.deposit == [0; 20]
            || self.deposit == self.adapter
            || self.deposit == *payer
            || self.deposit == BUY_SERVICE_FEE_TREASURY
            || self.adapter == *payer
            || self.purchase_id == [0; 32]
            || self.conversion_id == [0; 32]
            || self.salt == [0; 32]
            || ![0, 1_000_000].contains(&self.service_fee)
            || self.total <= fee
            || self.valid_before <= self.valid_after
            || self.valid_before - self.valid_after > MAX_BASE_USDC_AUTHORIZATION_WINDOW_SECONDS
        {
            return Err(VaultError::InvalidEvmAuthorization);
        }
        let mut encoded = [0_u8; 32 * 13];
        encoded[..32].copy_from_slice(&Keccak256::digest(BUY_SETTLEMENT_TERMS_TYPE));
        encoded[56..64].copy_from_slice(&self.chain_id.to_be_bytes());
        encoded[76..96].copy_from_slice(&self.adapter);
        encoded[108..128].copy_from_slice(payer);
        encoded[128..160].copy_from_slice(&self.purchase_id);
        encoded[160..192].copy_from_slice(&self.conversion_id);
        encoded[204..224].copy_from_slice(&self.deposit);
        encoded[236..256].copy_from_slice(&BUY_SERVICE_FEE_TREASURY);
        encoded[256..288].copy_from_slice(&self.total);
        encoded[288..320].copy_from_slice(&fee);
        encoded[344..352].copy_from_slice(&self.valid_after.to_be_bytes());
        encoded[376..384].copy_from_slice(&self.valid_before.to_be_bytes());
        encoded[384..416].copy_from_slice(&self.salt);
        Ok(Keccak256::digest(encoded).into())
    }
}

pub(crate) fn sign_base_buy_settlement(
    seed: &[u8],
    index: u32,
    terms: &BaseBuySettlement,
) -> Result<BaseUsdcTransferAuthorizationSignature, VaultError> {
    let (signer, _) = derive_signer(seed, index)?;
    let from = address_bytes(signer.verifying_key());
    let nonce = terms.authorization_nonce(&from)?;
    let authorization = BaseUsdcTransferAuthorization {
        to: terms.adapter,
        value: terms.total,
        valid_after: terms.valid_after,
        valid_before: terms.valid_before,
        nonce,
    };
    let domain = if terms.chain_id == 84_532 {
        BASE_SEPOLIA_USDC_DOMAIN_SEPARATOR
    } else {
        BASE_USDC_DOMAIN_SEPARATOR
    };
    let digest = base_usdc_authorization_digest_with_domain(
        &from,
        &authorization,
        RECEIVE_WITH_AUTHORIZATION_TYPE,
        &domain,
    );
    let (signature, recovery_id) = signer
        .sign_prehash_recoverable(&digest)
        .map_err(|_| VaultError::EvmSigning)?;
    let mut bytes = [0_u8; 65];
    bytes[..64].copy_from_slice(&signature.to_bytes());
    bytes[64] = recovery_id.to_byte() + 27;
    Ok(BaseUsdcTransferAuthorizationSignature(bytes))
}

/// Recoverable `r || s || v` signature for Base USDC `transferWithAuthorization`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BaseUsdcTransferAuthorizationSignature([u8; 65]);

impl BaseUsdcTransferAuthorizationSignature {
    /// Returns `r || s || v`, where `v` is 27 or 28 as expected by Base USDC.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 65] {
        &self.0
    }
}

pub(crate) fn account(seed: &[u8], index: u32) -> Result<EvmAccount, VaultError> {
    let (signer, derivation_path) = derive_signer(seed, index)?;
    Ok(EvmAccount {
        address: address(signer.verifying_key()),
        derivation_path,
    })
}

pub(crate) fn sign_personal_message(
    seed: &[u8],
    index: u32,
    message: &[u8],
) -> Result<EvmPersonalSignature, VaultError> {
    let (signer, _) = derive_signer(seed, index)?;
    let (signature, recovery_id) = signer
        .sign_digest_recoverable(eip191_digest(message))
        .map_err(|_| VaultError::EvmSigning)?;
    let mut bytes = [0_u8; 65];
    bytes[..64].copy_from_slice(&signature.to_bytes());
    bytes[64] = recovery_id.to_byte() + 27;
    Ok(EvmPersonalSignature(bytes))
}

pub(crate) fn public_key(seed: &[u8], index: u32) -> Result<[u8; 64], VaultError> {
    let (signer, _) = derive_signer(seed, index)?;
    let encoded = signer.verifying_key().to_encoded_point(false);
    encoded.as_bytes()[1..]
        .try_into()
        .map_err(|_| VaultError::InvalidEvmKey)
}

pub(crate) fn sign_base_usdc_transfer_authorization(
    seed: &[u8],
    index: u32,
    authorization: &BaseUsdcTransferAuthorization,
) -> Result<BaseUsdcTransferAuthorizationSignature, VaultError> {
    validate_base_usdc_authorization(authorization)?;
    let (signer, _) = derive_signer(seed, index)?;
    let from = address_bytes(signer.verifying_key());
    let digest = base_usdc_transfer_authorization_digest(&from, authorization);
    let (signature, recovery_id) = signer
        .sign_prehash_recoverable(&digest)
        .map_err(|_| VaultError::EvmSigning)?;
    let mut bytes = [0_u8; 65];
    bytes[..64].copy_from_slice(&signature.to_bytes());
    bytes[64] = recovery_id.to_byte() + 27;
    Ok(BaseUsdcTransferAuthorizationSignature(bytes))
}

fn validate_base_usdc_authorization(
    authorization: &BaseUsdcTransferAuthorization,
) -> Result<(), VaultError> {
    if authorization.to == [0_u8; 20]
        || authorization.value == [0_u8; 32]
        || authorization.valid_before <= authorization.valid_after
        || authorization.valid_before - authorization.valid_after
            > MAX_BASE_USDC_AUTHORIZATION_WINDOW_SECONDS
    {
        return Err(VaultError::InvalidEvmAuthorization);
    }
    Ok(())
}

fn base_usdc_transfer_authorization_digest(
    from: &[u8; 20],
    authorization: &BaseUsdcTransferAuthorization,
) -> [u8; 32] {
    base_usdc_authorization_digest(from, authorization, TRANSFER_WITH_AUTHORIZATION_TYPE)
}

fn base_usdc_authorization_digest(
    from: &[u8; 20],
    authorization: &BaseUsdcTransferAuthorization,
    type_name: &[u8],
) -> [u8; 32] {
    base_usdc_authorization_digest_with_domain(
        from,
        authorization,
        type_name,
        &BASE_USDC_DOMAIN_SEPARATOR,
    )
}

fn base_usdc_authorization_digest_with_domain(
    from: &[u8; 20],
    authorization: &BaseUsdcTransferAuthorization,
    type_name: &[u8],
    domain: &[u8; 32],
) -> [u8; 32] {
    let type_hash = Keccak256::digest(type_name);
    let mut encoded = [0_u8; 32 * 7];
    encoded[..32].copy_from_slice(&type_hash);
    encoded[32 + 12..64].copy_from_slice(from);
    encoded[64 + 12..96].copy_from_slice(&authorization.to);
    encoded[96..128].copy_from_slice(&authorization.value);
    encoded[152..160].copy_from_slice(&authorization.valid_after.to_be_bytes());
    encoded[184..192].copy_from_slice(&authorization.valid_before.to_be_bytes());
    encoded[192..224].copy_from_slice(&authorization.nonce);
    let struct_hash = Keccak256::digest(encoded);

    let mut envelope = [0_u8; 66];
    envelope[..2].copy_from_slice(b"\x19\x01");
    envelope[2..34].copy_from_slice(domain);
    envelope[34..].copy_from_slice(&struct_hash);
    Keccak256::digest(envelope).into()
}

fn derive_signer(seed: &[u8], index: u32) -> Result<(SigningKey, String), VaultError> {
    if index > MAX_ACCOUNT_INDEX {
        return Err(VaultError::InvalidAccountIndex(index));
    }
    let derivation_path = format!("m/44'/60'/0'/0/{index}");
    let parsed_path = derivation_path
        .parse::<DerivationPath>()
        .map_err(VaultError::EvmDerivation)?;
    let private_key =
        XPrv::derive_from_path(seed, &parsed_path).map_err(VaultError::EvmDerivation)?;
    let signer =
        SigningKey::from_slice(&private_key.to_bytes()).map_err(|_| VaultError::InvalidEvmKey)?;
    Ok((signer, derivation_path))
}

fn eip191_digest(message: &[u8]) -> Keccak256 {
    let mut digest = Keccak256::new();
    digest.update(b"\x19Ethereum Signed Message:\n");
    digest.update(message.len().to_string().as_bytes());
    digest.update(message);
    digest
}

fn address(verifying_key: &VerifyingKey) -> String {
    let address = address_bytes(verifying_key);
    let mut output = String::with_capacity(42);
    output.push_str("0x");
    for byte in address {
        use std::fmt::Write;
        write!(output, "{byte:02x}").expect("writing to a String cannot fail");
    }
    output
}

fn address_bytes(verifying_key: &VerifyingKey) -> [u8; 20] {
    let encoded = verifying_key.to_encoded_point(false);
    let hash = Keccak256::digest(&encoded.as_bytes()[1..]);
    hash[12..].try_into().expect("Keccak-256 has 32 bytes")
}

#[cfg(test)]
mod tests {
    use k256::ecdsa::{RecoveryId, Signature};

    use super::*;
    use crate::RecoverySeedVault;

    const FIXTURE_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn settlement_fixture() -> BaseBuySettlement {
        BaseBuySettlement {
            chain_id: BASE_MAINNET_CHAIN_ID,
            adapter: [0x11; 20],
            purchase_id: [1; 32],
            conversion_id: [2; 32],
            deposit: [0x33; 20],
            total: decimal_u256(25_000_000),
            service_fee: 1_000_000,
            valid_after: 1_800_000_000,
            valid_before: 1_800_000_600,
            salt: [3; 32],
        }
    }
    #[test]
    fn sepolia_settlement_matches_independent_fixture_and_is_chain_bound() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let mut terms = settlement_fixture();
        terms.chain_id = 84_532;
        let signature = vault.sign_base_buy_settlement(0, &terms).unwrap();
        let expected = "72fc39128d955f5aed869d61ddd5b129db52f38bf306f23d168f2c7212a998d008e134b30fba8033be8a6930f2570ecad187890ec9e8e2819310f318610c34e81c";
        assert_eq!(hex(signature.as_bytes()), expected);
        terms.chain_id = BASE_MAINNET_CHAIN_ID;
        assert_ne!(
            hex(vault
                .sign_base_buy_settlement(0, &terms)
                .unwrap()
                .as_bytes()),
            expected
        );
        terms.chain_id = 1;
        assert!(vault.sign_base_buy_settlement(0, &terms).is_err());
    }

    #[test]
    fn buy_settlement_signer_matches_independent_ethers_fixture() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let signed = vault
            .sign_base_buy_settlement(0, &settlement_fixture())
            .unwrap();
        assert_eq!(
            hex(signed.as_bytes()),
            "aa4f317433fd82fe23aa1547522dd3bfaaad9585cba6d994865bea93f6bca76d756fb4a3f1b4122945c9411440fc291d09aa9532e35bdcd724e0ca10100a56da1c"
        );
    }
    #[test]
    fn buy_settlement_signer_rejects_invalid_fees_and_terms() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "").unwrap();
        let mut terms = settlement_fixture();
        terms.service_fee = 1_000_001;
        assert!(vault.sign_base_buy_settlement(0, &terms).is_err());
        terms = settlement_fixture();
        terms.deposit = terms.adapter;
        assert!(vault.sign_base_buy_settlement(0, &terms).is_err());
        terms = settlement_fixture();
        terms.total = decimal_u256(1_000_000);
        assert!(vault.sign_base_buy_settlement(0, &terms).is_err());
        terms = settlement_fixture();
        terms.valid_before = terms.valid_after + 901;
        assert!(vault.sign_base_buy_settlement(0, &terms).is_err());
        terms = settlement_fixture();
        terms.service_fee = 0;
        assert!(vault.sign_base_buy_settlement(0, &terms).is_ok());
    }

    #[test]
    fn derives_the_published_first_account_fixture() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");
        let account = vault.evm_account(0).expect("fixture account should derive");

        assert_eq!(account.derivation_path, "m/44'/60'/0'/0/0");
        assert_eq!(
            account.address,
            "0x9858effd232b4033e47d90003d41ec34ecaeda94"
        );
    }

    #[test]
    fn personal_signature_recovers_the_derived_address() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");
        let message = b"Zucchini EVM fixture v1";
        let signed = vault
            .sign_evm_personal_message(0, message)
            .expect("fixture message should sign");
        let signature_hex =
            signed
                .as_bytes()
                .iter()
                .fold(String::with_capacity(130), |mut output, byte| {
                    use std::fmt::Write;
                    write!(output, "{byte:02x}").expect("writing to a String cannot fail");
                    output
                });
        let signature = Signature::try_from(&signed.0[..64])
            .expect("fixture signature should contain valid scalars");
        let recovery_id = RecoveryId::from_byte(signed.0[64] - 27)
            .expect("fixture signature should contain a valid recovery ID");
        let recovered =
            VerifyingKey::recover_from_digest(eip191_digest(message), &signature, recovery_id)
                .expect("signature should recover");

        assert_eq!(
            address(&recovered),
            "0x9858effd232b4033e47d90003d41ec34ecaeda94"
        );
        assert_eq!(
            signature_hex,
            "4004749d386beaded2d9325f6dc1154b2e6443e27045c2a5dbcda35e9e5e9ecc3d86a83eaae93f60fc022248e6992daefa7b53f7b3a6fbe320f56f96d62bff481c"
        );
    }

    #[test]
    fn base_usdc_authorization_matches_the_independent_ethers_fixture() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");
        let authorization = BaseUsdcTransferAuthorization {
            to: [0x11; 20],
            value: decimal_u256(1_234_567),
            valid_after: 1_720_000_000,
            valid_before: 1_720_000_900,
            nonce: [
                0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
                0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c,
                0x1d, 0x1e, 0x1f, 0x20,
            ],
        };
        let digest = base_usdc_transfer_authorization_digest(
            &[
                0x98, 0x58, 0xef, 0xfd, 0x23, 0x2b, 0x40, 0x33, 0xe4, 0x7d, 0x90, 0x00, 0x3d, 0x41,
                0xec, 0x34, 0xec, 0xae, 0xda, 0x94,
            ],
            &authorization,
        );
        assert_eq!(
            hex(&digest),
            "2de063d1a46261e36bdb027ad6d4637130acb9ecde2885a8c6ebcae8f6f88550"
        );

        let signed = vault
            .sign_base_usdc_transfer_authorization(0, &authorization)
            .expect("fixture authorization should sign");
        assert_eq!(
            hex(signed.as_bytes()),
            "a7ed3a3c2fff5c19269b5d60d87acee1232880f8ee1fd05a6cf9f0aead55fd4551718dbb56d868bf2be901657ffd1954b882fd97b0e602a7ac4ca73aafd1ba811b"
        );
    }

    #[test]
    fn base_usdc_authorization_rejects_unsafe_bounds() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");
        let invalid = BaseUsdcTransferAuthorization {
            to: [0x11; 20],
            value: decimal_u256(1),
            valid_after: 100,
            valid_before: 1_001,
            nonce: [0x22; 32],
        };
        assert!(matches!(
            vault.sign_base_usdc_transfer_authorization(0, &invalid),
            Err(VaultError::InvalidEvmAuthorization)
        ));
    }

    fn decimal_u256(value: u64) -> [u8; 32] {
        let mut output = [0_u8; 32];
        output[24..].copy_from_slice(&value.to_be_bytes());
        output
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().fold(String::new(), |mut output, byte| {
            use std::fmt::Write;
            write!(output, "{byte:02x}").expect("writing to a String cannot fail");
            output
        })
    }
}

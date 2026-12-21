use ed25519_dalek::{Signer, SigningKey};
use ed25519_dalek_bip32::ExtendedSigningKey;
use solana_address::Address;
use solana_derivation_path::DerivationPath;
use solana_signature::Signature;
use zeroize::Zeroize;

use crate::{MAX_ACCOUNT_INDEX, VaultError};

/// Public metadata for a deterministically derived Solana account.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SolanaAccount {
    pub address: String,
    pub derivation_path: String,
}

/// Ed25519 signature over exact Solana message bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SolanaMessageSignature([u8; 64]);

impl SolanaMessageSignature {
    /// Returns the 64-byte Ed25519 signature.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 64] {
        &self.0
    }
}

pub(crate) fn account(seed: &[u8], index: u32) -> Result<SolanaAccount, VaultError> {
    let (signer, derivation_path) = derive_signer(seed, index)?;
    Ok(SolanaAccount {
        address: Address::from(signer.verifying_key().to_bytes()).to_string(),
        derivation_path,
    })
}

pub(crate) fn sign_message(
    seed: &[u8],
    index: u32,
    message: &[u8],
) -> Result<SolanaMessageSignature, VaultError> {
    let (signer, _) = derive_signer(seed, index)?;
    let signature = Signature::from(signer.sign(message).to_bytes());
    Ok(SolanaMessageSignature(*signature.as_array()))
}

fn derive_signer(seed: &[u8], index: u32) -> Result<(SigningKey, String), VaultError> {
    if index > MAX_ACCOUNT_INDEX {
        return Err(VaultError::InvalidAccountIndex(index));
    }
    let path = DerivationPath::new_bip44(Some(index), Some(0));
    let mut signer = ExtendedSigningKey::from_seed(seed)
        .and_then(|root| root.derive(&path))
        .map_err(|_| VaultError::SolanaDerivation)?;
    signer.chain_code.zeroize();
    Ok((signer.signing_key, format!("m/44'/501'/{index}'/0'")))
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signature as DalekSignature, VerifyingKey};
    use solana_address::Address;
    use solana_signature::Signature;

    use crate::RecoverySeedVault;

    const FIXTURE_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn derives_the_published_first_account_fixture() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");
        let account = vault
            .solana_account(0)
            .expect("fixture account should derive");

        assert_eq!(account.derivation_path, "m/44'/501'/0'/0'");
        assert_eq!(
            account.address,
            "HAgk14JpMQLgt6rVgv7cBQFJWFto5Dqxi472uT3DKpqk"
        );
    }

    #[test]
    fn message_signature_verifies_against_the_derived_address() {
        let vault = RecoverySeedVault::from_mnemonic(FIXTURE_MNEMONIC, "")
            .expect("fixture mnemonic should be valid");
        let account = vault
            .solana_account(0)
            .expect("fixture account should derive");
        let message = b"Zucchini Solana fixture v1";
        let signed = vault
            .sign_solana_message(0, message)
            .expect("fixture message should sign");
        let signature = Signature::from(signed.0);
        let address = account
            .address
            .parse::<Address>()
            .expect("fixture address should parse");
        let verifying_key = VerifyingKey::from_bytes(
            address
                .as_ref()
                .try_into()
                .expect("Solana addresses contain 32 bytes"),
        )
        .expect("fixture address should be a valid Ed25519 point");
        let dalek_signature = DalekSignature::from_bytes(signed.as_bytes());

        assert!(
            verifying_key
                .verify_strict(message, &dalek_signature)
                .is_ok()
        );
        assert_eq!(
            signature.to_string(),
            "4u2XHBfvnRFTgvouhmHuKn3Y6i4VSZQhyFW5PtXEuBmCtf6WsiQNfV1qHpdmtsfs9j6GPu2yRJPLC5KHUWZ6UWp9"
        );
    }
}

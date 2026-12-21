# Offline NEAR Intents test fixtures

These three files contain fabricated orders. Their clock starts at Unix time `1700000000` in November 2023. The account identities come from the public compatibility vectors included in this tree. Never send funds to these examples or use test recovery words for a wallet.

| File | What the tests verify |
| --- | --- |
| `app/src/androidTest/assets/near-signed-funding.json` | Android checks a funding order against the asset catalog, reviewed request and signed quote. Substituting the deposit target or recipient, or appending whitespace to the signed bytes, must fail. The deposit target is a deliberately nonpayable `.invalid` name. |
| `native/shared/vendor/zucchini-wallet-vault/tests/fixtures/confidential-intents-transfer-v1.json` | Rust checks the private ledger, exact order and quote hashes, versioned nonce, signer identity, asset routing and approval cutoff. The missing origin field exercises legacy ZEC compatibility. |
| `native/shared/tests/fixtures/near-intents-provider-transfer-v1.json` | The native v1 signer must reproduce a synthetic ERC-191 envelope byte for byte, including the payload hash, intent hash and recoverable signature. |

## How the vectors were made

The two quote examples use the first public identity in `near-intents-identity-v2.json`, fresh example IDs and fixed values. The approval cutoff is 600 seconds after the fixture clock. The quote deadline is 259,800 seconds after it. Each quote is compact UTF-8 JSON with keys sorted in ascending order. Node's crypto library signed the ASCII Base58 encoding of its SHA-256 digest with the deterministic Ed25519 test identity defined by `test_manager()` in `confidential_intents_tests.rs`. The Android instrumentation test holds only the corresponding public verification key.

The public transfer uses the mnemonic and derivation path in `near-intents-versioned-transfer-v1.json`. Its deadline includes 123 milliseconds. The versioned nonce embeds the same deadline in nanoseconds. Both transfer vectors use deterministic nonce suffixes and dummy receiver IDs. The ERC-191 reference implementation used ethers 6.17.0 offline. It first reproduced the hashes and signatures for the existing versioned v1 vectors. The expected signature in `signedData` contains the recovery parity byte. No provider response, live order or wallet credential is needed to run the tests.

## Trust boundary

The production Kotlin and Rust entry points always select the pinned provider public key. Both tests require the production entry point to reject the synthetic quote. Positive checks and tampering tests use the same verification logic with the test identity. This prevents a negative test from passing merely because its unchanged example already failed signature verification.

Rust tests call the existing module-private verifier. Android instrumentation uses reflection to invoke a private helper in the debug build. It never rewrites the application's key. Renaming that helper requires updating the test. Neither the gateway response nor a build setting selects the key.

Both suites check the same SHA-256 fingerprint of the decoded production public key to catch accidental changes. A deliberate rotation requires reviewing the new key and both expected fingerprints.

These tests establish offline compatibility and rejection behavior. They cannot establish whether a live provider currently signs with the pinned key. Confirm provider key rotations independently before a release.

## Run the checks

Use the development prerequisites in the repository README. Run instrumentation on an empty, disposable emulator.

```sh
(cd native && cargo test --locked -p zucchini-wallet-vault --lib confidential_intents)
(cd native && cargo test --locked -p zucchini-native --lib intents_native_synthetic_provider_payload)
(cd native && cargo test --locked -p zucchini-native --lib private_execution_is_bound_to_the_build_gateway)
./gradlew :app:connectedDebugAndroidTest -Pandroid.testInstrumentationRunnerArguments.class=xyz.zucchinifi.wallet.GatewayNearChecksTest
```

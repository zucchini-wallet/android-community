# Android release provenance

## Zucchini Wallet 0.2.2 (8)

The source for this F-Droid submission builds the full Android client with the same release package, launcher identity, production gateway, asset catalog, OAuth callback and mainnet default as Zucchini Wallet 0.2.1 (7) on Google Play. Both versions support switching networks and connecting directly to a configurable Zcash lightwalletd server. The optional services are described in [architecture](architecture.md).

Version 0.2.2 has a newer version code, dependency updates, extra tests, build path privacy checks, offline license notices and [different third-party token tiles](artwork.md). The Play binary is independently signed. We do not claim byte-for-byte reproduction of an earlier Play download. The [F-Droid submission](https://gitlab.com/fdroid/fdroiddata/-/merge_requests/63380) requests F-Droid signing. Switching between builds with different signing certificates requires care. Read [wallet safety](../README.md#distribution-and-wallet-safety) first.

The public release builds with the checked-in files and public dependencies. The Gradle build checks the bundled asset catalog against the reviewed digest. The debug package still uses an isolated application ID, testnet default and no production gateway access.

## Historical Wallet Dev 0.2.1

The original public tag was a development edition derived from Play 0.2.1. It used a different app ID, a testnet default, neutral branding and no gateway. Its [historical build notes](https://github.com/zucchini-wallet/android-community/blob/v0.2.1/docs/source-provenance.md) apply to that tag only. Its data is isolated from Zucchini Wallet.

## Changes retained from the initial source preparation

- **Build privacy.** The Android build remaps local Rust source paths and checks both generated wallet libraries for local build directories. Leave global Rust flags unset. Keep compiler logs private. Inspect all archive entries before distributing a binary.
- **Wallet tests.** The empty mainnet and testnet legacy snapshots were recaptured with the original pre-NU7 engine and original lockfile. The synthetic X binding uses 19 zero digits. Each capture has a distinct test-only nonce. Network, account, birthday, generation, addresses and remaining expected metadata are preserved. The funded testnet snapshot and pending transaction are unchanged. Do not recapture migration tests with a newer wallet.
- **Settlement examples.** The two Buy examples use a historical 600-second window starting at Unix time 1700000000. Independent ethers 6.15.0 code using the public test identity regenerated commitments and signatures offline. The NEAR examples are [synthetic](synthetic-fixtures.md). The Android production verifier passes the existing manager pin to a private helper. Tests exercise a fixture key separately and explicitly require the production entry point to reject it.
- **Dependencies.** The Cargo manifests and lockfile include maintenance updates to ctutils, form_urlencoded, inout, pin-project-lite, rustls, serde, serde_core, serde_derive, serde_json, tokio and url. Verify locked versions and review upstream advisories before deploying any build. Test changes to storage or signing libraries against the original migration fixtures. CI pins actions and checks source disclosures.

All sample recovery words and test secrets are public. Never use them for funds, staging accounts or production deployments. Run the [checks](../README.md#run-checks) before distributing changes.

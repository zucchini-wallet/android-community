# Android client boundaries

The application has three layers. Compose displays requests and confirmations, the Kotlin controller owns sessions and service calls, and the native wallet builds and signs Zcash operations. The client contains no server implementation, cloud API credentials or Play signing material.

## Wallet and recovery

- `MainActivity`, `WalletRuntime` and `WalletStore` handle onboarding, screen lock, authenticated Android Keystore storage, inactivity and teardown. A device credential or eligible biometric unlocks the local store. The device credential is not a substitute for recovery words. Device transfers and cloud backups are excluded.
- A saved network selection wins on reopen. New community wallets default to testnet. Mainnet and testnet have separate birthday heights and wallet state. Android application IDs have separate sandboxes. Installing a community app does not import official data.
- Recovery material, incoming viewing keys, contacts, access tokens, signatures and wallet exports stay out of logs, analytics and CI. Encrypted backups use the shared wallet format. The user chooses file destinations. Local contacts use a Keystore-backed key.

## Money movement

The JNI bridge builds `zucchini-android` with the shared Rust wallet and pinned Zakura components. See the [engine inventory](../native/shared/README.md). Proposals are network-specific. Review the destination, receiver type, amount and fee before accepting. Check transaction history before retrying an interrupted submission. NU8 verification covers both network schedules, legacy wallet reads, fees and Sapling deposit restrictions. Bonsai receivers remain transparent. Shielding moves spendable funds to the shielded balance.

RPCs can observe network metadata and requests. Looking up a transparent address reveals it to the endpoint. A fresh wallet does not require paid gateway services to perform ordinary Zcash wallet functions. Initial sync and sending require connectivity.

## External services

`GatewayClient` uses an installation key for the gateway session. The released app calls the production API. Public community builds reject requests before getting credentials, use an inert staging origin and are excluded from the official X redirect. Private service access and price feeds are optional to building and testing the client. A build identifier is public metadata. The server must independently enforce authentication, pricing, sponsorship and limits.

- **Swap** checks the source, destination, refund route, expiry and costs in the quote before approval. Follow provider settlement through the swap history.
- **Buy** separates marketplace payment, reservation evidence, sponsored Base settlement and conversion. Verify a saved reservation before another attempt. Only available payment rails can be used.
- **NEAR** derives the account locally and keeps separate authorization journals. Payment deadlines can outlive the UI. Recover the original operation before approving another. The community catalog contains one ZEC test identity. Missing or mismatched assets fail verification.
- **X** validates callback scheme, authority, path, state, expiry and result before completing the request. Test merchant links are debug-only. A valid website request still requires wallet review.

## Release inputs

By default both build types have separate community application IDs. Only the release variant with the explicit Gradle property `walletProductionCatalog` pointing to an external approved catalog uses the production identity and OAuth scheme. The catalog is checked against a fixed SHA-256 during resource generation. A changed feed cannot become a trusted catalog by passing a path to the task. The official artwork and store signing process are maintained separately. Never configure production inputs on pull-request jobs.

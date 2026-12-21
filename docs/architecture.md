# Android client boundaries

The application has three layers. Compose displays requests and confirmations, the Kotlin controller owns sessions and service calls, and the native wallet builds and signs Zcash operations. The client contains no server implementation, cloud API credentials or Play signing material.

## Wallet and recovery

- `MainActivity`, `WalletRuntime` and `WalletStore` handle onboarding, screen lock, authenticated Android Keystore storage, inactivity and teardown. A device credential or eligible biometric unlocks the local store. The device credential is not a substitute for recovery words. Device transfers and cloud backups are excluded.
- A saved network selection wins on reopen. New release wallets start on mainnet. Debug wallets start on testnet. Mainnet and testnet have separate birthday heights and wallet state. The debug package stores data separately. The two stores use the same release ID. Android checks the signing lineage before installing an update.
- Recovery material, incoming viewing keys, contacts, access tokens, signatures and wallet exports stay out of logs, analytics and CI. Encrypted backups use the shared wallet format. The user chooses file destinations. Local contacts use a Keystore-backed key.

## Money movement

The JNI bridge builds `zucchini-android` with the shared Rust wallet and pinned Zakura components. See the [engine inventory](../native/shared/README.md). Proposals are network-specific. Review the destination, receiver type, amount and fee before accepting. Check transaction history before retrying an interrupted submission. NU8 verification covers both network schedules, legacy wallet reads, fees and Sapling deposit restrictions. Bonsai receivers remain transparent. Shielding moves spendable funds to the shielded balance.

RPCs can observe network metadata and requests. Looking up a transparent address reveals it to the endpoint. A fresh wallet does not require paid gateway services to perform ordinary Zcash wallet functions. Initial sync and sending require connectivity.

## External services

`GatewayClient` uses an installation key for the gateway session. Release builds use `https://api.zucchinifi.xyz/v1/` and the Android X callback `zucchini://oauth/x`. The gateway issues a short-lived session after verifying a challenge signed with a local installation key. Debug builds reject gateway operations before authentication. Buy, Swap, X, Zcash name resolution and the NEAR wallet rely on network services. Core Zcash transfers can use a separate lightwalletd server. A build identifier is public metadata. The server must independently enforce authentication, pricing, sponsorship and limits.

- **Swap** checks the source, destination, refund route, expiry and costs in the quote before approval. Follow provider settlement through the swap history.
- **Buy** separates marketplace payment, reservation evidence, sponsored Base settlement and conversion. Verify a saved reservation before another attempt. The current Android UI opens the Peer marketplace for new purchases. It supports tracking, cancellation and recovery of eligible existing orders. In-app creation of new Peer reservations remains unavailable.
- **NEAR** derives the account locally and keeps separate authorization journals. Payment deadlines can outlive the UI. Recover the original operation before approving another. The bundled catalog pins 183 asset identities for validation and offline history. The current provider can offer a smaller subset. Missing or mismatched assets fail verification.
- **X** validates callback scheme, authority, path, state, expiry and result before completing the request. Test merchant links are debug-only. A valid website request still requires wallet review.

## Release inputs

Build the release with the default Gradle configuration. The client includes the reviewed asset list, launcher artwork, production API address and OAuth redirect. Gradle verifies the bundled catalog checksum before building. Update it only with a reviewed change to the asset policy. The catalog is a client allowlist of public protocol identifiers, symbols, decimals, chains and token contract addresses. It contains no live prices, account data or authentication credentials.

Never include app signing keys, hosting credentials or private provider tokens in the client or repository. The service implementation runs separately. Independent builds may use their own signing identity. See [branding](../BRANDING.md) for redistribution.

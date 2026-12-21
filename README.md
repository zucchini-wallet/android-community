# Zucchini Wallet for Android

Kotlin, Jetpack Compose and Rust source for a self-custody Zcash wallet. This community edition is based on Android 0.2.1. It uses the neutral **Wallet Dev** launcher and its own Android sandbox. See [how this edition differs](docs/source-provenance.md) and [how the wallet works](docs/architecture.md).

For everyday use, install the [official Google Play app](https://play.google.com/store/apps/details?id=xyz.zucchinifi.wallet) published by CrabFish Labs LLC. This source distribution contains no Play signing key. Never enter a real recovery phrase into a development build. Every mnemonic, key, address or backup in the tests is public.

## Build Wallet Dev

Leave `RUSTFLAGS` and `CARGO_ENCODED_RUSTFLAGS` unset so the pinned Android and path settings apply. Use JDK 17, Android SDK platform 37.0, build tools 36.0.0, NDK 30.0.16248370, Python 3, Rust via rustup and the checked-in Gradle wrapper. The Rust toolchain file pins Rust 1.99.1 and both Android targets. Use Android 9 or newer with a screen lock and a 64-bit ARM or x86 device. On Windows use a supported Linux environment for the Bash-based native build.

From the repository root, after installing the Android SDK and accepting the applicable terms locally, run

```sh
sdkmanager "platforms;android-37.0" "build-tools;36.0.0" "ndk;30.0.16248370"
(cd native && rustup show active-toolchain && cargo install --locked --version 4.1.2 cargo-ndk)
./gradlew :app:assembleDebug :app:assembleDebugAndroidTest
./gradlew :app:bundleRelease
```

The debug APK is in `app/build/outputs/apk/debug/`. The unsigned community bundle is in `app/build/outputs/bundle/release/`. Dependencies resolve from public repositories. The first build downloads toolchains and packages. No cloud account, release key, provider token, Play access or wallet is required.

Use a fresh emulator with a disposable screen lock. Select its serial explicitly in `ANDROID_SERIAL`. Install only on that emulator.

```sh
adb -s "${ANDROID_SERIAL:?select a disposable emulator}" install app/build/outputs/apk/debug/app-debug.apk
adb -s "$ANDROID_SERIAL" shell am start -n xyz.zucchinifi.wallet.community.debug/xyz.zucchinifi.wallet.MainActivity
```

New community wallets start on testnet. A user can select mainnet. Always check the network, destination, amount and fee before approval. Blockchain RPCs are external services even in community builds. Never fund a sample identity.

## What runs locally

- Create or restore a disposable wallet, inspect addresses, scan Zcash, review transactions and fees, shield transparent funds, and check history. Settings include local contacts, language, lock, recovery and offline license notices.
- The wallet engine and UI include Swap, Buy, X and NEAR payment logic. Community packages decline gateway operations before authentication. Community tests use synthetic examples and a minimal ZEC asset policy. A local build cannot authorize a purchase, social login or payment through the official gateway.
- Debug builds include testnet merchant verification exercises. Keep live probes opt-in. Some use public networks or write wallet test data. See the [testing notes](CONTRIBUTING.md).

## Run checks

```sh
python3 scripts/check-source.py
python3 native/shared/scripts/verify-upgrade-fixtures.py
python3 native/shared/scripts/verify-nu7-vendor.py
python3 native/shared/scripts/verify-nu8-protocol.py
./gradlew :app:testDebugUnitTest :app:lintDebug
(cd native && cargo test --workspace --locked --lib --tests)
(cd native && cargo test --workspace --locked --lib --tests --features near-intents-testing-pilot)
```

The source check requires Git, a clean full clone and Gitleaks 8.30.1 on PATH. After the caches are populated, add `--offline` to Cargo and Gradle and export `CARGO_NET_OFFLINE=true` for the JNI build. Live tests are excluded from routine checks.

## License and reporting

First-party Android work and in-house language resources use [Apache 2.0](LICENSE). Existing shared Rust crates retain their declared license choices. See [NOTICE](NOTICE), [third-party notices](app/src/main/assets/licenses/THIRD_PARTY_NOTICES.txt), [branding](BRANDING.md), [contributing](CONTRIBUTING.md) and [private security reporting](SECURITY.md).

# Zucchini Wallet for Android

Zucchini Wallet is a self-custody Zcash wallet for Android. This repository builds the full Android client with Kotlin, Jetpack Compose and Rust. The release starts new wallets on mainnet. Testnet is available in Settings → Network. Your saved network takes precedence.

Send and receive shielded ZEC, shield public funds, manage contacts and choose your own lightwalletd server. Swap, the NEAR wallet, Buy, X and Zcash name tipping use additional online services. [Service details](docs/architecture.md) explain what those services handle and which features depend on providers.

## Distribution and wallet safety

The [Google Play app](https://play.google.com/store/apps/details?id=xyz.zucchinifi.wallet) and the [F-Droid submission](https://gitlab.com/fdroid/fdroiddata/-/merge_requests/63380) use the same Android application ID, `xyz.zucchinifi.wallet`. The F-Droid submission requests F-Droid signing. Check the official catalog for availability.

**Keep updating from the same store.** Android rejects updates signed with an unrelated key. Two builds with this ID cannot coexist in one Android profile. Uninstalling erases local data. Before changing distribution, verify your backup offline, preserve your wallet birthday and any local records you need, and resolve pending payments. A recovery phrase alone does not restore local contacts or pending order records. Never enter a real recovery phrase into a debug build or a third-party fork.

[Source and version differences](docs/source-provenance.md) · [Build recipe](fdroiddata/) · [Reporting security issues](SECURITY.md)

## Build Zucchini Wallet

Leave `RUSTFLAGS` and `CARGO_ENCODED_RUSTFLAGS` unset so the pinned Android and path settings apply. Use JDK 17, Android SDK platform 37.0, build tools 36.0.0, NDK 30.0.16248370, Python 3, Rust via rustup and the checked-in Gradle wrapper. The Rust toolchain file pins Rust 1.99.1 and both Android targets. Use Android 9 or newer with a screen lock and a 64-bit ARM or x86 device. On Windows use a supported Linux environment for the Bash-based native build.

From the repository root, after installing the Android SDK and accepting the applicable terms locally, run

```sh
sdkmanager "platforms;android-37.0" "build-tools;36.0.0" "ndk;30.0.16248370"
(cd native && rustup show active-toolchain && cargo install --locked --version 4.1.2 cargo-ndk)
./gradlew :app:assembleDebug :app:assembleDebugAndroidTest
./gradlew :app:assembleRelease :app:bundleRelease
```

The debug APK is in `app/build/outputs/apk/debug/`. The unsigned release APK is in `app/build/outputs/apk/release/` and the unsigned bundle is in `app/build/outputs/bundle/release/`. Dependencies resolve from public repositories. The first build downloads toolchains and packages. No cloud account, release key, provider token, Play access or wallet is required.

Use a fresh emulator with a disposable screen lock. Select its serial explicitly in `ANDROID_SERIAL`. Install only on that emulator.

```sh
adb -s "${ANDROID_SERIAL:?select a disposable emulator}" install app/build/outputs/apk/debug/app-debug.apk
adb -s "$ANDROID_SERIAL" shell am start -n xyz.zucchinifi.wallet.community.debug/xyz.zucchinifi.wallet.MainActivity
```

The debug variant is labeled Zucchini (Debug), uses its own package and callback, starts on testnet and blocks official gateway access. Use disposable wallets and test coins only. All keys and backup data in the test fixtures are public. See [testing notes](CONTRIBUTING.md).

Release builds use the production gateway and bundled asset policy directly. No private configuration file is required. Verify the network, fee, amount and recipient before confirming any transaction.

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

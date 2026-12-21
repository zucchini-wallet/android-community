# Packaging Wallet Dev for F-Droid

This is a proposed recipe for the community edition of Zucchini Wallet. It uses a separate Android application ID and starts on Zcash testnet. Use disposable test wallets only. The [differences from Google Play](../docs/source-provenance.md) also apply to this build.

## Source and listing

The [recipe](recipe.yml) points to the full commit of [v0.2.1](https://github.com/zucchini-wallet/android-community/tree/v0.2.1) (version code 7). The [listing, icon and changelog](https://github.com/zucchini-wallet/android-community/tree/v0.2.1/fastlane/metadata/android/en-US) are included in that tag. The recipe itself is maintained separately from the tagged application.

## Test the recipe

Copy `recipe.yml` into a clean [fdroiddata](https://gitlab.com/fdroid/fdroiddata) checkout as `metadata/xyz.zucchinifi.wallet.community.yml`. Follow the [F-Droid build environment instructions](https://f-droid.org/en/docs/Submitting_to_F-Droid_Quick_Start_Guide/). Run the following commands in that checkout.

```sh
id=xyz.zucchinifi.wallet.community
fdroid readmeta
fdroid lint "$id"
fdroid checkupdates --allow-dirty "$id"
fdroid scanner --exit-code "$id:7"
fdroid build --test --stop "$id:7"
```

- The [build requirements](../README.md#build-wallet-dev) apply to local builds. Local testing skips the recipe’s privileged Debian setup. Install rustup, a C toolchain and the specified NDK beforehand.
- Keep `walletProductionCatalog`, `RUSTFLAGS` and `CARGO_ENCODED_RUSTFLAGS` unset. Gradle builds the native engine from source for arm64-v8a and x86_64 with the locked dependencies. The expected output is an unsigned APK with package ID `xyz.zucchinifi.wallet.community`. No upstream APK, production service credentials or signing key are required.
- The proposed NonFreeNet disclosure covers the X prompt in Discover. Gateway actions such as X, Buy, Swap and NEAR are disabled in this edition. Users can configure an HTTPS lightwalletd server for Zcash. The server can see any transparent addresses they query.

## Packaging status

The recipe is available for review. Its presence here does not indicate inclusion in the official F-Droid repository. Please check [existing requests](https://gitlab.com/fdroid/rfp/-/issues?search=xyz.zucchinifi.wallet.community) and [merge requests](https://gitlab.com/fdroid/fdroiddata/-/merge_requests?search=xyz.zucchinifi.wallet.community) before filing.

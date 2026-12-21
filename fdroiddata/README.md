# Packaging Zucchini Wallet for F-Droid

The [submission](https://gitlab.com/fdroid/fdroiddata/-/merge_requests/63380) uses the production Android app ID `xyz.zucchinifi.wallet`. Only the debug app has the `.community.debug` suffix. The official distribution uses the same branding as Play and starts new wallets on mainnet. See [branding](../BRANDING.md), [source notes](../docs/source-provenance.md) and [switching stores](../README.md#distribution-and-wallet-safety).

## Test the recipe

Copy the [current recipe](https://github.com/zucchini-wallet/android-community/blob/main/fdroiddata/recipe.yml) to `metadata/xyz.zucchinifi.wallet.yml` in a clean [fdroiddata](https://gitlab.com/fdroid/fdroiddata) checkout. The recipe follows the source tag so it can pin the full commit. Follow the [F-Droid build instructions](https://f-droid.org/en/docs/Submitting_to_F-Droid_Quick_Start_Guide/) and run the following commands.

```sh
id=xyz.zucchinifi.wallet
fdroid readmeta
fdroid lint "$id"
fdroid checkupdates --allow-dirty "$id"
fdroid scanner --exit-code "$id:8"
fdroid build --test --stop "$id:8"
```

The [build requirements](../README.md#build-zucchini-wallet) apply to local builds. Outside the F-Droid build server install the Rust toolchain, native compiler and NDK beforehand. Build the default release without private inputs. Gradle compiles both native libraries from source. No upstream APK, Play credentials, API token or signing key is required.

The recipe discloses the optional external services and the separate redistribution terms for official artwork. A custom HTTPS lightwalletd server can handle ordinary Zcash payments. Transparent address queries disclose the address to that server.

Check the official F-Droid catalog for availability. Pipeline artifacts are unsigned build outputs.

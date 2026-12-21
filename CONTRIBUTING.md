# Contributing to the Android client

Start with the [debug build](README.md#build-zucchini-wallet) on an isolated emulator. Use the isolated debug package, testnet and throwaway identities. Keep key material, exports, real addresses, signed messages, production responses, screenshots, provider logs and local configuration outside Git. Use [private reporting](SECURITY.md) for sensitive issues.

1. Open a small change describing its effect on users, affected networks and compatibility with existing wallets. Use synthetic tests and explain any fixture changes. Retain upstream license notices.
2. Review your staged diff locally, including generated files, binary resources and Git author information. Use a public or GitHub-provided no-reply author address. Run the [source and build checks](README.md#run-checks) on a private local commit before pushing. Never publish an original private history or raw scanner output.
3. Changes to signing, transaction review, recovery, contacts, storage, RPC selection, authorization or CI need independent maintainer review. Describe rollback and migration risks without including real wallet data. Verify both Android ABIs and both Rust feature sets.
4. Keep Gradle checksums and Cargo.lock in sync. Review each new artifact against upstream. Bootstrap verification metadata only in a separate trusted environment, compare independent checksums and review the diff before accepting it. Review all action SHA updates.

## Emulator testing

Create a fresh locked emulator with no personal accounts. Authenticate with its disposable credential when needed. Restrict every adb command to this serial. Confirm you selected the debug app and its test APK. After following the README, run

```sh
adb -s "${ANDROID_SERIAL:?select a disposable emulator}" install app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
adb -s "$ANDROID_SERIAL" shell am instrument -w -e notAnnotation xyz.zucchinifi.wallet.LiveGatewayTest \
  xyz.zucchinifi.wallet.community.debug.test/androidx.test.runner.AndroidJUnitRunner
```

For an upgrade check, invoke the runner with `-e class xyz.zucchinifi.wallet.Nu8UpgradeTest -e upgradePhase create` on the earlier test package. Update both APKs in place with `install -r` and repeat with `-e upgradePhase reopen`. Keep the test package ID and local debug signing identity unchanged. Never use an installed personal wallet for this exercise. Live probes remain separate and require their own review. The NU8 probe omits test addresses, balances and transaction IDs by default. Only enable `-e privateProbeOutput true` in an isolated local session without shared logs. Keep all device output private.

## Licensing and conduct

Submit original Android work under Apache-2.0. Follow the existing licenses of files you modify, including dual-licensed shared libraries. Document asset origins, permissions and required notices. Respect [brand use](BRANDING.md) and the [code of conduct](CODE_OF_CONDUCT.md).

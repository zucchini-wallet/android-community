# Android artwork

## Zucchini artwork

The official F-Droid edition uses the golden mascot and forest green background (`#111A14`) from Zucchini Wallet for Android 0.2.1. The [branding policy](../BRANDING.md) covers redistribution of the mascot, its monochrome silhouette, the launcher icons and the store icon.

The paths below are relative to [`app/src/main/res/`](../app/src/main/res/).

| Resource | Where it appears |
| --- | --- |
| `values/strings.xml` | The launcher and wallet header use the label **Zucchini** in every language. |
| `drawable-nodpi/zucchini_logo.png` | The wallet screens and adaptive launcher use the transparent 512 px mascot. |
| `drawable/ic_launcher_foreground.xml`, `values/icon_colors.xml`, `mipmap-anydpi-v26/ic_launcher.xml` | The adaptive icon centers the mascot on the green background. |
| `drawable-nodpi/zucchini_logo_mono.png`, `mipmap-anydpi-v33/ic_launcher.xml` | Android 13 and later can use the silhouette for themed icons. |
| `mipmap-*/ic_launcher.png` | The mdpi through xxxhdpi folders contain 48, 72, 96, 144 and 192 px launcher icons. |

The [512 px store icon](../fastlane/metadata/android/en-US/images/icon.png) matches the Google Play listing for **Zucchini Wallet**.

## Asset initials

The F-Droid edition uses original letter tiles under Apache-2.0 in place of six third-party logos. The tiles use Android vector paths and need no font or network access. Asset IDs, network names and payment checks are independent of the artwork.

| Asset | Tile | Drawable |
| --- | --- | --- |
| Bitcoin | B | `btc_token` |
| Ethereum | E | `eth_token` |
| Solana | S | `sol_token` |
| USDC | U | `usdc_token` |
| Zcash | Z | `zcash_token` |
| NEAR | N | `near_token` |

## Interface icons

The `drawable/ph_*.xml` files adapt Phosphor icons to Android vector drawables. They retain the original paths and use Android sizing and fill attributes. See the [Phosphor MIT notice](../app/src/main/assets/licenses/phosphor-icons.txt).

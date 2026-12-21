# Artwork in Wallet Dev

This source build uses an independent launcher identity so testers can distinguish it from the store app. Its artwork is drawn directly in Android XML and uses the project's Apache-2.0 license. The resource names remain compatible with existing Compose screens.

## Launcher and in-app mark

The launcher label is **Wallet Dev** in every locale. A pair of offset cards and code chevrons replaces the mascot. The resource names `zucchini_logo` and `zucchini_logo_mono` are retained for code compatibility.

- `app/src/main/res/drawable/` contains the color mark, monochrome silhouette and foreground inset.
- `mipmap-anydpi/ic_launcher.xml` replaces the five density-specific PNGs with one scalable fallback.
- `mipmap-anydpi-v26/` defines the adaptive layers. The v33 variant adds a monochrome layer for themed icons.
- `values/icon_colors.xml` supplies the launcher background. `values/strings.xml` defines the single non-translatable app label.

## Asset initials

Six drawable resources use custom letter paths on rounded tiles. They require no font, downloaded artwork or third-party logo files.

| Asset | Tile | Resource |
| --- | --- | --- |
| Bitcoin | B | `btc_token` |
| Ethereum | E | `eth_token` |
| Solana | S | `sol_token` |
| USDC | U | `usdc_token` |
| Zcash | Z | `zcash_token` |
| NEAR | N | `near_token` |

The initials are visual aids. The wallet continues to identify assets by their existing network and asset data. The artwork change leaves payment rules, wallet storage and protocol identifiers unchanged. The existing Phosphor interface icons retain their own MIT notice in `app/src/main/assets/licenses/phosphor-icons.txt`.

# Shared wallet engine

Android uses the same Zakura wallet libraries and NU8
activation heights as the Apple clients. Android keeps its own Rust sources and its
existing Buy recovery operations. The Cargo workspace and lockfile are one
directory up. Native compatibility fixtures are in `tests/fixtures`.

## Android private NEAR wallet

Android 0.2.1 uses the dedicated v2 identity for private payments and shielded
Zcash deposits on Mainnet. The default build signs only orders saved for
`https://api.zucchinifi.xyz/v1/`. The `near-intents-testing-pilot` feature
uses a reserved offline origin for local tests. The community app blocks
hosted gateway requests before authentication. Both builds retain public wallet history
for recovery and block new public Intents signatures. A deposit can be
broadcast only after the selected gateway registers the exact saved transaction
ID. The engine checks that registration again on every retry.

Android's vendored vault gives the empty login proof a 180-second lifetime.
This leaves room for clock differences within the gateway's 300-second limit.
The payment review, authorization and broadcast deadlines are unchanged.

## Default wallet servers

- Testnet tries `testnet.lwd.zfnd.org:443` first and `testnet.lwd.methyl.cc:9067` second.
- Mainnet starts with `na.zec.rocks:443` and can use `lwd.zfnd.org:443` and `eu.zec.rocks:443`.
- A custom endpoint stays pinned. Automatic failover is limited to failed reads
  before local database changes. Never automatically rebroadcast a signed transfer.

A live testnet server must identify the expected network and consensus branch.
Its compact blocks and tree states at 4,726,000 and 4,727,361 must match the
two public testnet checkpoints.

## NU8 activation

[ZIP 280](https://zips.z.cash/zip-0280) specifies mainnet block 3,685,000
and testnet block 4,726,000 for branch `0x42E13092`. The engine revalidates
the next block's branch and expiry before signing and sending. It also checks
the [Sapling withdrawal rules](https://zips.z.cash/zip-0219) at the target height.
Once mainnet sync reaches NU8, a pre-NU8 tip is rejected before rollback or
broadcast. A real reorganization below activation will pause the wallet until
the chain reaches NU8 again.

The local `vendor/nu8/zakura-protocol` patch uses unmodified sources from
[Zakura Common e3aef33](https://github.com/zakura-core/common/commit/e3aef333abf450e4b16c1097734f5b36d2dc8e28)
with workspace metadata expanded for the standalone Cargo manifest. Other
dependencies keep their existing revisions. The build checks the exact source
inventory and verifies that Cargo resolves a single protocol crate. This upgrade
keeps existing addresses, transaction formats and wallet storage intact.

## Source inventory

The SHA-256 of the packaged `src` and `vendor` files is
`71ce763bea0c62ffe7dcf71c3f48f2174173041ab76f13ea428d1d1615bd62d9`.

To reproduce the digest, sort the full UTF-8 file paths relative to
`native/shared/` in byte order, including each `src/` or `vendor/` prefix.
For each file, append the path, a NUL byte and the raw SHA-256 of its contents
to the SHA-256 input.

The build verifies the immutable legacy wallet upgrade fixtures.
A shared-engine upgrade should replay the native compatibility tests and the
Android device test for reopening an existing wallet.

The engine and vendored Zucchini crates use the MIT or Apache-2.0 license.
Copies are in `vendor/`. The JNI adapter is in `../src/`.

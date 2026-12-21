# NU7 compatibility

The published `zcash_protocol 0.10.6` still hides NU7 behind the coordinated
`zcash_unstable="nu7"` compiler configuration and uses a placeholder branch ID.
NU7 uses branch **0x77190ad9** from height **3,543,405** on Mainnet and
**4,465,026** on Testnet, as defined by [ZIP 259](https://zips.z.cash/zip-0259).

This directory retains the published crate, including its licenses and upstream
source metadata. There are exactly four changed lines in `src/consensus.rs`:
the canonical NU7 branch ID in both conversion directions and the activation
height on each network.

Those values come from the upstream changes:
- https://github.com/zcash/librustzcash/commit/928592188ba9b110fc9a3205d05fc3f6b3cbd61d
- https://github.com/zcash/librustzcash/commit/a0c73f6d4903f00c401be74f5b218956dd03c492

The Apple repository `.cargo/config.toml` activates the existing NU7 paths in the coordinated published
primitives, PCZT, backend, and storage crates. ZIP-233 is not enabled. Do not replace
this with a relaxed endpoint check or enable unrelated experimental features.
`provenance.json` records the crates.io archive checksum and original file hashes.
`python3 Native/scripts/verify-nu7-vendor.py` verifies every retained file against them,
allowing only the four stated substitutions. CI and release packaging run it.

This directory also records the same pinned Zakura client-backend rc5 sources
used by the browser hotfix, with the narrow [ZIP 218](https://zips.z.cash/zip-0218)
default transaction expiry and [ZIP 318](https://zips.z.cash/zip-0318)
canonical crossing updates. The vendor verifier checks the backend file
inventory and recorded patch digests. The upstream SQLite crate is unchanged.

We deliberately retain the existing crypto, R0 address/viewing-key encoding,
SQLite migrations, encrypted database AAD, and engine API version. The native
engine API/package remains alpha.24; the native app candidate advances to
0.1.0 (3). This avoids importing unrelated upstream R2 address
and randomness API changes into a reliability release. Replace this backport with
a coordinated published upstream release after replaying the same compatibility,
activation-boundary, signing/proving, native snapshot and Apple wrapper tests.

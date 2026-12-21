fn main() {
    // Cargo reads configuration relative to its working directory, not --manifest-path.
    // An outer-directory build must fail instead of silently dropping NU7 support.
    println!("cargo::rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");
    let consensus = std::env::var("CARGO_CFG_ZCASH_UNSTABLE").unwrap_or_default();
    assert!(
        consensus.split(',').any(|value| value == "nu7"),
        "Native wallets require the coordinated NU7 configuration. Run scripts/build-wallet-engine.sh from the Android checkout or build from native/ with its .cargo/config.toml."
    );
}

"""Authenticate the captured old-native-wallet fixture inventory; no secrets or network."""
import hashlib
import json
from pathlib import Path

root = Path(__file__).resolve().parent.parent
directory = root / "tests/fixtures/native-alpha24"
record = json.loads((directory / "provenance.json").read_text())
assert record["sourceCommit"] == "7568a6ab5390e00309288fcf29faa606944042ec"
assert record["protocolVersion"] == "0.10.5"
assert record["captureBeforeNu7"] is True
actual = {path.name for path in directory.iterdir() if path.is_file()}
assert actual == set(record["files"]) | {"provenance.json"}
for name, expected in record["files"].items():
    assert hashlib.sha256((directory / name).read_bytes()).hexdigest() == expected, name

# Public examples always use the synthetic, fixed-width X identity. The
# legacy_upgrade tests additionally compare both authenticated databases.
capture = root / "examples/capture_legacy_fixtures.rs"
if hashlib.sha256(capture.read_bytes()).hexdigest() != record["sourcePreparation"]["captureProgramSha256"]:
    raise SystemExit("Snapshot capture script differs from the recorded source")
identities = json.loads((directory / "identities.json").read_text())
for network in ("mainnet", "testnet"):
    binding = json.loads(identities[network]["metadata"]["app:x-binding-v1"])
    if binding != {"id": "0" * 19, "handle": "fixture-account"}:
        raise SystemExit(f"Expected synthetic X binding for {network}")

print("Verified immutable pre-NU7 native wallet identity, metadata and pending-transaction fixtures")

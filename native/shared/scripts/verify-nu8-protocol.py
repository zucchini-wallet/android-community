"""Check the ZIP 280 activation pin and complete protocol inventory, offline."""

import hashlib
from pathlib import Path

shared = Path(__file__).resolve().parent.parent
# Cargo.lock can authenticate Git dependencies, but not local patches. Ensure
# no transitive consumer of zakura-protocol missed our shared path override.
lock = (shared.parent / "Cargo.lock").read_text()
copies = [package for package in lock.split("[[package]]")
          if package.lstrip().startswith('name = "zakura-protocol"\n')]
if len(copies) != 1 or "source =" in copies[0] or 'version = "7.0.0-alpha.8"' not in copies[0]:
    raise SystemExit("Expected only the vendored zakura-protocol")
vendor = shared / "vendor/nu8/zakura-protocol"
digest = hashlib.sha256()
for file in sorted(path for path in vendor.rglob("*") if path.is_file()):
    digest.update(file.relative_to(vendor).as_posix().encode() + b"\0")
    digest.update(hashlib.sha256(file.read_bytes()).digest())
if digest.hexdigest() != "3f587fd3e87568a8e3e84e1ae19409dae07b85a53944003ec8748e0df2738bf4":
    raise SystemExit("Unexpected zakura-protocol source or file inventory")
print("Verified the ZIP 280 protocol crate and the single NU8 schedule across the wallet graph")

#!/usr/bin/env python3
"""Avoid local build directory disclosure through Rust source locations."""
import json
import os
from pathlib import Path
import re
import sys


def prefixes():
    home = Path.home()
    candidates = [
        (home, "/build/local"),
        (Path(os.environ.get("CARGO_HOME") or home / ".cargo"), "/build/cargo"),
        (Path(__file__).resolve().parents[1], "/build/wallet"),
    ]
    if os.environ.get("RUSTUP_HOME"):
        candidates.append((Path(os.environ["RUSTUP_HOME"]), "/build/toolchain"))
    if os.environ.get("ANDROID_NDK_HOME"):
        candidates.append((Path(os.environ["ANDROID_NDK_HOME"]), "/build/ndk"))
    # The final matching rustc prefix wins. Keep the most specific last.
    mappings = {}
    for path, target in candidates:
        for directory in (path.absolute(), path.resolve()):
            if directory.parent != directory:
                mappings[str(directory)] = target
    return sorted(mappings.items(), key=lambda pair: len(pair[0]))


def check(directory):
    for abi in ("arm64-v8a", "x86_64"):
        binary = (directory / abi / "libzucchini_android.so").read_bytes()
        if not binary.startswith(b"\x7fELF"):
            raise SystemExit("Missing Android native library.")
        if any(os.fsencode(p + "/") in binary for p, _ in prefixes()) or re.search(
                rb"/(?:Users|home)/[^/\x00]+/(?:\.cargo|\.rustup)/", binary):
            raise SystemExit("Local build path detected in " + abi + ". Do not distribute.")


if __name__ == "__main__":
    if sys.argv[1:] == ["flags"]:
        flags = ["--remap-path-prefix=" + path + "=" + target for path, target in prefixes()]
        print("""target.'cfg(target_os = "android")'.rustflags=""" + json.dumps(flags, ensure_ascii=False))
    elif len(sys.argv) == 3 and sys.argv[1] == "check":
        check(Path(sys.argv[2]))
    else:
        raise SystemExit("Use flags or check <JNI directory>.")

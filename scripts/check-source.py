#!/usr/bin/env python3
"""Scan tracked content and visible history. Never print matching bytes or authors."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

root = Path(__file__).resolve().parent.parent
os.chdir(root)
os.umask(0o077)


def run(*args):
    return subprocess.check_output(args, stderr=subprocess.DEVNULL)


def git(*args):
    return run("git", "--no-replace-objects", *args)


def require(ok, reason):
    if not ok:
        raise SystemExit(reason)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def inspect(report, source=None):
    rows = json.loads(report.read_text())
    for row in rows:
        # Git diff line numbers may differ from the worktree. Read the historical blob.
        path = row["File"]
        if source:
            file = Path(path).resolve()
            path = file.relative_to(source).as_posix()
            data = file.read_bytes()
        else:
            data = git("show", f"{row['Commit']}:{path}")
        start, end = row["StartLine"], row["EndLine"]
        signature = digest(data.splitlines()[start-1]) if start == end and start > 0 else None
        require((path, row["RuleID"], signature) in accepted,
                "Unreviewed scanner finding. Triage locally without posting the matched text.")
    print(f"{len(rows)} redacted findings matched reviewed test or public values.")


def scan(tmp, args, source=None):
    report = tmp / "redacted.json"
    report.unlink(missing_ok=True)
    result = subprocess.run(["gitleaks", *args, "--no-banner", "--no-color",
                             "--redact=100", "--ignore-gitleaks-allow", "--exit-code=16",
                             "--max-archive-depth=3", "--max-decode-depth=4",
                             "--report-format=json", f"--report-path={report}"],
                            cwd=tmp, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    require(result.returncode in (0, 16) and report.exists(), "Gitleaks could not finish.")
    inspect(report, source)


require(run("gitleaks", "version").strip().lstrip(b"v") == b"8.30.1", "Use Gitleaks 8.30.1.")
require(git("rev-parse", "--is-shallow-repository").strip() == b"false", "Fetch the full history.")
require(not git("status", "--porcelain", "--untracked-files=no"), "Commit the tree in an isolated local repository before this check.")
review = json.loads(Path("scripts/reviewed-findings.json").read_text())
accepted = {(r["file"], r["rule"], r["sha256"]) for r in review}
require(len(accepted) == 8, "Re-review the expected findings before changing this guard.")
require(Path("NOTICE").read_bytes() == Path("app/src/main/assets/licenses/NOTICE").read_bytes(), "NOTICE mismatch")
require(Path("LICENSE").read_bytes() == Path("app/src/main/assets/licenses/Apache-2.0.txt").read_bytes(), "LICENSE mismatch")
require(digest(Path("gradle/wrapper/gradle-wrapper.jar").read_bytes()) == "55243ef57851f12b070ad14f7f5bb8302daceeebc5bce5ece5fa6edb23e1145c", "Verify the updated wrapper upstream.")
allowed_fixtures = {
    "native/shared/tests/fixtures/native-alpha24/" + f for f in
    ("mainnet.zdb", "testnet.zdb", "testnet-funded.zdb", "testnet-pending.tx", "testnet-pending.txid")
} | {"native/shared/tests/fixtures/nu8-testnet-activation.tx"}
for entry in git("ls-files", "-s", "-z").split(b"\0"):
    if not entry:
        continue
    mode, name = entry.split(b"\t", 1)
    require(mode.split()[0] in (b"100644", b"100755"), "Unexpected link or submodule")
    path = name.decode()
    if path in allowed_fixtures:
        continue
    require(not re.search(r"(?i)(^|/)(\.env(\.|$)|local\.properties|\.secrets?/|secrets?/|.*service[-_]?account.*\.json|credentials\.json|google-services\.json|.*keystore\.properties|.*signing\.properties)|\.(jks|p12|pem|pfx|keystore|key|pk8|viewing-key|wallet|zdb|db|sqlite3?|tx|txid|backup|apk|apks|aab|log|hprof|bundle|tar|zip|gz|mp4|mov|heic)($|\.)", path),
            "Forbidden tracked path. Review locally.")
    data = Path(path).read_bytes()
    if b"\0" not in data:
        require(not re.search(rb"/(Users|home)/[^/\s]+/|[A-Za-z0-9-]+\.workers\.dev\b", data),
                "Local path or private deployment host in tracked text.")
with tempfile.TemporaryDirectory() as work:
    tmp = Path(work).resolve()
    source = tmp / "tracked"
    source.mkdir()
    git("checkout-index", "--all", "--prefix=" + str(source) + "/")
    scan(tmp, ["dir", str(source)], source)
    scan(tmp, ["git", "--log-opts=--all --full-history", str(root)])
    metadata = tmp / "metadata"
    metadata.mkdir()
    (metadata / "commits.txt").write_bytes(git("log", "--all", "--format=fuller"))
    scan(tmp, ["dir", str(metadata)], metadata)
print("Source guard completed. Review new files, assets and Git metadata independently.")

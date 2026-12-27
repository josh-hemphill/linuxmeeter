"""Create the restore kit's portable prefix and its digest manifest."""
import hashlib
import json
import os
from pathlib import Path
import subprocess

app = os.environ["APP"]
sha = os.environ["SOURCE"]
prefix = Path("out") / app
if not os.access(prefix / "bin" / app, os.X_OK):
    raise SystemExit("Missing executable")


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


files = {}
for path in sorted(prefix.rglob("*")):
    if path.is_symlink() and (path.readlink().is_absolute() or not path.resolve(strict=True).is_relative_to(prefix.resolve())):
        raise SystemExit(f"Invalid portable link {path}")
    if path.is_file():
        files[str(path.relative_to(prefix))] = digest(path)
receipt = dict(repo=os.environ["GITHUB_REPOSITORY"], commit=sha, recipe=os.environ["GITHUB_SHA"],
               branch=os.environ["BRANCH"], files=files)
(prefix / "source.json").write_text(json.dumps(receipt, indent=2) + "\n")
dist = Path("dist")
dist.mkdir()
archive = dist / f"{app}-fedora44-x86_64-{sha}.tar.gz"
subprocess.run(["tar", "--sort=name", "--owner=0", "--group=0", "--hard-dereference",
                "-czf", archive, "-C", "out", app], check=True)
(dist / "SHA256SUMS").write_text(f"{digest(archive)}  {archive.name}\n")

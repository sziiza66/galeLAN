"""Check a local upstream ref against HEAD, without checking out or updating a branch."""

import argparse
import io
import os
from pathlib import Path
import subprocess
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parents[1]


def git(*args: str) -> bytes:
    return subprocess.check_output(["git", *args], cwd=ROOT)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ref", nargs="?", default="upstream/master")
    parser.add_argument("--offline", action="store_true", help="use only the Cargo cache")
    parser.add_argument("--tree-only", action="store_true", help="only check Git conflicts")
    options = parser.parse_args()
    remote = git("rev-parse", "--verify", "--end-of-options", options.ref + "^{commit}").decode().strip()
    head = git("rev-parse", "HEAD").decode().strip()
    print(f"Testing {head[:12]} + {remote[:12]} ({options.ref}). Only committed files are included.", flush=True)

    result = subprocess.run(
        ["git", "merge-tree", "--write-tree", head, remote],
        cwd=ROOT, stdout=subprocess.PIPE,
    )
    if result.returncode:
        print(result.stdout.decode("utf-8", errors="replace"))
        return result.returncode
    tree = result.stdout.splitlines()[0].decode("ascii")
    print(f"No textual conflicts. Merge tree {tree}", flush=True)
    if options.tree_only:
        return 0

    # Test the Rust workspace from Git objects. No worktree, remote writes or merge commit.
    data = git("archive", "--format=zip", tree, "src-tauri", "package.json")
    local = (ROOT / "local").resolve()
    if local.parent != ROOT:
        raise ValueError("the local directory must reside in the checkout")
    local.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="merge-", dir=local) as tmp:
        folder = Path(tmp).resolve()
        if folder.parent != local:
            raise ValueError("unexpected temporary directory")
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            for entry in archive.infolist():
                if not (folder / entry.filename).resolve().is_relative_to(folder):
                    raise ValueError("invalid Git archive entry")
            archive.extractall(folder)
        env = os.environ.copy()
        env.setdefault("CARGO_TARGET_DIR", str(ROOT / "src-tauri" / "target"))
        env["CARGO_TARGET_DIR"] = str(Path(env["CARGO_TARGET_DIR"]).resolve())
        args = ["cargo", "test", "--workspace", "--locked", "--lib", "--tests"]
        if options.offline:
            args.append("--offline")
        return subprocess.run(args, cwd=folder / "src-tauri", env=env).returncode


if __name__ == "__main__":
    raise SystemExit(main())

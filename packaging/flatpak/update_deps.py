#!/usr/bin/env python3
"""Regenerate python3-deps.json (pinned wheels + sha256) for the Flatpak build.

    python3 packaging/flatpak/update_deps.py

Downloads wheels for x86_64/aarch64 and CPython 3.12-3.14 (pip picks the one
matching the runtime), checks each hash against PyPI, and rewrites the module.
"""

import hashlib
import json
import re
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

REQUIREMENTS = ["pyserial==3.5", "rich==15.0.0", "mcp==2.3.0"]
ARCHES = ["x86_64", "aarch64"]
PYTHONS = ["3.12", "3.13", "3.14"]
OUT = Path(__file__).with_name("python3-deps.json")


def main() -> None:
    files: dict[str, dict] = {}
    with tempfile.TemporaryDirectory() as tmp:
        for arch in ARCHES:
            for py in PYTHONS:
                dest = Path(tmp) / f"{arch}-{py}"
                cmd = [
                    sys.executable, "-m", "pip", "download", "-q", "--only-binary=:all:",
                    "--platform", f"manylinux_2_28_{arch}", "--platform", f"manylinux_2_17_{arch}",
                    "--platform", f"manylinux2014_{arch}", "--python-version", py,
                    "--implementation", "cp", "-d", str(dest), *REQUIREMENTS,
                ]
                if subprocess.run(cmd).returncode != 0:
                    print(f"  (skipping Python {py} on {arch}: no wheels yet)")
                    continue
                for whl in dest.glob("*.whl"):
                    entry = files.setdefault(whl.name, {"arches": set(), "path": whl})
                    entry["arches"].add(arch)

        sources, names = [], set()
        for name in sorted(files):
            m = re.match(r"^([A-Za-z0-9_.]+?)-([0-9][^-]*)-", name)
            project, version = m.group(1).replace("_", "-"), m.group(2)
            with urllib.request.urlopen(f"https://pypi.org/pypi/{project}/{version}/json", timeout=30) as r:
                meta = json.load(r)
            url = next(u for u in meta["urls"] if u["filename"] == name)
            digest = hashlib.sha256(files[name]["path"].read_bytes()).hexdigest()
            if digest != url["digests"]["sha256"]:
                sys.exit(f"Hash mismatch for {name}!")
            src = {"type": "file", "url": url["url"], "sha256": digest}
            if len(files[name]["arches"]) == 1:
                src["only-arches"] = sorted(files[name]["arches"])
            sources.append(src)
            names.add(meta["info"]["name"].lower())

    module = {
        "name": "python3-deps",
        "buildsystem": "simple",
        "build-commands": [
            "pip3 install --verbose --ignore-installed --exists-action=i --no-index "
            '--find-links="file://${PWD}" --prefix=${FLATPAK_DEST} --no-build-isolation '
            + " ".join(sorted(names))
        ],
        "sources": sources,
    }
    OUT.write_text(json.dumps(module, indent=2) + "\n")
    print(f"Wrote {OUT} ({len(sources)} wheels)")


if __name__ == "__main__":
    main()

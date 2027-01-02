"""Collect Linux dependency notices and reject missing license texts."""

import json
from pathlib import Path
import shutil
import sys

dest = Path(sys.argv[2]) / "rust"
dest.mkdir()
extra = Path(__file__).resolve().parents[1] / "licenses/rust"
supplements = {}
for line in (extra / "supplements.tsv").read_text().splitlines():
    key, filename, source = line.split("\t")
    supplements[key] = (extra / filename, source)

missing = []
with (dest / "packages.txt").open("w") as index:
    for package in json.loads(Path(sys.argv[1]).read_text())["packages"]:
        name = package["name"]
        key = f"{name}-{package['version']}"
        root = Path(package["manifest_path"]).parent
        notices = [p for p in root.iterdir() if p.is_file() and
                   p.name.upper().startswith(("LICENSE", "COPYING", "NOTICE"))]
        source = package["repository"] or ""
        if key in supplements:
            notice, source = supplements[key]
            notices.append(notice)
        if not notices:
            missing.append(key)
            continue
        print(key, package["license"] or "", source, file=index)
        if name == "epaint_default_fonts":
            notices.extend((root / "fonts").glob("*.txt"))
        if name == "freetype-sys":
            notices.append(root / "freetype2/docs/FTL.TXT")
        folder = dest / key
        folder.mkdir()
        for path in notices:
            shutil.copyfile(path, folder / path.name)

if missing:
    sys.exit("Review missing license texts for " + ", ".join(missing))

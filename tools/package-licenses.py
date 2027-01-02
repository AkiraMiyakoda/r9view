"""Collect notices from the resolved Linux crate sources for local packages."""

import json
from pathlib import Path
import shutil
import sys

dest = Path(sys.argv[2]) / "rust"
dest.mkdir()
with (dest / "packages.txt").open("w") as index:
    for package in json.loads(Path(sys.argv[1]).read_text())["packages"]:
        name = package["name"]
        key = f"{name}-{package['version']}"
        print(key, package["license"] or "", package["repository"] or "", file=index)
        root = Path(package["manifest_path"]).parent
        for path in root.iterdir():
            if path.is_file() and path.name.upper().startswith(("LICENSE", "COPYING", "NOTICE")):
                (dest / key).mkdir(exist_ok=True)
                shutil.copyfile(path, dest / key / path.name)
        if name == "freetype-sys":
            shutil.copyfile(root / "freetype2/docs/FTL.TXT", dest / "FTL.TXT")

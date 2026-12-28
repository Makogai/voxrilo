"""Writes the licences of everything built into Voxrilo for one target.

Usage: python scripts/notices.py <target triple> <output file>
"""
import json
import subprocess
import sys
from pathlib import Path

target, output = sys.argv[1:]
root = Path(__file__).resolve().parent.parent
metadata = json.loads(
    subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target],
        cwd=root,
    )
)
packages = {p["id"]: p for p in metadata["packages"]}
nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}

# Only what ends up in the program: neither build scripts nor test helpers.
start = next(i for i, p in packages.items() if p["name"] == "voxrilo")
found, queue = set(), [start]
while queue:
    current = queue.pop()
    if current in found:
        continue
    found.add(current)
    for dependency in nodes[current]["deps"]:
        if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
            queue.append(dependency["pkg"])

parts = []


def add(name, licence, texts):
    parts.append("\n".join([name, licence, ""] + [t.strip() + "\n" for t in texts]))


whisper = root / "third_party/whisper.cpp"
add("whisper.cpp and ggml", "MIT", [(whisper / "LICENSE").read_text(encoding="utf-8")])
for package in sorted((packages[i] for i in found), key=lambda p: p["name"]):
    if package["source"] is None:
        continue
    folder = Path(package["manifest_path"]).parent
    files = sorted(
        f
        for f in folder.iterdir()
        if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE"))
    )
    add(
        f"{package['name']} {package['version']}",
        package["license"] or "see below",
        [f.read_text(encoding="utf-8", errors="replace") for f in files],
    )
line = "\n" + "=" * 72 + "\n\n"
Path(output).write_text(
    "Voxrilo contains the following software.\n" + line + line.join(parts), encoding="utf-8"
)
print(f"{len(parts)} notices")

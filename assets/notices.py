#!/usr/bin/env python3
"""Writes the licences of what is built into the program, to hand out with it.

Usage: assets/notices.py <file>

The Rust packages are the ones that this system's build links, read from Cargo.
The libraries that are not Rust have their licences in assets/licences.
"""
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
NAMED = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense|ofl|ufl)", re.IGNORECASE)


def run(*command):
    return subprocess.run(command, check=True, capture_output=True, cwd=ROOT).stdout.decode()


def linked():
    """The packages that go into the program on this system."""
    host = re.search(r"^host: (\S+)", run("rustc", "-vV"), re.MULTILINE).group(1)
    metadata = json.loads(
        run("cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", host)
    )
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    wanted, waiting = set(), [metadata["resolve"]["root"]]
    while waiting:
        node = nodes[waiting.pop()]
        if node["id"] in wanted:
            continue
        wanted.add(node["id"])
        # Only what is linked: not what builds or tests it.
        waiting.extend(
            dependency["pkg"]
            for dependency in node["deps"]
            if any(kind["kind"] is None for kind in dependency["dep_kinds"])
        )
    wanted.discard(metadata["resolve"]["root"])
    packages = (package for package in metadata["packages"] if package["id"] in wanted)
    return sorted(packages, key=lambda package: (package["name"], package["version"]))


def licence_files(package):
    folder = pathlib.Path(package["manifest_path"]).parent
    places = [folder, folder / "fonts"]
    return sorted(
        file
        for place in places
        if place.is_dir()
        for file in place.iterdir()
        if file.is_file() and NAMED.search(file.name) and file.suffix not in (".rs", ".ttf")
    )


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    parts = [
        "This program is built with the work of others, under these licences.\n"
        "A package that has no licence text of its own below is used under the\n"
        "Apache License 2.0, which is given here.\n"
    ]
    for file in sorted((ROOT / "assets" / "licences").glob("*.txt")):
        parts.append(f"\n==== {file.stem} ====\n\n{file.read_text(encoding='utf-8-sig')}")
    # Many carry the very same text, which is written out once.
    written = {}
    for package in linked():
        source = package.get("repository") or f"https://crates.io/crates/{package['name']}"
        parts.append(
            f"\n==== {package['name']} {package['version']} ====\n"
            f"Licence: {package.get('license') or 'see below'}\nSource: {source}\n"
        )
        for file in licence_files(package):
            text = file.read_text(encoding="utf-8", errors="replace")
            first = written.setdefault(text, f"{package['name']} {package['version']}")
            if first != f"{package['name']} {package['version']}":
                text = f"The same text as under {first}.\n"
            parts.append(f"\n---- {file.name} ----\n{text}")
    pathlib.Path(sys.argv[1]).write_text("".join(parts), encoding="utf-8")


if __name__ == "__main__":
    main()

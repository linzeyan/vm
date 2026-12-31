#!/usr/bin/env python3
"""Prints the licenses of the crates that become a part of vm-gui.exe.

Usage, in the folder gui: ./licenses.py TARGET      `make package` does it
"""
import json
import pathlib
import subprocess
import sys

NAMES = ("LICENSE", "LICENCE", "COPYING", "UNLICENSE", "NOTICE")


def cargo(*args):
    return subprocess.run(["cargo", *args, "--locked"], check=True, stdout=subprocess.PIPE, text=True).stdout


about = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", sys.argv[1]))
# Only the tree leaves out what tests need.
tree = cargo("tree", "--edges", "normal", "--target", sys.argv[1], "--prefix", "none", "--format", "{p}")
used = {tuple(line.split()[:2]) for line in tree.splitlines()} - {("vm-gui", "v0.0.0")}
apache = None
print("\n\nvm-gui.exe contains these parts by others. Rust: https://github.com/rust-lang/rust, MIT OR Apache-2.0")
for package in sorted(about["packages"], key=lambda p: (p["name"], p["version"])):
    if (package["name"], "v" + package["version"]) not in used:
        continue
    used.remove((package["name"], "v" + package["version"]))
    print(f"\n\n{package['name']} {package['version']}, {package['license']}, {package['repository']}:")
    folder = pathlib.Path(package["manifest_path"]).parent
    texts = {f.name: f.read_text(errors="replace").strip() for f in sorted(folder.iterdir()) if f.is_file() and f.name.upper().startswith(NAMES)}
    apache = apache or texts.get("LICENSE-APACHE")
    for text in texts.values():
        print(f"\n{text}")
    if not texts and "Apache-2.0" in package["license"]:
        print("\nUsed under Apache-2.0, its text is at the end.")
    elif not texts and package["license"] != "BSL-1.0":  # which does not ask for its text with a program
        sys.exit(f"{package['name']} has no text of its license")
print(f"\n\nApache-2.0:\n\n{apache}")
if used:
    sys.exit(f"not found: {used}")

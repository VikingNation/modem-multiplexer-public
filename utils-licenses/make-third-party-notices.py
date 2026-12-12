"""Write THIRD-PARTY-NOTICES.txt: the open-source libraries built into modem-mux.exe, with each
one's licence and its own licence files (which carry its copyright notice).

Run from anywhere, after the dependencies change (Cargo.toml / Cargo.lock):

    python utils-licenses/make-third-party-notices.py

It asks Cargo which packages a Windows build of modem-mux uses (normal dependencies only:
not build scripts' or tests'), reads each package's LICENSE / COPYING / NOTICE files from
Cargo's download folder, and prints a licence text shared by several packages once.
Needs the packages downloaded already (any `cargo build` does that); it works offline.
"""

import json
import os
import subprocess
import sys
from collections import Counter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "THIRD-PARTY-NOTICES.txt")
TARGET = "x86_64-pc-windows-msvc"
PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")
RULE = "=" * 78


def fail(msg):
    sys.exit(f"make-third-party-notices: {msg}")


def metadata():
    cmd = ["cargo", "metadata", "--format-version", "1", "--offline", "--filter-platform", TARGET]
    try:
        r = subprocess.run(cmd, cwd=ROOT, capture_output=True, check=True)
    except FileNotFoundError:
        fail("cargo was not found: install Rust (https://rustup.rs) or run this from a Rust shell")
    except subprocess.CalledProcessError as e:
        fail("cargo metadata failed (run `cargo build` once so the packages are downloaded):\n"
             + e.stderr.decode("utf-8", "replace"))
    return json.loads(r.stdout.decode("utf-8"))


def shipped(meta):
    """The packages built into the program: everything reachable from it by normal dependencies."""
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    seen, todo = set(), [meta["resolve"]["root"]]
    while todo:
        for dep in nodes[todo.pop()]["deps"]:
            normal = any(k["kind"] is None for k in dep["dep_kinds"])
            if normal and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    pkgs = {p["id"]: p for p in meta["packages"]}
    return sorted((pkgs[i] for i in seen), key=lambda p: (p["name"].lower(), p["version"]))


def licence_files(pkg):
    d = os.path.dirname(pkg["manifest_path"])
    names = sorted(f for f in os.listdir(d) if f.upper().startswith(PREFIXES) and os.path.isfile(os.path.join(d, f)))
    out = []
    for n in names:
        with open(os.path.join(d, n), "rb") as fh:
            text = fh.read().decode("utf-8", "replace").replace("\r\n", "\n").strip("﻿\n ")
        if text:
            out.append((n, text))
    return out


def main():
    meta = metadata()
    root = next(p for p in meta["packages"] if p["id"] == meta["resolve"]["root"])
    pkgs = shipped(meta)
    if not pkgs:
        fail("no dependencies found: is this the modem-multiplexer folder?")
    missing = [f'{p["name"]} {p["version"]}' for p in pkgs if not licence_files(p)]
    if missing:
        fail("no licence file found for: " + ", ".join(missing) + " (add their notices by hand)")
    unknown = [p["name"] for p in pkgs if not p.get("license")]
    if unknown:
        fail("no licence declared by: " + ", ".join(unknown) + " (check them by hand)")

    lines = [
        "MODEM MULTIPLEXER — THIRD-PARTY NOTICES",
        "",
        f"modem-mux {root['version']} is built with the open-source libraries listed below. Each is the",
        "work of its own authors and is used under its own licence, shown here with its",
        "copyright notices as its authors distribute them. Where a library offers a choice",
        "of licences (\"MIT OR Apache-2.0\"), the Modem Multiplexer uses it under either.",
        "",
        "The program also contains the Rust standard library, licensed under the MIT",
        "License or the Apache License 2.0, copyright The Rust Project Developers",
        "(https://github.com/rust-lang/rust).",
        "",
        "The Modem Multiplexer itself is under the MIT License: see LICENSE.",
        "",
        f"This file was made by utils-licenses/make-third-party-notices.py from Cargo.lock",
        f"({len(pkgs)} libraries).",
        "",
        RULE,
        "SUMMARY",
        RULE,
        "",
    ]
    width = max(len(f'{p["name"]} {p["version"]}') for p in pkgs)
    for p in pkgs:
        lines.append(f'{(p["name"] + " " + p["version"]).ljust(width)}  {p["license"]}')
    counts = Counter(p["license"] for p in pkgs)
    lines += ["", "Licences: " + "; ".join(f"{k} ({v})" for k, v in counts.most_common()), ""]

    first_seen = {}
    for p in pkgs:
        title = f'{p["name"]} {p["version"]}'
        lines += [RULE, title, RULE, f'Licence: {p["license"]}']
        if p.get("repository"):
            lines.append(f'Source: {p["repository"]}')
        if p.get("authors"):
            lines.append("Authors: " + ", ".join(p["authors"]))
        for name, text in licence_files(p):
            key = text.strip()
            lines.append("")
            if key in first_seen:
                lines.append(f"{name}: the same text as {first_seen[key]} above.")
            else:
                first_seen[key] = f"{name} of {title}"
                lines += [f"--- {name} ---", "", text]
        lines.append("")

    with open(OUT, "w", encoding="utf-8", newline="\n") as fh:
        fh.write("\n".join(lines).rstrip() + "\n")
    size = os.path.getsize(OUT)
    print(f"wrote {OUT}: {len(pkgs)} libraries, {size // 1024} KB")


if __name__ == "__main__":
    main()

"""Write THIRD-PARTY-NOTICES.txt: the open-source libraries built into modem-mux.exe and the
companion app, mux-companion.exe (companion-app/), with each one's licence and its own licence files (which carry its copyright notice).

Run from anywhere, after the dependencies change (Cargo.toml / Cargo.lock):

    python utils-licenses/make-third-party-notices.py

It asks Cargo which packages a Windows build of each program uses (normal dependencies only:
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

MIT = """\
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""

BSD_3 = """\
Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

1. Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright
notice, this list of conditions and the following disclaimer in the
documentation and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS
IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED
TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A
PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED
TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""

# Packages that come without a licence file: the standard text of the licence they declare, with
# the copyright line of their repository's licence file (checked 2026-12-26; cx448's repository has
# changed its licence since, so its source files). Only for these versions.
BY_HAND = {
    "bitfields 1.0.3": ("MIT", "Copyright (c) 2024 Gregory Gaines", MIT),
    "bitfields-impl 1.0.3": ("MIT", "Copyright (c) 2024 Gregory Gaines", MIT),
    "crc24 0.1.6": ("MIT", "Copyright (c) 2015 The crc24-rs Developers", MIT),
    "cx448 0.1.1": (
        "BSD-3-Clause",
        "Copyright (c) 2016-2021 isis agora lovecruft\n"
        "Copyright (c) 2016-2019 Henry de Valence\n"
        "Copyright (c) 2020 Kevaundray Wedderburn",
        BSD_3,
    ),
    # The three have one repository, whose licence file this is.
    "webview2-com 0.39.1": ("MIT", "Copyright (c) 2021 Bill Avery", MIT),
    "webview2-com-macros 0.8.1": ("MIT", "Copyright (c) 2021 Bill Avery", MIT),
    "webview2-com-sys 0.39.1": ("MIT", "Copyright (c) 2021 Bill Avery", MIT),
}

# No licence file, but another package's is the same: alloc-no-stdlib is from the same repository;
# cssparser's is the plain text of the Mozilla Public License 2.0.
SAME_AS = {"alloc-stdlib 0.3.0": "alloc-no-stdlib", "selectors 0.41.0": "cssparser"}
FOLDERS = {}  # package name -> its folder, for SAME_AS


def fail(msg):
    sys.exit(f"make-third-party-notices: {msg}")


def metadata(folder):
    cmd = ["cargo", "metadata", "--format-version", "1", "--offline", "--filter-platform", TARGET]
    try:
        r = subprocess.run(cmd, cwd=folder, capture_output=True, check=True)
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
    d = FOLDERS.get(SAME_AS.get(f'{pkg["name"]} {pkg["version"]}'), d)
    names = sorted(f for f in os.listdir(d) if f.upper().startswith(PREFIXES) and os.path.isfile(os.path.join(d, f)))
    out = []
    for n in names:
        with open(os.path.join(d, n), "rb") as fh:
            text = fh.read().decode("utf-8", "replace").replace("\r\n", "\n").strip("﻿\n ")
        if text:
            out.append((n, text))
    return out or licence_header(d) or by_hand(pkg)


def by_hand(pkg):
    """No notice in the package at all: see BY_HAND."""
    entry = BY_HAND.get(f'{pkg["name"]} {pkg["version"]}')
    if not entry:
        return []
    licence, who, text = entry
    return [(f"the standard {licence} text (the package has no licence file)", f"{who}\n\n{text}")]


def licence_header(d):
    """No licence file: the comment that starts src/lib.rs, if it holds the notice (qrcodegen)."""
    try:
        with open(os.path.join(d, "src", "lib.rs"), encoding="utf-8") as fh:
            text = fh.read()
    except OSError:
        return []
    head = text.split("*/", 1)[0]
    if not head.startswith("/*") or "Copyright" not in head or "Permission is hereby granted" not in head:
        return []
    lines = [line.strip().removeprefix("/*").removeprefix("*").removeprefix(" ").rstrip() for line in head.splitlines()]
    return [("the notice in src/lib.rs", "\n".join(lines).strip())]


def main():
    meta = metadata(ROOT)
    root = next(p for p in meta["packages"] if p["id"] == meta["resolve"]["root"])
    mux = shipped(meta)
    companion = shipped(metadata(os.path.join(ROOT, "companion-app")))
    if not mux or not companion:
        fail("no dependencies found: is this the modem-multiplexer folder?")
    key = lambda p: (p["name"].lower(), p["version"])
    only_companion = {key(p) for p in companion} - {key(p) for p in mux}
    pkgs = sorted({key(p): p for p in companion + mux}.values(), key=key)
    FOLDERS.update((p["name"], os.path.dirname(p["manifest_path"])) for p in pkgs)
    missing = [f'{p["name"]} {p["version"]}' for p in pkgs if not licence_files(p)]
    if missing:
        fail("no licence file found for: " + ", ".join(missing) + " (add their notices by hand)")
    unknown = [p["name"] for p in pkgs if not p.get("license")]
    if unknown:
        fail("no licence declared by: " + ", ".join(unknown) + " (check them by hand)")

    lines = [
        "MODEM MULTIPLEXER — THIRD-PARTY NOTICES",
        "",
        f"modem-mux {root['version']} and its companion app, mux-companion, are built with the open-source",
        "libraries listed below; those marked * are only in mux-companion. Each is the",
        "work of its own authors and is used under its own licence, shown here with its",
        "copyright notices as its authors distribute them. Where a library offers a choice",
        "of licences (\"MIT OR Apache-2.0\"), the Modem Multiplexer uses it under either.",
        "",
        "The libraries under the Mozilla Public License 2.0 are used unchanged: their source",
        "code is at the address given with each.",
        "",
        "The programs also contain the Rust standard library, licensed under the MIT",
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
        star = " *" if key(p) in only_companion else ""
        lines.append(f'{(p["name"] + " " + p["version"]).ljust(width)}  {p["license"]}{star}')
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
            body = text.strip()
            lines.append("")
            if body in first_seen:
                lines.append(f"{name}: the same text as {first_seen[body]} above.")
            else:
                first_seen[body] = f"{name} of {title}"
                lines += [f"--- {name} ---", "", text]
        lines.append("")

    with open(OUT, "w", encoding="utf-8", newline="\n") as fh:
        fh.write("\n".join(lines).rstrip() + "\n")
    size = os.path.getsize(OUT)
    print(f"wrote {OUT}: {len(pkgs)} libraries, {size // 1024} KB")


if __name__ == "__main__":
    main()

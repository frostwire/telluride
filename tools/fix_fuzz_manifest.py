#!/usr/bin/env python3
"""Rebuild fuzz/Cargo.toml after a merge: resolve conflict markers in the header by keeping
both sides (deduplicating identical lines), force one `telluride` dependency with the js
feature, and regenerate the [[bin]] list from fuzz/fuzz_targets/*.rs. Parallel branches each
add targets, so this is the one file that always conflicts."""
import os, re, sys
root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
path = os.path.join(root, "fuzz", "Cargo.toml")
s = open(path).read()
head = s[: s.index("[[bin]]")] if "[[bin]]" in s else s
head = re.sub(r"<<<<<<< [^\n]*\n(.*?)=======\n(.*?)>>>>>>> [^\n]*\n", lambda m: m.group(1) + m.group(2), head, flags=re.S)
seen, out = set(), []
for line in head.split("\n"):
    key = line.strip()
    if key.startswith("telluride = "):
        continue  # re-added once below
    if key and key in seen and not key.startswith("["):
        continue
    seen.add(key)
    out.append(line)
head = "\n".join(out)
head = head.replace('libtorrent', 'libtorrent')  # no-op, keeps the file explicit
head = re.sub(r"(\[dependencies\]\n)", r'\1telluride = { path = "..", package = "telluride-rs", features = ["js"] }\n', head, count=1)
names = sorted(f[:-3] for f in os.listdir(os.path.join(root, "fuzz", "fuzz_targets")) if f.endswith(".rs"))
bins = "".join(f'[[bin]]\nname = "{n}"\npath = "fuzz_targets/{n}.rs"\ntest = false\ndoc = false\n\n' for n in names)
open(path, "w").write(head.rstrip() + "\n\n" + bins.rstrip() + "\n")
print(f"{len(names)} fuzz targets", file=sys.stderr)

#!/usr/bin/env python3
"""Gom giấy phép của mọi thư viện Rust nằm trong bản phát hành: licenses.py <file ra>.

Đọc mã nguồn cargo đã tải về máy, không cần cài thêm gì. Thư viện nào không kèm file giấy phép thì ghi tên
giấy phép nó khai trong Cargo.toml."""
import json, pathlib, subprocess, sys

# Windows mặc định in bằng bảng mã cũ, không có chữ tiếng Việt.
sys.stdout.reconfigure(encoding="utf-8")
root = pathlib.Path(__file__).resolve().parent.parent
crates = {}
for manifest in ["Cargo.toml", "engines/esu-sec/Cargo.toml"]:
    out = subprocess.run(["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", str(root / manifest)],
                         check=True, stdout=subprocess.PIPE).stdout
    for p in json.loads(out)["packages"]:
        if p["source"]:
            crates[p["name"], p["version"]] = p

texts, bare = {}, []
for (name, version), p in sorted(crates.items()):
    folder = pathlib.Path(p["manifest_path"]).parent
    files = {f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"))}
    if p["license_file"]:
        files.add((folder / p["license_file"]).resolve())
    who = f"{name} {version} ({p['license'] or 'see text'})"
    found = [f.read_text("utf-8", "replace").replace("\r\n", "\n").strip() for f in sorted(files) if f.is_file()]
    for text in found:
        texts.setdefault(text, []).append(who)
    if not found:
        bare.append(f"{who} {p['repository'] or ''}".strip())

line = "=" * 80
with open(sys.argv[1], "w", encoding="utf-8", newline="\n") as out:
    out.write("Esu IDE contains the Rust libraries below.\nSee NOTICE.md for the other programs in this package.\n")
    for text, who in sorted(texts.items(), key=lambda x: (-len(x[1]), x[1])):
        out.write(f"\n{line}\n" + "\n".join(who) + f"\n{line}\n\n{text}\n")
    out.write(f"\n{line}\nLibraries that do not ship a license file\n{line}\n\n" + "\n".join(bare) + "\n")
print(f"{len(crates)} thư viện, {len(texts)} văn bản giấy phép, {len(bare)} thư viện không kèm file")

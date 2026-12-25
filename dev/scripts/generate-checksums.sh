#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../.."

echo "Generating deterministic CHECKSUMS.sha256..."
python3 - << 'PYEOF'
import hashlib, os

root = os.getcwd()
skip_dirs = {'.git', 'target', '__MACOSX', 'node_modules'}
skip_files = {'CHECKSUMS.sha256', '.DS_Store'}

files = []
for dirpath, dirnames, filenames in os.walk(root):
    dirnames[:] = sorted(d for d in dirnames if d not in skip_dirs)
    for fn in sorted(filenames):
        if fn in skip_files:
            continue
        full = os.path.join(dirpath, fn)
        if os.path.islink(full):
            continue
        rel = os.path.relpath(full, root).replace(os.sep, '/')
        files.append((rel, full))

files.sort(key=lambda x: x[0])

lines = []
for rel, full in files:
    h = hashlib.sha256()
    with open(full, 'rb') as f:
        for chunk in iter(lambda: f.read(65536), b''):
            h.update(chunk)
    lines.append(f"{h.hexdigest()}  {rel}\n")

with open(os.path.join(root, 'CHECKSUMS.sha256'), 'w', encoding='utf-8', newline='\n') as out:
    out.writelines(lines)

print(f"Wrote CHECKSUMS.sha256 ({len(lines)} files).")
PYEOF

shasum -a 256 -c CHECKSUMS.sha256 >/dev/null
echo "Verified CHECKSUMS.sha256 OK."

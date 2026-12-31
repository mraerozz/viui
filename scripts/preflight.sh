#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

echo "[preflight 1/5] Checking repository mod.toml files have enabled = false..."
if ! grep -Eq '^[[:space:]]*enabled[[:space:]]*=[[:space:]]*false[[:space:]]*$' mod.toml; then
  echo "ERROR: repo mod.toml must contain 'enabled = false'!" >&2
  exit 1
fi
for addon_toml in addons/*/mod.toml; do
  if [[ -f "${addon_toml}" ]] && ! grep -Eq '^[[:space:]]*enabled[[:space:]]*=[[:space:]]*false[[:space:]]*$' "${addon_toml}"; then
    echo "ERROR: ${addon_toml} must contain 'enabled = false'!" >&2
    exit 1
  fi
done

echo "[preflight 2/5] Running static native catalog & ABI annotation check..."
python3 scripts/check_native_abis.py

echo "[preflight 3/5] Current git status & diff summary..."
git status --short
git diff HEAD -M --stat

echo "[preflight 4/5] Running throttled offline tests & release build (RUSTFLAGS=-D warnings)..."
REMAP_RUSTFLAGS="-D warnings --remap-path-prefix=${HOME}=/build --remap-path-prefix=${REPO_ROOT}=/src"
REMAP_CFLAGS="-ffile-prefix-map=${HOME}=/build -ffile-prefix-map=${REPO_ROOT}=/src"
export RUSTFLAGS="${REMAP_RUSTFLAGS}" CFLAGS="${REMAP_CFLAGS}" CXXFLAGS="${REMAP_CFLAGS}"
run_offline_cargo() {
  nice -n 19 ionice -c 3 cargo "$@" --offline --locked
}

run_offline_cargo test -j 4
run_offline_cargo test -j 4 -p viui-sdk --no-default-features
run_offline_cargo test -j 4 -p viui-core
run_offline_cargo test -j 4 -p viui-host-vise
run_offline_cargo check -j 4 -p viui-host-vise
# Cargo rejects an inverse query when the package is absent from the graph.
if inverse="$(LC_ALL=C run_offline_cargo tree -p viui-host-vise -i pengvin-mod 2>&1)"; then
  [[ -z "$inverse" ]] || { echo "Unexpected inverse dependency: $inverse" >&2; exit 1; }
elif [[ "$inverse" != "error: package ID specification \`pengvin-mod\` did not match any packages" ]]; then
  echo "$inverse" >&2
  exit 1
fi

check_portable_tree() {
  local tree
  tree="$(run_offline_cargo tree "$@")"
  if [[ "$tree" == *pengvin-mod* ]]; then
    echo "ERROR: unexpected host dependency in $*" >&2
    exit 1
  fi
  echo "Portable dependency check passed for $*"
}
check_portable_tree -p viui-sdk --no-default-features
check_portable_tree -p viui-core
check_portable_tree -p viui-host-vise
python3 - <<'PYTHON'
from pathlib import Path

for tree in ("viui-core", "viui-host-vise"):
    for source in (Path("crates") / tree / "src").rglob("*.rs"):
        if "pengvin_mod" in source.read_text(encoding="utf-8"):
            raise SystemExit(f"ERROR: direct host reference in {source}")
PYTHON

run_offline_cargo build --release -j 4
library="$(run_offline_cargo build --release -j 4 -p viui --lib --message-format=json-render-diagnostics | python3 -c '
import json, sys
found = None
for line in sys.stdin:
    try:
        msg = json.loads(line)
    except json.JSONDecodeError:
        continue
    if msg.get("reason") == "compiler-artifact" and msg.get("target", {}).get("name") == "viui":
        for fn in msg.get("filenames", []):
            if fn.endswith("libviui.so"):
                found = fn
if not found:
    sys.exit("ERROR: could not resolve libviui.so from Cargo artifact output")
print(found)
')"
if [[ ! -f "$library" ]]; then
  echo "ERROR: missing $library" >&2
  exit 1
fi
exports="$(nm -D --defined-only "$library" | awk '{print $NF}')"
if [[ "$exports" != pengvin_mod_entry ]]; then
  echo "ERROR: unexpected exports in $library: $exports" >&2
  exit 1
fi
echo "Verified sole export: $exports"
run_offline_cargo check --workspace -j 4

echo "[preflight 5/5] Writing .git/viui-preflight.stamp..."
python3 - <<'PY'
import hashlib, pathlib, subprocess

root = pathlib.Path(".").resolve()
h = hashlib.sha256()

head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root)
h.update(b"HEAD\0")
h.update(head)

paths = ["crates", "Cargo.toml", "Cargo.lock", "mod.toml"]
diff = subprocess.check_output(
    ["git", "diff", "HEAD", "--", *paths],
    cwd=root,
)
h.update(b"\0DIFF\0")
h.update(diff)

untracked = subprocess.check_output(
    ["git", "ls-files", "--others", "--exclude-standard", "--", "crates"],
    cwd=root,
    text=True,
).splitlines()
for rel in sorted(untracked):
    p = root / rel
    if p.is_file():
        h.update(b"\0UNTRACKED\0")
        h.update(rel.encode("utf-8"))
        h.update(b"\0")
        h.update(p.read_bytes())

stamp = h.hexdigest()
stamp_path = subprocess.check_output(
    ["git", "rev-parse", "--git-path", "viui-preflight.stamp"], cwd=root, text=True,
).strip()
pathlib.Path(stamp_path).write_text(stamp + "\n", encoding="utf-8")
print(f"preflight: OK (stamp={stamp[:12]})")
PY

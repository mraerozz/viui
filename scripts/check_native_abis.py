#!/usr/bin/env python3
"""Static native catalog & ABI annotation checker for VIUI.

Check 1: Every `const H_*: u64 = 0x...;` hash in `crates/*/src/**/*.rs` must exist in
pengvin-local's `native_catalog.rs` (unless annotated with `// catalog-skip:`).

Check 2: Every newly added/modified line in `git diff` (staged + unstaged) or untracked
`crates/**/*.rs` touching `const H_`, `const RVA_`, `natives.invoke(`, or `.call_win64(`
must carry an `ABI verified` comment on that line or within the preceding 6 lines.
Also prints a compact objdump argument-loading summary for newly added `const H_*` hashes
when the external title binary is present.
"""

from __future__ import annotations

import os
import pathlib
import re
import subprocess
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
CATALOG_REL = pathlib.Path("pengvin-local/crates/pengvin-runtime/src/native_catalog.rs")
# A linked worktree may not live next to the reference checkout.
CATALOG_PATH = pathlib.Path(
    os.environ.get("VIUI_NATIVE_CATALOG")
    or next(
        (base / CATALOG_REL for base in (REPO_ROOT.parent, pathlib.Path.home() / "Repos")
         if (base / CATALOG_REL).is_file()),
        REPO_ROOT.parent / CATALOG_REL,
    )
)
IMAGE_BASE = 0x140000000

# External title binary path is supplied via VIUI_TITLE_EXE to keep repo hygiene clean.
_TITLE_EXE_ENV = os.environ.get("VIUI_TITLE_EXE", "").strip()
TITLE_EXE = pathlib.Path(_TITLE_EXE_ENV) if _TITLE_EXE_ENV else None

CONST_H_RE = re.compile(r"\bconst\s+(H_[A-Z0-9_]+)\s*:\s*u64\s*=\s*(0x[0-9A-Fa-f_]+)\s*;")
DIFF_CHECK_RE = re.compile(
    r"(\bconst\s+H_[A-Z0-9_]+\s*:\s*u64\b|\bconst\s+RVA_[A-Z0-9_]+\b|\bnatives\.invoke\s*\(|\.call_win64\s*\()"
)
CATALOG_ENTRY_RE = re.compile(r'\("([^"]+)",\s*(0x[0-9A-Fa-f]+),\s*(0x[0-9A-Fa-f]+)\)')


def load_catalog() -> dict[int, tuple[str, int]]:
    if not CATALOG_PATH.is_file():
        print(f"warn: native catalog not found at {CATALOG_PATH}; skipping catalog check")
        return {}
    text = CATALOG_PATH.read_text(encoding="utf-8", errors="ignore")
    out: dict[int, tuple[str, int]] = {}
    for m in CATALOG_ENTRY_RE.finditer(text):
        h = int(m.group(2), 16)
        rva = int(m.group(3), 16)
        out[h] = (m.group(1), rva)
    return out


def check_catalog(catalog: dict[int, tuple[str, int]]) -> list[str]:
    if not catalog:
        return []
    errors: list[str] = []
    src_dir = REPO_ROOT / "crates"
    for path in sorted(src_dir.glob("*/src/**/*.rs")):
        lines = path.read_text(encoding="utf-8").splitlines()
        for idx, line in enumerate(lines):
            m = CONST_H_RE.search(line)
            if not m:
                continue
            prev = lines[idx - 1] if idx > 0 else ""
            if "catalog-skip:" in line or "catalog-skip:" in prev:
                continue
            name = m.group(1)
            val = int(m.group(2).replace("_", ""), 16)
            if val not in catalog:
                rel = path.relative_to(REPO_ROOT)
                errors.append(
                    f"{rel}:{idx + 1}: {name} ({val:#018x}) not found in native_catalog.rs"
                )
    return errors


def git_changed_lines() -> dict[pathlib.Path, set[int]]:
    """Return mapping of repo-relative file -> set of 1-indexed added/modified line numbers."""
    changed: dict[pathlib.Path, set[int]] = {}
    proc = subprocess.run(
        ["git", "diff", "HEAD", "-M", "-U0", "--", "crates/"],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
        check=True,
    )
    cur_file: pathlib.Path | None = None
    cur_line = 0
    for raw in proc.stdout.splitlines():
        if raw.startswith("+++ b/"):
            p = raw[6:]
            cur_file = pathlib.Path(p) if p.endswith(".rs") else None
        elif raw.startswith("@@ ") and cur_file is not None:
            m = re.search(r"\+(\d+)(?:,(\d+))?", raw)
            cur_line = int(m.group(1)) if m else 0
        elif raw.startswith("+") and not raw.startswith("+++") and cur_file is not None:
            changed.setdefault(cur_file, set()).add(cur_line)
            cur_line += 1

    # Also inspect untracked .rs files under crates/
    untracked = subprocess.run(
        ["git", "ls-files", "--others", "--exclude-standard", "--", "crates/"],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
        check=True,
    )
    for rel_str in untracked.stdout.splitlines():
        rel = pathlib.Path(rel_str)
        if rel.suffix != ".rs":
            continue
        full = REPO_ROOT / rel
        if full.is_file():
            n = len(full.read_text(encoding="utf-8", errors="ignore").splitlines())
            changed[rel] = set(range(1, n + 1))
    return changed


def has_abi_verified_comment(lines: list[str], line_no: int) -> bool:
    start = max(0, line_no - 7)  # current line + preceding 6 lines
    for i in range(start, min(line_no, len(lines))):
        if "abi verified" in lines[i].lower():
            return True
    return False


def print_objdump_summary(name: str, val: int, cat_name: str, rva: int) -> None:
    if TITLE_EXE is None or not TITLE_EXE.is_file():
        return
    start = IMAGE_BASE + rva
    stop = start + 0x80
    proc = subprocess.run(
        [
            "objdump",
            "-d",
            "-M",
            "intel",
            f"--start-address={hex(start)}",
            f"--stop-address={hex(stop)}",
            str(TITLE_EXE),
        ],
        text=True,
        capture_output=True,
        check=True,
    )
    print(f"  audit {name} -> {cat_name} ({val:#018x} @ RVA {rva:#x}):")
    for line in proc.stdout.splitlines():
        s = line.strip()
        if not s.startswith("14"):
            continue
        if any(tok in s for tok in ("[rax", "vmov", "call ", "setne")):
            print(f"    {s}")
        if "\tret" in s or "\tint3" in s:
            break


def check_diff_abi_annotations(catalog: dict[int, tuple[str, int]]) -> list[str]:
    changed = git_changed_lines()
    if not changed:
        return []
    errors: list[str] = []
    for rel, line_nums in sorted(changed.items()):
        full = REPO_ROOT / rel
        if not full.is_file():
            continue
        lines = full.read_text(encoding="utf-8", errors="ignore").splitlines()
        for ln in sorted(line_nums):
            if ln < 1 or ln > len(lines):
                continue
            text = lines[ln - 1]
            stripped = text.strip()
            if stripped.startswith("//"):
                continue
            if not DIFF_CHECK_RE.search(text):
                continue
            if not has_abi_verified_comment(lines, ln):
                errors.append(
                    f"{rel}:{ln}: missing '// ABI verified <addr>: <args/layout>' comment within 6 lines above: {stripped}"
                )
            m = CONST_H_RE.search(text)
            if m and catalog:
                val = int(m.group(2).replace("_", ""), 16)
                if val in catalog:
                    cat_name, rva = catalog[val]
                    print_objdump_summary(m.group(1), val, cat_name, rva)
    return errors


def main() -> int:
    catalog = load_catalog()
    cat_errors = check_catalog(catalog)
    diff_errors = check_diff_abi_annotations(catalog)

    if cat_errors or diff_errors:
        print("check_native_abis: FAILED", file=sys.stderr)
        for err in cat_errors + diff_errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(
        f"check_native_abis: OK (catalog_entries={len(catalog)})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

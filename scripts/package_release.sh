#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${VIUI_VERSION:-v0.2.0}"
OUT_DIR="${ROOT}/dist"
ARCHIVE_NAME="viui-${VERSION}-linux-x86_64"
STAGE="${OUT_DIR}/${ARCHIVE_NAME}"
ZIP_PATH="${OUT_DIR}/${ARCHIVE_NAME}.zip"
SHA_PATH="${ZIP_PATH}.sha256"

echo "[package 1/5] Checking repository mod.toml keeps enabled = false..."
if ! grep -Eq '^\s*enabled\s*=\s*false\b' "${ROOT}/mod.toml"; then
    echo "ERROR: repo mod.toml must keep enabled = false" >&2
    exit 1
fi

echo "[package 2/5] Running public hygiene scan on tracked and untracked files..."
FORBIDDEN='([[:alnum:]._%+-]+@[[:alnum:].-]+\.[[:alpha:]]{2,}|sk-[[:alnum:]_-]{20,}|ghp_[[:alnum:]]{20,}|github_pat_[[:alnum:]_]{20,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35}|-----BEGIN ([A-Z]+ )?PRIVATE KEY-----|/home/[[:alnum:]._-]+|/Users/[[:alnum:]._-]+|/mnt/[[:alnum:]._-]+|grand[ ]theft|rock[s]tar|\bg[t]a\b|\bt[l]ou\b|last of[ ]us|phantom[ ]blade)'
if git -C "${ROOT}" grep --untracked --exclude-standard -IinE "${FORBIDDEN}" -- ':!scripts/package_release.sh' ':!AGENTS.md' >&2; then
    echo "ERROR: forbidden personal or franchise string found in repository files" >&2
    exit 1
else
    status=$?
    if [[ ${status} -ne 1 ]]; then
        exit "${status}"
    fi
fi

echo "[package 3/5] Checking release binary exists..."
BIN="${ROOT}/target/release/libviui.so"
if [[ ! -f "${BIN}" ]]; then
    echo "ERROR: ${BIN} not found. Run ./scripts/preflight.sh first." >&2
    exit 1
fi

echo "[package 4/5] Staging release bundle..."
rm -rf "${STAGE}" "${ZIP_PATH}" "${SHA_PATH}"
mkdir -p "${STAGE}/viui/docs" "${STAGE}/viui/images" "${STAGE}/viui/docs/screenshots"

cp "${BIN}" "${STAGE}/viui/libviui.so"
# Enable only inside the staged user-install bundle; repo mod.toml stays disabled.
sed -E 's/^(\s*enabled\s*=\s*)false/\1true/' "${ROOT}/mod.toml" > "${STAGE}/viui/mod.toml"
cp "${ROOT}/README.md" "${ROOT}/CHANGELOG.md" "${ROOT}/icon.svg" "${ROOT}/LICENSE" "${ROOT}/THIRD-PARTY-NOTICES.md" "${STAGE}/viui/"
cp "${ROOT}/images/"*.jpg "${STAGE}/viui/images/"
cp "${ROOT}/docs/"{GETTING_STARTED,LUAU_PACK_GUIDE,SHOWCASE_PACKS}.md "${ROOT}/docs/icon.png" "${STAGE}/viui/docs/"
cp "${ROOT}/docs/screenshots/"*.jpg "${STAGE}/viui/docs/screenshots/"

echo "[package 5/5] Creating zip archive and SHA-256 checksum..."
(cd "${OUT_DIR}" && zip -rq "${ARCHIVE_NAME}.zip" "${ARCHIVE_NAME}")
(cd "${OUT_DIR}" && sha256sum "${ARCHIVE_NAME}.zip" > "${ARCHIVE_NAME}.zip.sha256")
rm -rf "${STAGE}"

echo "PACKAGED: ${ZIP_PATH}"
cat "${SHA_PATH}"

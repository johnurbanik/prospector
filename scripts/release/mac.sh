#!/bin/bash
# Run only on ephemeral macOS signing runners behind a protected tag environment.
set -euo pipefail
umask 077
work=$(mktemp -d)
chain="$work/release.keychain-db"
cleanup() {
  security delete-keychain "$chain" >/dev/null 2>&1 || true
  rm -f "$work/signing.p12" "$work/api.p8" "$work/status.json"
  rmdir "$work" || true
}
trap cleanup EXIT
: "${APPLE_IDENTITY:?}" "${CERT_P12_B64:?}" "${CERT_PASSWORD:?}"
: "${ASC_KEY_B64:?}" "${ASC_KEY_ID:?}" "${ASC_ISSUER:?}"
[[ "$APPLE_IDENTITY" == "Developer ID Application: "* ]]
password=$(openssl rand -hex 32)
security create-keychain -p "$password" "$chain"
security unlock-keychain -p "$password" "$chain"
security list-keychains -d user -s "$chain" "$HOME/Library/Keychains/login.keychain-db"
printf '%s' "$CERT_P12_B64" | base64 -D > "$work/signing.p12"
security import "$work/signing.p12" -k "$chain" -P "$CERT_PASSWORD" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$chain" >/dev/null
codesign --force --keychain "$chain" --sign "$APPLE_IDENTITY" --timestamp --options runtime \
  --identifier com.johnurbanik.prospector target/release/prospector
codesign --verify --strict --verbose=2 target/release/prospector
python scripts/release/package.py "$1"
printf '%s' "$ASC_KEY_B64" | base64 -D > "$work/api.p8"
xcrun notarytool submit dist/*.zip --key "$work/api.p8" --key-id "$ASC_KEY_ID" \
  --issuer "$ASC_ISSUER" --wait --timeout 25m --output-format json > "$work/status.json"
python -c 'import json,sys; result=json.load(sys.stdin); print(result["id"],result["status"]); sys.exit(result["status"]!="Accepted")' < "$work/status.json"

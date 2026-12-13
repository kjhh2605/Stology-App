#!/bin/bash
# Shared by development installs, public releases, and the Keychain update regression.
set -euo pipefail
if [[ $# -ne 1 ]]; then echo "사용법: $0 <앱 경로>" >&2; exit 1; fi
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$1"
ID="$(python3 "$ROOT/scripts/signing-identity.py")"
sign() { codesign --force --options runtime --timestamp --sign "$ID" "$@"; }
# Sign nested code before its containing bundle; retain Sparkle's downloader entitlements.
FW="$APP/Contents/Frameworks/Sparkle.framework"
if [[ -d "$FW" ]]; then
 sign "$FW/Versions/B/XPCServices/Installer.xpc"
 sign --preserve-metadata=entitlements "$FW/Versions/B/XPCServices/Downloader.xpc"
 sign "$FW/Versions/B/Autoupdate"
 sign "$FW/Versions/B/Updater.app"
 sign "$FW"
fi
for binary in stology-core stology-extract stology-local; do sign "$APP/Contents/MacOS/$binary"; done
sign --entitlements "$ROOT/native/speech/microphone.entitlements" "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

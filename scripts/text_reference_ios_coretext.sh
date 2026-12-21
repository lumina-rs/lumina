#!/usr/bin/env bash
# Runs `scripts/text_reference_coretext.swift` inside a booted iOS Simulator
# via `xcrun simctl spawn` so Core Text renders with the iOS/iPadOS runtime.
#
# Usage:
#   scripts/text_reference_ios_coretext.sh <manifest.json> <pixels> <smoothed|unsmoothed>
#   scripts/text_reference_ios_coretext.sh desktop-face
#
# Exits 69 (EX_UNAVAILABLE) when Xcode's iphonesimulator SDK or a booted iOS
# Simulator is absent. Honors `LUMINA_IOS_SIM_UDID` to pin a specific device.
set -euo pipefail

EX_UNAVAILABLE=69
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
SWIFT_SRC="$SCRIPT_DIR/text_reference_coretext.swift"

if ! command -v xcrun >/dev/null 2>&1; then
    echo "xcrun is not installed" >&2
    exit "$EX_UNAVAILABLE"
fi

SDK_PATH="$(xcrun --sdk iphonesimulator --show-sdk-path 2>/dev/null || true)"
SDK_VER="$(xcrun --sdk iphonesimulator --show-sdk-version 2>/dev/null || true)"
if [[ -z "$SDK_PATH" || -z "$SDK_VER" ]]; then
    echo "iphonesimulator SDK is not installed" >&2
    exit "$EX_UNAVAILABLE"
fi

UDID="${LUMINA_IOS_SIM_UDID:-}"
if [[ -z "$UDID" ]]; then
    UDID="$(xcrun simctl list devices booted -j 2>/dev/null | python3 -c '
import json, sys
data = json.load(sys.stdin)
for rt, devs in data.get("devices", {}).items():
    if "iOS" not in rt:
        continue
    for d in devs:
        if d.get("state") == "Booted":
            print(d["udid"])
            sys.exit(0)
' || true)"
fi

if [[ -z "$UDID" ]]; then
    echo "no booted iOS Simulator (boot one or set LUMINA_IOS_SIM_UDID)" >&2
    exit "$EX_UNAVAILABLE"
fi

CACHE_DIR="${TMPDIR:-/tmp}/lumina-ios-coretext"
mkdir -p "$CACHE_DIR"
BIN="$CACHE_DIR/text_reference_coretext_ios_${SDK_VER}"
if [[ ! -x "$BIN" || "$SWIFT_SRC" -nt "$BIN" ]]; then
    xcrun --sdk iphonesimulator swiftc \
        -target "arm64-apple-ios${SDK_VER}-simulator" \
        "$SWIFT_SRC" -o "$BIN"
fi

exec xcrun simctl spawn "$UDID" "$BIN" "$@"

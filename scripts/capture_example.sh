#!/usr/bin/env bash
# capture_example.sh - Run a Lumina example and capture a screenshot.
#
# Used by Claude Code to visually verify rendering of windowed examples.
#
# Usage:
#   ./scripts/capture_example.sh <example_name> [delay_secs] [output_path] [features]
#
# Arguments:
#   example_name  - Name of the cargo example (e.g., hello_lumina, ripple_demo)
#   delay_secs    - Seconds to wait before capture (default: 2)
#   output_path   - Where to save the PNG (default: /tmp/lumina_<example>.png)
#   features      - Cargo features to enable (default: none, e.g., "svg" or "svg,hdr")
#
# Examples:
#   ./scripts/capture_example.sh hello_lumina
#   ./scripts/capture_example.sh ripple_demo 3
#   ./scripts/capture_example.sh refractive_glass_demo 4 /tmp/glass.png
#   ./scripts/capture_example.sh svg_demo 4 /tmp/svg.png svg
#
# The script:
#   1. Builds the example in release mode
#   2. Launches it with LUMINA_CAPTURE_PNG set, so an `AppLoop` example
#      writes its own frame (read back from its swapchain) after the delay
#      and exits — exact window content on any display server
#   3. If the example does not self-capture (a hand-rolled event loop),
#      captures it through the OS instead:
#        macOS  - window bounds via System Events + `screencapture -R`,
#                 else full screen
#        Linux  - the example's X11 window via `xdotool` + `import` on X11
#                 sessions; otherwise the full screen via `spectacle`,
#                 `gnome-screenshot`, `grim`, or `import -window root`
#                 (Wayland exposes no window positions, so the window
#                 cannot be isolated there)
#   4. Kills the example process
#   5. Prints the output path (for Claude Code to read the image)

set -euo pipefail

EXAMPLE="${1:?Usage: capture_example.sh <example_name> [delay_secs] [output_path] [features]}"
DELAY="${2:-2}"
OUTPUT="${3:-/tmp/lumina_${EXAMPLE}.png}"
FEATURES="${4:-}"

# Build feature flags
FEATURE_ARGS=()
if [ -n "$FEATURES" ]; then
    FEATURE_ARGS=(--features "$FEATURES")
fi

# --- Build ---
echo "Building example: $EXAMPLE${FEATURES:+ (features: $FEATURES)}..." >&2
cargo build --release --example "$EXAMPLE" ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} 2>&1 | tail -1 >&2

# --- Launch ---
rm -f "$OUTPUT"
echo "Running example..." >&2
LUMINA_CAPTURE_PNG="$OUTPUT" LUMINA_CAPTURE_AFTER_MS="$((DELAY * 1000))" \
    cargo run --release --example "$EXAMPLE" ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} &>/dev/null &
PID=$!

# Ensure cleanup on exit (kill cargo and the example it spawned)
cleanup() {
    pkill -P "$PID" 2>/dev/null || true
    kill "$PID" 2>/dev/null || true
    wait "$PID" 2>/dev/null || true
}
trap cleanup EXIT

# --- Self-capture ---
# An AppLoop example writes the frame itself and exits. The delay is
# measured from renderer init, so allow a generous grace period on top for
# window creation, GPU init, and font loading (10s+ on some machines);
# a successful capture ends the wait early.
echo "Waiting for the example to capture its frame (${DELAY}s after init)..." >&2
GRACE=30
for ((i = 0; i < (DELAY + GRACE) * 10; i++)); do
    if [ -s "$OUTPUT" ]; then
        echo "Captured via in-app frame readback" >&2
        echo "$OUTPUT"
        exit 0
    fi
    if ! kill -0 "$PID" 2>/dev/null; then
        break
    fi
    sleep 0.1
done

if ! kill -0 "$PID" 2>/dev/null; then
    echo "Example exited without writing a capture (does it fail to start?)" >&2
    exit 1
fi

# --- OS capture ---
echo "Example did not self-capture (not an AppLoop app); capturing through the OS..." >&2

# Runs a capture command; succeeds only if it left a non-empty file behind.
try_capture() {
    local label="$1"
    shift
    command -v "$1" >/dev/null 2>&1 || return 1
    if "$@" >/dev/null 2>&1 && [ -s "$OUTPUT" ]; then
        echo "Captured via $label" >&2
        return 0
    fi
    rm -f "$OUTPUT"
    return 1
}

capture_macos() {
    # Window bounds from System Events using the PID
    local bounds
    bounds=$(osascript -e '
        tell application "System Events"
            try
                set targetProc to first application process whose unix id is '"$PID"'
                set w to first window of targetProc
                set {x, y} to position of w
                set {width, height} to size of w
                return "" & x & "," & y & "," & width & "," & height
            on error
                return ""
            end try
        end tell
    ' 2>/dev/null || true)

    if [ -n "$bounds" ]; then
        try_capture "screencapture (window at $bounds)" screencapture -C -R "$bounds" -x "$OUTPUT" && return 0
    fi
    echo "Window bounds not found, capturing full screen..." >&2
    try_capture "screencapture (full screen)" screencapture -x "$OUTPUT"
}

capture_linux() {
    # Only X11 can address the window by owner; a compositor's "active
    # window" is unreliable for a process launched from the background.
    if [ "${XDG_SESSION_TYPE:-}" = "x11" ] && command -v xdotool >/dev/null 2>&1; then
        local example_pid window_id
        example_pid=$(pgrep -x "$EXAMPLE" | tail -1 || true)
        window_id=$(xdotool search --onlyvisible --pid "${example_pid:-0}" 2>/dev/null | tail -1 || true)
        if [ -n "$window_id" ]; then
            try_capture "import (X11 window $window_id)" import -window "$window_id" "$OUTPUT" && return 0
        fi
    fi

    echo "Window capture unavailable on this session, capturing full screen..." >&2
    try_capture "spectacle (full screen)" spectacle -b -n -f -o "$OUTPUT" && return 0
    try_capture "gnome-screenshot (full screen)" gnome-screenshot -f "$OUTPUT" && return 0
    try_capture "grim" grim "$OUTPUT" && return 0
    try_capture "import (X11 root)" import -window root "$OUTPUT"
}

case "$(uname -s)" in
    Darwin) capture_macos ;;
    Linux)  capture_linux ;;
    *)      echo "Unsupported platform: $(uname -s)" >&2; exit 1 ;;
esac || {
    echo "No screenshot tool succeeded. Install spectacle (KDE), gnome-screenshot (GNOME), grim (wlroots), or ImageMagick + xdotool (X11)." >&2
    exit 1
}

# --- Output the path so Claude Code can read the image ---
echo "$OUTPUT"

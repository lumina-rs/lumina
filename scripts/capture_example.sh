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
#   features      - Cargo features to enable (default: none, e.g., "svg" or "svg,blur")
#
# Examples:
#   ./scripts/capture_example.sh hello_lumina
#   ./scripts/capture_example.sh ripple_demo 3
#   ./scripts/capture_example.sh liquid_glass_demo 4 /tmp/glass.png
#   ./scripts/capture_example.sh svg_demo 4 /tmp/svg.png svg
#
# The script:
#   1. Builds the example in release mode
#   2. Launches it in the background
#   3. Waits for the window to appear
#   4. Captures just the example window (falls back to full screen)
#   5. Kills the example process
#   6. Prints the output path (for Claude Code to read the image)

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
echo "Running example..." >&2
cargo run --release --example "$EXAMPLE" ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} &>/dev/null &
PID=$!

# Ensure cleanup on exit (kill the example process)
cleanup() {
    kill "$PID" 2>/dev/null || true
    wait "$PID" 2>/dev/null || true
}
trap cleanup EXIT

# --- Wait for window ---
echo "Waiting ${DELAY}s for window to render..." >&2
sleep "$DELAY"

# --- Capture ---
# Try to capture just the example window via its bounds
CAPTURED=false

# Method 1: Get window bounds from System Events using the PID
BOUNDS=$(osascript -e '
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

if [ -n "$BOUNDS" ]; then
    echo "Capturing window at $BOUNDS..." >&2
    screencapture -C -R "$BOUNDS" -x "$OUTPUT" && CAPTURED=true
fi

# Method 2: Fallback to full screen capture
if [ "$CAPTURED" = false ]; then
    echo "Window bounds not found, capturing full screen..." >&2
    screencapture -x "$OUTPUT"
fi

# --- Output the path so Claude Code can read it ---
echo "$OUTPUT"

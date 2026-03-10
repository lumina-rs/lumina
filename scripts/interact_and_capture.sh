#!/usr/bin/env bash
# interact_and_capture.sh - Drive mouse/keyboard on Lumina examples and capture screenshots.
#
# Launches an example, then executes a sequence of mouse/keyboard actions
# with screenshot captures between steps. Used by Claude Code for E2E
# visual testing of interactive features (hover, click, focus, ripple, etc).
#
# Usage:
#   ./scripts/interact_and_capture.sh <example_name> [options] [actions...]
#
# Options (must appear before actions):
#   --delay SECS     Initial wait for window to appear (default: 2)
#   --outdir PATH    Output directory for captures (default: /tmp/lumina_interact)
#   --titlebar PX    Title bar height in points (default: 28)
#
# Actions (executed left-to-right):
#   --move X,Y       Move mouse to window-relative coordinates
#   --click [X,Y]    Click at position (omit coords to click at last --move)
#   --press [X,Y]    Mouse button down
#   --release [X,Y]  Mouse button up
#   --drag X,Y       Mouse drag to position (while button held)
#   --key KEY        Send key: Tab, Return, Space, Escape, Up, Down, Left, Right, or literal
#   --type TEXT      Type a text string
#   --scroll DY,DX   Scroll wheel (positive DY = scroll up)
#   --resize W,H     Resize the window
#   --wait SECS      Wait (for animations to settle)
#   --capture NAME   Capture screenshot → {outdir}/{NAME}.png
#
# Examples:
#   # Capture hover state on a button
#   ./scripts/interact_and_capture.sh hello_lumina \
#     --move 200,150 --wait 0.5 --capture hover
#
#   # Full click-ripple sequence
#   ./scripts/interact_and_capture.sh ripple_demo \
#     --move 200,200 --wait 0.3 --capture before \
#     --press --wait 0.2 --capture pressed \
#     --release --wait 0.5 --capture ripple
#
#   # Keyboard focus navigation
#   ./scripts/interact_and_capture.sh interactive_states_demo \
#     --click 200,100 --wait 0.2 \
#     --key Tab --wait 0.3 --capture focus_1 \
#     --key Tab --wait 0.3 --capture focus_2
#
# Requires: macOS Accessibility permission for the terminal app.

set -euo pipefail

# === Constants ===
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
DRIVER_SRC="$SCRIPT_DIR/input_driver.swift"
DRIVER_BIN="$SCRIPT_DIR/.build/input_driver"

# === Defaults ===
DELAY=2
OUTDIR="/tmp/lumina_interact"
TITLEBAR=28
FEATURES=""
LAST_X=0
LAST_Y=0
WIN_X=0
WIN_Y=0
WIN_W=0
WIN_H=0
PID=""

# === Build input driver if needed ===
ensure_driver() {
    if [ ! -f "$DRIVER_BIN" ] || [ "$DRIVER_SRC" -nt "$DRIVER_BIN" ]; then
        echo "Compiling input driver..." >&2
        mkdir -p "$(dirname "$DRIVER_BIN")"
        swiftc -O "$DRIVER_SRC" -o "$DRIVER_BIN" 2>&1 | tail -3 >&2
    fi
}

# === Get window bounds from PID ===
get_window_bounds() {
    osascript -e '
        tell application "System Events"
            try
                set targetProc to first application process whose unix id is '"$1"'
                set w to first window of targetProc
                set {x, y} to position of w
                set {ww, hh} to size of w
                return "" & x & "," & y & "," & ww & "," & hh
            on error
                return ""
            end try
        end tell
    ' 2>/dev/null || true
}

# === Activate window ===
activate_window() {
    osascript -e '
        tell application "System Events"
            try
                set targetProc to first application process whose unix id is '"$1"'
                set frontmost of targetProc to true
            end try
        end tell
    ' 2>/dev/null || true
}

# === Resize window ===
resize_window() {
    local w=$1 h=$2
    osascript -e '
        tell application "System Events"
            try
                set targetProc to first application process whose unix id is '"$PID"'
                set size of first window of targetProc to {'"$w"', '"$h"'}
            end try
        end tell
    ' 2>/dev/null
    sleep 0.3
    refresh_bounds
}

# === Refresh cached window bounds ===
refresh_bounds() {
    local bounds
    bounds=$(get_window_bounds "$PID")
    if [ -n "$bounds" ]; then
        IFS=',' read -r WIN_X WIN_Y WIN_W WIN_H <<< "$bounds"
    fi
}

# === Convert window-relative to screen-absolute ===
screen_x() { echo $(( WIN_X + $1 )); }
screen_y() { echo $(( WIN_Y + TITLEBAR + $1 )); }

# === Mouse helpers ===
do_move() {
    local x=$1 y=$2
    "$DRIVER_BIN" move "$(screen_x "$x")" "$(screen_y "$y")"
    LAST_X=$x; LAST_Y=$y
}

do_click() {
    local x=$1 y=$2
    "$DRIVER_BIN" click "$(screen_x "$x")" "$(screen_y "$y")"
    LAST_X=$x; LAST_Y=$y
}

do_press() {
    local x=$1 y=$2
    "$DRIVER_BIN" press "$(screen_x "$x")" "$(screen_y "$y")"
    LAST_X=$x; LAST_Y=$y
}

do_release() {
    local x=$1 y=$2
    "$DRIVER_BIN" release "$(screen_x "$x")" "$(screen_y "$y")"
    LAST_X=$x; LAST_Y=$y
}

do_drag() {
    local x=$1 y=$2
    "$DRIVER_BIN" drag "$(screen_x "$x")" "$(screen_y "$y")"
    LAST_X=$x; LAST_Y=$y
}

# === Keyboard ===
send_key() {
    case "$1" in
        Tab|tab)       osascript -e 'tell application "System Events" to key code 48' ;;
        Return|return) osascript -e 'tell application "System Events" to key code 36' ;;
        Space|space)   osascript -e 'tell application "System Events" to keystroke " "' ;;
        Escape|escape|Esc|esc) osascript -e 'tell application "System Events" to key code 53' ;;
        Up|up)         osascript -e 'tell application "System Events" to key code 126' ;;
        Down|down)     osascript -e 'tell application "System Events" to key code 125' ;;
        Left|left)     osascript -e 'tell application "System Events" to key code 123' ;;
        Right|right)   osascript -e 'tell application "System Events" to key code 124' ;;
        Delete|delete) osascript -e 'tell application "System Events" to key code 51' ;;
        *)             osascript -e "tell application \"System Events\" to keystroke \"$1\"" ;;
    esac
}

# === Capture ===
do_capture() {
    local name="$1"
    local path="${OUTDIR}/${name}.png"
    screencapture -C -R "${WIN_X},${WIN_Y},${WIN_W},${WIN_H}" -x "$path"
    echo "  Captured: $path" >&2
}

# === Parse coordinates argument, returns "X Y" or uses LAST_X LAST_Y ===
# Returns 0 if coords were consumed from args, 1 if using last position.
parse_optional_coords() {
    local arg="${1:-}"
    if [[ "$arg" =~ ^[0-9]+,[0-9]+$ ]]; then
        echo "${arg/,/ }"
        return 0
    else
        echo "$LAST_X $LAST_Y"
        return 1
    fi
}

# === Cleanup ===
cleanup() {
    if [ -n "$PID" ]; then
        kill "$PID" 2>/dev/null || true
        wait "$PID" 2>/dev/null || true
    fi
}
trap cleanup EXIT

# === Parse example name ===
EXAMPLE="${1:?Usage: interact_and_capture.sh <example_name> [--delay N] [actions...]}"
shift

# Collect all args
ARGS=("$@")
NUM_ARGS=${#ARGS[@]}

# Pre-scan for options (--delay, --outdir, --titlebar)
i=0
while [ $i -lt $NUM_ARGS ]; do
    case "${ARGS[$i]}" in
        --delay)    DELAY="${ARGS[$((i+1))]}"; i=$((i+2)) ;;
        --outdir)   OUTDIR="${ARGS[$((i+1))]}"; i=$((i+2)) ;;
        --titlebar) TITLEBAR="${ARGS[$((i+1))]}"; i=$((i+2)) ;;
        --features) FEATURES="${ARGS[$((i+1))]}"; i=$((i+2)) ;;
        *)          i=$((i+1)) ;;
    esac
done

# === Setup ===
ensure_driver
mkdir -p "$OUTDIR"

# Build feature flags
FEATURE_ARGS=()
if [ -n "$FEATURES" ]; then
    FEATURE_ARGS=(--features "$FEATURES")
fi

# Build
echo "Building example: $EXAMPLE${FEATURES:+ (features: $FEATURES)}..." >&2
cargo build --release --example "$EXAMPLE" "${FEATURE_ARGS[@]}" 2>&1 | tail -1 >&2

# Launch
echo "Launching: $EXAMPLE" >&2
cargo run --release --example "$EXAMPLE" "${FEATURE_ARGS[@]}" &>/dev/null &
PID=$!

# Wait for window
echo "Waiting ${DELAY}s for window..." >&2
sleep "$DELAY"

# Get window bounds
BOUNDS=$(get_window_bounds "$PID")
if [ -z "$BOUNDS" ]; then
    echo "ERROR: Could not find window for PID $PID" >&2
    echo "Make sure the example creates a visible window." >&2
    exit 1
fi
IFS=',' read -r WIN_X WIN_Y WIN_W WIN_H <<< "$BOUNDS"
echo "Window: ${WIN_W}x${WIN_H} at (${WIN_X},${WIN_Y})" >&2

# Bring to front
activate_window "$PID"
sleep 0.2

# === Execute action sequence ===
i=0
while [ $i -lt $NUM_ARGS ]; do
    arg="${ARGS[$i]}"
    case "$arg" in
        --delay|--outdir|--titlebar)
            # Already consumed in pre-scan
            i=$((i+2))
            ;;
        --move)
            IFS=',' read -r x y <<< "${ARGS[$((i+1))]}"
            echo "  Move → $x,$y" >&2
            do_move "$x" "$y"
            i=$((i+2))
            ;;
        --click)
            next="${ARGS[$((i+1))]:-}"
            coords=$(parse_optional_coords "$next") && consumed=true || consumed=false
            read -r x y <<< "$coords"
            echo "  Click → $x,$y" >&2
            do_click "$x" "$y"
            if $consumed; then i=$((i+2)); else i=$((i+1)); fi
            ;;
        --press)
            next="${ARGS[$((i+1))]:-}"
            coords=$(parse_optional_coords "$next") && consumed=true || consumed=false
            read -r x y <<< "$coords"
            echo "  Press → $x,$y" >&2
            do_press "$x" "$y"
            if $consumed; then i=$((i+2)); else i=$((i+1)); fi
            ;;
        --release)
            next="${ARGS[$((i+1))]:-}"
            coords=$(parse_optional_coords "$next") && consumed=true || consumed=false
            read -r x y <<< "$coords"
            echo "  Release → $x,$y" >&2
            do_release "$x" "$y"
            if $consumed; then i=$((i+2)); else i=$((i+1)); fi
            ;;
        --drag)
            IFS=',' read -r x y <<< "${ARGS[$((i+1))]}"
            echo "  Drag → $x,$y" >&2
            do_drag "$x" "$y"
            i=$((i+2))
            ;;
        --key)
            echo "  Key: ${ARGS[$((i+1))]}" >&2
            send_key "${ARGS[$((i+1))]}"
            i=$((i+2))
            ;;
        --type)
            echo "  Type: '${ARGS[$((i+1))]}'" >&2
            osascript -e "tell application \"System Events\" to keystroke \"${ARGS[$((i+1))]}\""
            i=$((i+2))
            ;;
        --scroll)
            IFS=',' read -r dy dx <<< "${ARGS[$((i+1))]}"
            echo "  Scroll dy=$dy dx=$dx" >&2
            "$DRIVER_BIN" scroll "$dy" "$dx"
            i=$((i+2))
            ;;
        --resize)
            IFS=',' read -r w h <<< "${ARGS[$((i+1))]}"
            echo "  Resize → ${w}x${h}" >&2
            resize_window "$w" "$h"
            i=$((i+2))
            ;;
        --wait)
            echo "  Wait ${ARGS[$((i+1))]}s" >&2
            sleep "${ARGS[$((i+1))]}"
            i=$((i+2))
            ;;
        --capture)
            do_capture "${ARGS[$((i+1))]}"
            i=$((i+2))
            ;;
        *)
            echo "  Unknown action: $arg (skipping)" >&2
            i=$((i+1))
            ;;
    esac
done

echo "Done. Screenshots in: $OUTDIR" >&2
echo "$OUTDIR"

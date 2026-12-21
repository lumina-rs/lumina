#!/usr/bin/env sh
# Runs the crate's browser tests (`wasm_bindgen_test`) in headless Chrome.
#
# The runner is wasm-bindgen's own (`cargo install wasm-bindgen-cli` at the
# version Cargo.lock pins for `wasm-bindgen`); it drives Chrome through
# chromedriver, which must be on PATH or named by CHROMEDRIVER. Extra
# arguments go to `cargo test`, so a filter narrows the run:
#
#     ./scripts/test_web.sh a11y::web
set -eu
cd "$(dirname "$0")/.."
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner
export WASM_BINDGEN_USE_BROWSER=1
# wasm-ld does not deduplicate DWARF `.debug_str` across CGUs, so the workspace's
# `[profile.dev] debug = "line-tables-only"` bloats the wasm test binary past V8's
# 1 GiB module limit (~978 MB of `.debug_str`). Panic `file:line` info lives in
# the data section, not DWARF, so omitting debuginfo keeps assertions readable.
export CARGO_PROFILE_TEST_DEBUG=0
if [ -z "${CHROMEDRIVER:-}" ] && [ -z "${GECKODRIVER:-}" ] && [ -z "${SAFARIDRIVER:-}" ]; then
    if chromedriver_path="$(command -v chromedriver 2>/dev/null)"; then
        export CHROMEDRIVER="$chromedriver_path"
    fi
fi
exec cargo test --lib --target wasm32-unknown-unknown --no-default-features --features text,webgpu "$@"

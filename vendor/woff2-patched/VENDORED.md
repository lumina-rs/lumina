# Vendored: woff2-patched 0.4.0

Vendored from crates.io `woff2-patched = "0.4.0"` (Apache-2.0, LICENSE
alongside; a fork of Cimpress-MCP/woff2-rs) with one modification:

**`src/glyf_decoder/mod.rs` — overlapSimpleBitmap length fix.** The
transformed-glyf decoder sized the optional `overlapSimpleBitmap` with the
same 4-byte-padded formula as `bboxBitmap`, but the WOFF2 spec defines its
length as exactly `(numGlyphs + 7) >> 3` bytes with no padding. The
over-read made every Google Fonts slice that sets the overlap flag (the
build served to desktop Chrome UAs — 92 of 101 Noto Sans SC slices at the
time of the fix) fail with `Invalid("Stream truncated")`.

Verified against all 101 desktop-variant and the mobile-variant Noto Sans
SC slices plus JP/Arabic/Roboto samples; regression fixture:
`tests/fixtures/fonts/noto-sans-sc-overlap-subset.woff2`.

Upstream is dormant (last release 2022) — this fix is worth offering
upstream if it wakes; until then the vendored copy is the source of truth
and version bumps of the registry crate must not silently replace it.

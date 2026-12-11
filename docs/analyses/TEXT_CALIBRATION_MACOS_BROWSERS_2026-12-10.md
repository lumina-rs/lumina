# Lumina's text beside Chrome, Firefox and Safari on macOS — 2026-12-10

How far lumina's text — after the macOS hinting rule, linear-target coverage correction and
`GlyphDilation::ByInkAndSize` — sits from all three desktop browser engines on macOS: Chrome,
Firefox and Safari (WebKit). The follow-up to `TEXT_CALIBRATION_MACOS_2026-11-13.md`, which
measured Chrome and Core Text before those changes landed. Point-in-time: the numbers describe
this machine, these versions and this tree, and this file is not updated as they change.

## What was added to the job

- **Firefox canvas reference** (`tests/text_calibration/browser.rs`): launches headless Firefox
  against the same loopback calibration page, forcing `1x` and `2x` via a temporary profile's
  `user_pref("layout.css.devPixelsPerPx", "1.0" | "2.0")`.
- **Safari / WebKit canvas reference** (`scripts/text_reference_webkit.swift` +
  `tests/text_calibration/browser.rs`): opens the same loopback page in an offscreen `WKWebView`
  (system `WebKit.framework`, the engine Safari renders pages with). Because WebKit does not
  implement `FontFaceDescriptors.variationSettings`, the page falls back to setting CSS
  `font-variation-settings` and `font-optical-sizing: none` on a connected `<canvas>` when a face
  pins variable-font axes.
- **Density honesty for WebKit:** `WKWebView` inherits its backing scale factor from the host
  display and has no public override to force `1x` on a `2x`-only Retina display. The page reports
  the mismatch as unavailable rather than scaling a `1x` canvas on a `2x` page, so `2x` measures
  and `1x` is recorded as not measured.

## The machine

A MacBook Air (Apple M4), macOS 27.2, built-in display at 2x; lumina's side on Metal.
Google Chrome 158.0.8127.108, Mozilla Firefox 162.0, Safari 27.2 (`AppleWebKit/605.1.15`).
`AppleFontSmoothing` is unset. Lumina's text stack is cosmic-text 0.19.0 and swash 0.2.10.

## Results

All stills (144 per density: 3 faces × 6 sizes × 4 colour pairs × 2 texts) and 4 subpixel glides
per density. Lumina's gamma and linear targets agree to within 0.001 on every cell, so gamma
rows stand for both.

### 1. Firefox on macOS matches Chrome at both 1x and 2x

Firefox 162.0 against HeadlessChrome 158.0:

| density | weight (range) | density | similarity | width | offset x | offset y |
|---|---|---|---|---|---|---|
| 1x | 1.000 (0.996–1.003) | 1.000 | 0.996 | 1.000 | 0.03 px | 0.00 px |
| 2x | 1.000 (0.995–1.004) | 1.000 | 0.991 | 1.000 | 0.07 px | 0.00 px |

By colour pair (black on white / grey on white / light on dark / white on black): `1.000` on all
four at both 1x and 2x. Motion tracking and flicker match Chrome as well (0.01–0.05 px along,
0.29 px across, 0.0–0.4% flicker).

### 2. Safari / WebKit on macOS is Core Text smoothed

Safari 27.2 (`AppleWebKit/605.1.15`) against Core Text smoothed at 2x, broken down by face:

| face | weight | similarity | width | offset x | offset y |
|---|---|---|---|---|---|
| Inter 400 | 1.000 | 1.000 | 1.000 | 0.00 px | 0.00 px |
| Inter 700 | 1.000 | 1.000 | 1.000 | 0.00 px | 0.00 px |
| .SF NS 400 | 1.000 | 0.406 | 0.958 | 0.24 px | 0.02 px |

On Inter (both weights), Safari's 2D canvas is pixel-identical to Core Text smoothed (`weight`
1.000, `similarity` 1.000, `offset` 0.00 px). On `.SF NS`, weight is still 1.000, while Safari
lays the line 4.4% wider than Core Text's default tracking once `font-optical-sizing: none` is set.
In motion, Safari matches Core Text identically (0.0% flicker, 0.07–0.10 px along, 0.52 px across
from whole-pixel vertical quantization).

### 3. Lumina's macOS profile (`ByInkAndSize`) matches all three browsers

Lumina's unhinted dilated raster lane (gamma and linear targets) against each browser reference:

| reference | weight (range) | BoW | GoW | LoD | WoB | density | similarity (Inter) |
|---|---|---|---|---|---|---|---|
| 1x Chrome 158 | 1.005 (0.873–1.101) | 1.021 | 1.011 | 0.958 | 1.031 | 0.974 | 0.977 (all) |
| 1x Firefox 162 | 1.005 (0.875–1.103) | 1.022 | 1.011 | 0.958 | 1.031 | 0.974 | 0.974 (all) |
| 2x Chrome 158 | 1.010 (0.954–1.068) | 1.015 | 1.023 | 0.995 | 1.005 | 0.990 | 0.991 (all) |
| 2x Firefox 162 | 1.009 (0.953–1.065) | 1.015 | 1.023 | 0.995 | 1.005 | 0.991 | 0.984 |
| 2x Safari 27.2 | 1.002 (0.998–1.007) | 1.003 | 1.002 | 1.002 | 1.002 | 1.000 | 0.935–0.943 |

Lumina's dilated SDF lane tracks the same weights (1.003 at 1x against Chrome/Firefox, 1.011 at 2x
against Chrome/Firefox, 1.004 with range 0.999–1.014 at 2x against Safari). Against Safari at 2x,
lumina's Core-Graphics-derived dilation sits within 0.7% on every still — tighter than Chrome and
Firefox themselves sit against Safari (0.941–1.051).

### 4. DOM parity and CSS font-smoothing detection

One-off checks alongside the job (Inter 400, 14 px, white on black):

- **WebKit / Safari (2x):** DOM default ink mass (`1809.10`) is identical to `<canvas>` (`1809.10`).
  Setting `-webkit-font-smoothing: antialiased` drops DOM ink mass to `1385.87` (matching
  unsmoothed Core Text and Chrome/Firefox's antialiased mode), while `<canvas>` itself ignores the
  CSS property. Computed style on a canvas inside an antialiased container reports
  `-webkit-font-smoothing: "antialiased"`, `-moz-osx-font-smoothing: ""`.
- **Firefox (1x and 2x):** DOM default ink mass at 1x (`489.54`) equals Firefox and Chrome
  `<canvas>` (`489.54`). Setting `-moz-osx-font-smoothing: grayscale` (or `-webkit-font-smoothing:
  antialiased`, which Firefox aliases to it) drops both DOM and `<canvas>` to unsmoothed weight
  (`353.42` at 1x, `1385.83` at 2x). Computed style reports `"grayscale"` for both properties.
- **Lumina's web detection (`platform::host_is_macos` + `web::font_smoothing` +
  `GlyphDilation::on_a_page`):** both Firefox 162 and Safari 27.2 report
  `navigator.platform === "MacIntel"` and `maxTouchPoints === 0`, so both take macOS defaults
  (`ByInkAndSize` + `SmallWholeSizes`) on an untouched page and switch to `Undilated` when the
  page sets `-webkit-font-smoothing: antialiased` or `-moz-osx-font-smoothing: grayscale`. No
  engine adjustment is needed for either browser on macOS.

## Not measured

- Safari at 1x on a 1x display (this machine has only its 2x built-in panel).
- Windows (DirectWrite, Chrome, Edge, Firefox) and Linux Firefox.
- iOS and iPadOS Safari.

# Lumina's text beside Core Text and Mobile Safari on iOS and iPadOS — 2026-12-21

How far lumina's text sits from native Core Text and Mobile Safari (WebKit) on iPadOS (2x) and
iOS (3x). Completes the platform calibration series begun with `TEXT_CALIBRATION_2026-11-12.md`
(Linux), `TEXT_CALIBRATION_MACOS_2026-11-13.md` / `TEXT_CALIBRATION_MACOS_BROWSERS_2026-12-10.md`
(macOS), and `TEXT_CALIBRATION_WINDOWS_2026-12-10.md` (Windows). Point-in-time: the numbers
describe these simulator runtimes and this tree.

## What was added to the job

- **WOFF2 decompression for bundled Inter (`tests/text_calibration/plan.rs`, `specimen.rs`):**
  decompresses `fonts/Inter-Regular.woff2` and `fonts/Inter-Bold.woff2` via `wuff::decompress_woff2`
  into a scratch `.ttf` directory so native reference scripts and browsers rasterize the exact same
  outlines after `fonts/` moved to WOFF2.
- **iOS Core Text reference (`scripts/text_reference_ios_coretext.sh` + `scripts/text_reference_coretext.swift`):**
  cross-compiles `text_reference_coretext.swift` against the `iphonesimulator` SDK and runs it
  inside a booted iOS Simulator via `xcrun simctl spawn` for both `smoothed` and `unsmoothed` modes
  and for `.SF UI` (`SFUI.ttf`) discovery.
- **iOS / iPadOS Mobile Safari reference (`tests/text_calibration/browser.rs`):**
  opens the loopback calibration page in Mobile Safari on a booted iPad (2x) and iPhone (3x)
  Simulator via `xcrun simctl openurl`.
- **Opt-in iOS run mode (`LUMINA_TEXT_CALIBRATION_IOS=1`):** measures `[2, 3]` scales against
  Mobile Safari 27.0 and iOS 27.0 Core Text (`smoothed` and `unsmoothed`).

## The environment

Apple Silicon MacBook Air (Apple M4, Metal) running Xcode 27.1 iOS 27.0 Simulator runtimes:
- **iPadOS 27.0 (2x):** iPad Pro 13-inch (M5) Simulator — Mobile Safari 27.0
  (`Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 Version/27.0 Safari/605.1.15`,
  `navigator.platform = "MacIntel"`, `maxTouchPoints = 5`, `devicePixelRatio = 2`,
  `-webkit-font-smoothing = "auto"`).
- **iOS 27.0 (3x):** iPhone 18 Pro Simulator — Mobile Safari 27.0
  (`navigator.platform = "iPhone"`, `maxTouchPoints = 5`, `devicePixelRatio = 3`,
  `-webkit-font-smoothing = "auto"`).
- **Faces:** `Inter 400`, `Inter 700`, and iOS's system face `.SF UI 400` (`SFUI.ttf`, pinned to
  its default variation axes `wdth=100`, `opsz=28`, `GRAD=400`).

## Results

All 144 stills per density (3 faces × 6 sizes × 4 colour pairs × 2 texts) and 4 subpixel glides per
density. Lumina's gamma and linear targets agree to within `0.001` on every cell, so gamma rows
stand for both.

### 1. iOS and iPadOS Core Text ignore font smoothing completely

`Core Text on iOS 27.0, smoothed` against `Core Text on iOS 27.0, unsmoothed`:

| density | weight (range) | density | similarity | width | offset x | offset y |
|---|---|---|---|---|---|---|
| 2x (iPad) | 1.000 (1.000–1.000) | 1.000 | 1.000 | 1.000 | 0.00 px | 0.00 px |
| 3x (iPhone) | 1.000 (1.000–1.000) | 1.000 | 1.000 | 1.000 | 0.00 px | 0.00 px |

`CGContext.setShouldSmoothFonts(true)` is a no-op on iOS and iPadOS (`0/255` max pixel difference
against `false` across all sizes and inks), and iOS Core Text matches macOS Core Text *unsmoothed*
to `1.0000`. A `UILabel` probe on `SFUI.ttf` likewise showed identical ink ratio for black-on-white
and white-on-black (no ink-luminance-dependent dilation).

### 2. Mobile Safari 27.0 matches unsmoothed iOS Core Text at both 2x and 3x

Mobile Safari 27.0 (`AppleWebKit/605.1.15`) against iOS 27.0 Core Text:

| density | weight (range) | BoW | GoW | LoD | WoB | density | offset y |
|---|---|---|---|---|---|---|---|
| 2x (iPad) | 1.000 (0.995–1.004) | 1.000 | 0.997 | 1.002 | 1.000 | 1.000 | 0.01 px |
| 3x (iPhone) | 1.000 (0.997–1.003) | 1.000 | 0.998 | 1.001 | 1.000 | 1.000 | 0.01 px |

Even on iPadOS where Mobile Safari reports `navigator.platform = "MacIntel"` and
`-webkit-font-smoothing = "auto"`, text is **undilated** (`BoW == WoB` to 0.0). Lumina's existing
`names_macos` touch-point check (`touch_points <= 1`) already keeps `GlyphDilation::Undilated` on
iOS and iPadOS browsers — applying macOS's `GlyphDilation::ByInkAndSize` on iOS/iPadOS would make
text 14%–43% too heavy at 2x and 12%–28% too heavy at 3x.

### 3. Unhinted raster matches iOS/iPadOS Core Text and Mobile Safari; hinted adds drift

Lumina lanes against Mobile Safari 27.0 / iOS 27.0 Core Text:

| density & reference | lane | weight (range) | density | similarity | offset y |
|---|---|---|---|---|---|
| 2x vs Mobile Safari | raster (hinted) | 1.022 (0.990–1.060) | 1.010 | 0.676 | 0.32 px |
| 2x vs Mobile Safari | **raster unhinted** | **1.004 (0.999–1.009)** | **1.001** | **0.725** | **0.02 px** |
| 2x vs Mobile Safari | SDF | 1.007 (0.999–1.016) | 0.988 | 0.687 | 0.35 px |
| 2x vs iOS Core Text | **raster unhinted** | **1.003 (0.996–1.013)** | **1.001** | **0.747** | **0.01 px** |
| 3x vs Mobile Safari | raster (hinted) | 1.003 (0.985–1.025) | 1.004 | 0.654 | 0.21 px |
| 3x vs Mobile Safari | **raster unhinted** | **1.002 (0.999–1.005)** | **0.999** | **0.681** | **0.02 px** |
| 3x vs Mobile Safari | SDF | 1.003 (0.999–1.007) | 0.992 | 0.647 | 0.32 px |
| 3x vs iOS Core Text | **raster unhinted** | **1.002 (0.996–1.006)** | **0.999** | **0.705** | **0.02 px** |

In motion (13 px and 20 px glides at 2x and 3x), lumina's unhinted raster lane has `0.0%` flicker
and `0.09 px` along / `0.29 px` across tracking (tighter across-line tracking than Core Text's
`0.52 px` whole-pixel quantization), and lumina's SDF lane has `0.0–0.2%` flicker and `0.01 px`
tracking.

## Decision & change applied

- **`GlyphDilation::platform()` unchanged (`Undilated` on iOS/iPadOS):** stays keyed on
  `platform::host_is_macos()`.
- **`GlyphHinting::platform()` broadened to Apple platforms (`host_is_apple()`):** returns
  `GlyphHinting::SmallWholeSizes` on macOS, iOS, and iPadOS (native and browsers). At 2x and 3x,
  all reading sizes (≥ 10 pt → ≥ 20/30 device px/em) draw unhinted, eliminating the +2.2%–4.9%
  weight bias and 0.21–0.32 px vertical baseline shift that `Hinted` produced on iOS/iPadOS.

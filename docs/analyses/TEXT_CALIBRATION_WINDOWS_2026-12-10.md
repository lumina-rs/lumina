# Lumina's text beside Windows's and a browser's — 2026-12-10

How far lumina's text sits from the text DirectWrite and a browser on Windows draw, in numbers,
with the linear-target blend correction (`8218fa72`) already in place. The sibling of
`TEXT_CALIBRATION_2026-11-12.md` (Linux) and `TEXT_CALIBRATION_MACOS_2026-11-13.md` (macOS),
which explain the job, specimens and scores; this file records what Windows adds and measures.
Measured on one machine with `tests/text_calibration.rs` at `458e8b9d` plus the branch that adds
the DirectWrite reference and Windows Chrome discovery. Point-in-time: the numbers describe this
machine, these versions and this tree, and this file is not updated as they change.

## What was added to the job

- **A DirectWrite reference**, `scripts/text_reference_dwrite.ps1`: PowerShell compiling an inline
  C# helper against built-in DirectWrite (`dwrite.dll`), Direct2D (`d2d1.dll`) and WIC
  (`windowscodecs.dll`) with nothing linked into lumina. It loads only the manifest's font files
  into a custom `IDWriteFontCollection1`, confirms every requested family is present so DirectWrite
  cannot silently fall back, draws into an opaque 32bpp sRGB WIC bitmap (`GUID_WICPixelFormat32bppBGR`,
  `D2D1_ALPHA_MODE_IGNORE`) at `96 * scale` DPI with the primary monitor's rendering parameters,
  and runs twice: ClearType (`cleartype`) and grayscale (`grayscale`).
- **A desktop face for Windows**: `Segoe UI` (`segoeui.ttf`, static, weight 400), resolved from
  Windows's interface message font (`SystemFonts.MessageBoxFont`) through DirectWrite's system font
  collection. Unlike macOS's `.SF NS`, `segoeui.ttf` is a single static face with no variable axes
  or tracking table, so all renderers draw the same outlines natively.
- **Windows Chrome discovery** in `tests/common/browser.rs`, checking standard Windows Chrome
  install paths and `chrome.exe` on `PATH` when `LUMINA_CHROME` is unset.

## Method, where it differs from Linux and macOS

**Specimens.** The same 144 stills and four glides per density. The third face is `Segoe UI 400`.

**Lumina's lanes.** The six undilated lanes (hinted raster, unhinted raster, SDF × gamma and linear
targets). `GlyphDilation::platform()` is `Undilated` on Windows, so no dilated lanes are drawn.
Unlike the 2026-11-12 and 2026-11-13 runs, lumina's linear lanes here include the paper-aware
sRGB-matched blend correction (`math::text_blend`).

**References.**

- *Browser*: headless Chrome (`--disable-gpu`) on an opaque 2D canvas. On Windows Chrome draws with
  ClearType LCD subpixel antialiasing at both 1x and 2x (214k coloured pixels at 1x, 334k at 2x).
- *DirectWrite, cleartype*: `D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE`, the default for opaque Windows
  surfaces (225k coloured pixels at 1x, 481k at 2x).
- *DirectWrite, grayscale*: `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE`, used on transparent layers and
  when ClearType is disabled (0 coloured pixels).

## The machine

A Windows 11 26H2 workstation (build 26300.10248), NVIDIA GeForce RTX 5090 on Vulkan for lumina's
side. Google Chrome 158.0.8127.108 (`HeadlessChrome/158.0.0.0`). DirectWrite default and primary
monitor rendering parameters are stock Windows defaults: `gamma = 1.8`, `enhancedContrast = 0.5`,
`grayscaleEnhancedContrast = 1.0`, `clearTypeLevel = 1.0`, `pixelGeometry = RGB`,
`renderingMode = DEFAULT`. Lumina's text stack is cosmic-text 0.19.0 and swash 0.2.10. The job took
115 seconds after the build (3m12s cold).

## Results

"Chrome" is the browser reference. Gamma and linear lanes agree to within `0.001` everywhere
(finding 2), so tables below show the gamma lane unless noted. Tables by size are means over all
three faces and both texts unless a face is named.

### 1. Hinted raster matches DirectWrite's and Chrome's shapes at both 1x and 2x

Every still (144), means; offsets in device px:

| 1x against DirectWrite ClearType | weight | density | similarity | width | offset x | offset y |
|---|---|---|---|---|---|---|
| lumina raster, hinted | 0.950 (0.808–1.136) | 1.036 | 0.973 | 0.998 | 0.03 | 0.00 |
| lumina raster, unhinted | 0.930 (0.750–1.126) | 1.013 | 0.909 | 0.998 | 0.03 | 0.17 |
| lumina SDF | 0.938 (0.758–1.140) | 0.982 | 0.906 | 0.998 | 0.02 | 0.21 |
| Chrome | 1.042 (0.956–1.117) | 1.027 | 0.989 | 1.000 | 0.05 | 0.00 |
| DirectWrite grayscale | 1.029 (0.969–1.109) | 1.078 | 0.981 | 0.997 | 0.03 | 0.01 |

| 2x against DirectWrite ClearType | weight | density | similarity | width | offset x | offset y |
|---|---|---|---|---|---|---|
| lumina raster, hinted | 0.972 (0.879–1.087) | 1.022 | 0.985 | 0.999 | 0.02 | 0.00 |
| lumina raster, unhinted | 0.965 (0.863–1.095) | 1.014 | 0.929 | 0.999 | 0.02 | 0.19 |
| lumina SDF | 0.968 (0.868–1.098) | 1.002 | 0.935 | 1.000 | 0.01 | 0.22 |
| Chrome | 1.025 (0.977–1.079) | 1.011 | 0.991 | 1.000 | 0.06 | 0.00 |
| DirectWrite grayscale | 1.013 (0.979–1.072) | 1.044 | 0.964 | 0.998 | 0.14 | 0.00 |

Unlike macOS Core Text (which stops fitting above 18 device px per em) and Linux FreeType slight
hinting (which ignores TrueType instructions at 13 px 1x), DirectWrite executes TrueType vertical
hinting instructions at both 1x and 2x. Inter 400 at 13 px 1x draws 14 total rows (8-row lowercase
body) in DirectWrite ClearType, DirectWrite grayscale, Chrome and lumina's hinted lane alike; the
unhinted lane drops to 13 rows (`similarity = 0.665`, `offset y = −0.49 px`). At 2x, hinted stays
ahead at every size (`similarity = 0.982–0.986`, `offset y = 0.00 px` vs unhinted `0.876–0.966`,
`offset y = 0.19 px`).

All three faces agree closely with DirectWrite ClearType (hinted raster):

| face | 1x weight | 1x similarity | 1x width | 2x weight | 2x similarity | 2x width |
|---|---|---|---|---|---|---|
| Inter 400 | 0.941 | 0.972 | 0.998 | 0.968 | 0.985 | 0.999 |
| Inter 700 | 0.960 | 0.983 | 0.999 | 0.977 | 0.988 | 0.999 |
| Segoe UI 400 | 0.949 | 0.964 | 0.997 | 0.970 | 0.982 | 0.999 |

### 2. The linear-target blend correction matches the gamma target on Windows

Across all 144 stills at both 1x and 2x, every linear lane agrees with its gamma counterpart to
within `0.001` in weight and similarity, and motion flicker on the linear raster lane is `0.1–0.2%`
at 1x and `0.1%` at 2x (matching the gamma lane's `0.0–0.1%`).

### 3. DirectWrite's gamma 1.8 + enhanced contrast tilts weight by ink polarity

Hinted raster weight by colour pair (means over all sizes and faces):

| 1x | black on white | grey on white | light on dark | white on black |
|---|---|---|---|---|
| vs DirectWrite ClearType | 1.068 | 0.940 | 0.919 | 0.873 |
| vs DirectWrite grayscale | 1.009 | 0.899 | 0.916 | 0.869 |
| vs Chrome | 1.015 | 0.966 | 0.854 | 0.821 |

| 2x | black on white | grey on white | light on dark | white on black |
|---|---|---|---|---|
| vs DirectWrite ClearType | 1.036 | 0.967 | 0.956 | 0.927 |
| vs DirectWrite grayscale | 1.006 | 0.948 | 0.955 | 0.928 |
| vs Chrome | 1.008 | 0.982 | 0.913 | 0.890 |

By size against DirectWrite ClearType:

| 1x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 1.100 | 1.077 | 1.066 | 1.070 | 1.060 | 1.038 |
| grey on white | 0.925 | 0.927 | 0.926 | 0.944 | 0.948 | 0.969 |
| light on dark | 0.898 | 0.904 | 0.904 | 0.924 | 0.929 | 0.958 |
| white on black | 0.838 | 0.851 | 0.853 | 0.878 | 0.886 | 0.930 |

| 2x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 1.049 | 1.045 | 1.039 | 1.038 | 1.028 | 1.019 |
| grey on white | 0.951 | 0.962 | 0.962 | 0.969 | 0.974 | 0.984 |
| light on dark | 0.934 | 0.949 | 0.950 | 0.958 | 0.965 | 0.978 |
| white on black | 0.896 | 0.916 | 0.919 | 0.930 | 0.942 | 0.963 |

Against Chrome at 1x, white on black runs from `0.776` (11 px) to `0.895` (32 px), and light on
dark from `0.816` to `0.917`; at 2x, white on black runs from `0.852` to `0.926`.

Notice that 32 px at 1x and 16 px at 2x (both 32 device px per em) match to three decimal places in
all four rows against both DirectWrite ClearType (`1.038`, `0.969`, `0.958`, `0.930`) and Chrome
(`1.010`, `0.984`, `0.917`, `0.895`). The difference shrinks strictly with device px per em because
it is a per-pixel coverage blend effect, not geometric outline dilation (unlike macOS font
smoothing, which stayed +12% even at 64 device px per em).

A one-off DirectWrite probe outside the job (Inter 400, 14 px, 1x, `Hamburgefonstiv`, varying
`CreateCustomRenderingParams`) isolated the two components of DirectWrite's blend policy against
raw encoded-sRGB blending (`gamma = 1.0, enhancedContrast = 0.0`):

- **Gamma 1.8 blending alone** (`gamma = 1.8, enhancedContrast = 0.0`, ClearType) moves black on
  white to `0.821`, grey on white to `0.985`, light on dark to `1.104` and white on black to
  `1.178`.
- **Enhanced contrast** boosts dark-ink coverage and leaves light inks untouched. ClearType's
  `enhancedContrast = 0.5` lifts black on white from `0.821` to `0.910` and grey on white from
  `0.985` to `1.074` (`light = 1.104`, `white = 1.178`). Grayscale's `grayscaleEnhancedContrast = 1.0`
  (double ClearType's) lifts black on white all the way back to `0.995` of raw sRGB and grey on
  white to `1.168`, while keeping light on dark (`1.138`) and white on black (`1.222`) heavy.

This explains why lumina's encoded-sRGB blend already matches DirectWrite grayscale (`1.009` /
`1.006`) and Chrome (`1.015` / `1.008`) on black-on-white text, sits slightly heavier than
DirectWrite ClearType on black on white (`1.068` / `1.036`), and sits lighter than all three
references on dark-mode text (`0.87` at 1x, `0.93` at 2x against DirectWrite; `0.82` / `0.89`
against Chrome).

### 4. Windows's own references disagree by 4 to 10%

Weight of Chrome and DirectWrite grayscale over DirectWrite ClearType:

| 1x | black on white | grey on white | light on dark | white on black |
|---|---|---|---|---|
| Chrome / DirectWrite ClearType | 1.052 (1.028–1.072) | 0.973 (0.965–0.985) | 1.078 (1.045–1.101) | 1.064 (1.039–1.080) |
| DirectWrite grayscale / ClearType | 1.059 (1.032–1.083) | 1.047 (1.030–1.062) | 1.004 (0.993–1.013) | 1.005 (0.995–1.012) |

| 2x | black on white | grey on white | light on dark | white on black |
|---|---|---|---|---|
| Chrome / DirectWrite ClearType | 1.028 (1.012–1.043) | 0.985 (0.981–0.992) | 1.047 (1.035–1.063) | 1.042 (1.032–1.052) |
| DirectWrite grayscale / ClearType | 1.030 (1.014–1.047) | 1.021 (1.008–1.034) | 1.000 (0.994–1.010) | 0.999 (0.993–1.008) |

Chrome applies stronger dark-ink contrast than DirectWrite ClearType (matching DirectWrite
grayscale and lumina on black on white), less boost on mid-grey, and a heavier curve on light ink
(4–10% heavier than DirectWrite itself, similar to Chromium's +4–7% light-ink excess over Pango on
Linux).

### 5. Distance-field text and motion

The SDF lane weighs within 1% of unhinted raster at every size (`0.938` vs `0.930` at 1x and
`0.968` vs `0.965` at 2x against DirectWrite ClearType), with the same slight softness at small 1x
sizes (density `0.957` at 11 px 1x vs DirectWrite ClearType, `1.002` at 2x).

In motion (Inter 400, black on white, 13 and 20 px):

| | 1x along: flicker / tracking | 1x across: flicker / tracking | 2x along: flicker / tracking | 2x across: flicker / tracking |
|---|---|---|---|---|
| lumina raster (gamma / linear) | 0.0–0.2% / 0.09–0.12 px | 0.0% / 0.29 px | 0.0–0.1% / 0.09 px | 0.0% / 0.29 px |
| lumina SDF (gamma / linear) | 0.2–0.6% / 0.02–0.05 px | 0.5–0.6% / 0.02–0.03 px | 0.1–0.2% / 0.01 px | 0.2–0.3% / 0.01–0.02 px |
| Chrome | 0.1–0.2% / 0.03–0.06 px | 0.0% / 0.29 px | 0.1% / 0.02–0.03 px | 0.0% / 0.29 px |
| DirectWrite ClearType | 0.0–0.1% / 0.02–0.05 px | 0.0% / 0.29 px | 0.0–0.1% / 0.02–0.03 px | 0.0% / 0.29 px |
| DirectWrite grayscale | 0.3–0.9% / 0.03–0.06 px | 0.0% / 0.29 px | 0.1–0.2% / 0.06–0.08 px | 0.0% / 0.29 px |

All native renderers snap vertically to whole device rows (`0.29 px`), as lumina's raster lanes do.
DirectWrite grayscale's non-linear gamma+contrast blend produces `0.9%` flicker along the line at
13 px 1x, and at 2x shifts `0.14 px` horizontally relative to DirectWrite ClearType and lumina
(coarse horizontal positioning in grayscale mode, `tracking = 0.06–0.08 px` vs ClearType's
`0.02–0.03 px`).

## What this suggests for Windows calibration

These are readings of the numbers, not decisions.

1. **Hinting needs no change on Windows.** `GlyphHinting::platform()` is already `Hinted` on
   Windows, matching DirectWrite and Chrome to `SSIM 0.973` (1x) / `0.985` (2x) and `0.00 px`
   vertical offset at both densities.
2. **Outline dilation is not the Windows mechanism.** DirectWrite does not dilate glyph outlines;
   `GlyphDilation::platform()` should stay `Undilated` on Windows.
3. **The only real gap is polarity-dependent blend weight, mostly in dark mode.** Light-mode black
   on white already matches DirectWrite grayscale (`1.006–1.009`) and Chrome (`1.008–1.015`). Dark-
   mode white on black is `13%` light at 1x (`7%` at 2x) against DirectWrite and `18%` (`11%`)
   against Chrome, peaking at `16%` / `22%` at 11 px 1x.
4. **Closing that gap would be a per-pixel coverage blend profile (`gamma = 1.8` + DirectWrite
   `enhancedContrast`), not a rasterizer or atlas change.** Lumina's glyph shaders already know
   `coverage`, `ink` and `paper` (`math::text_blend`, `shaders/common.wgsl`). Because ClearType
   (`enhancedContrast = 0.5`), grayscale (`1.0`) and Chrome disagree by 5–8% on dark ink and 4–8%
   on light ink, a Windows profile would have to pick a target (DirectWrite grayscale is the
   natural grayscale reference: keeps black on white at `1.00` while lifting light-on-dark and
   white-on-black by `+10–19%`), at the cost of a small amount of motion flicker on light-on-dark
   text and platform-specific shader blend curves. Leaving Windows on encoded sRGB (`gamma = 1.0`)
   is the alternative: matches Linux, matches Windows light-mode text to ~1%, and stays 7–13% light
   against DirectWrite in dark mode.

## Not measured

- **Windows 11's variable system font (`Segoe UI Variable`, `SegUIVar.ttf`)**, which WinUI 3 uses
  with automatic optical sizing (`opsz`); cosmic-text still sets only `wght`.
- **Non-default ClearType Tuner settings** (custom monitor gamma, contrast or BGR subpixel order).
- **Firefox, Edge, and Chrome DOM text vs canvas text** on Windows.
- **Live window compositing through DWM**, fractional Windows scaling (125%, 150%, 175%), wide-gamut
  / HDR surfaces, coloured ink or paper, and lumina's clipped, vibrant and cached text paths.

## Reproducing

```powershell
$env:TEXT_CALIBRATION_DIR = "target\text_calibration"
cargo test --features testing,text-sdf --test text_calibration -- --ignored --nocapture
```

Needs Google Chrome (`LUMINA_CHROME` overrides auto-discovery) and Windows PowerShell (built in).
`target\text_calibration\index.html` shows every renderer's cells side by side, and `scores.tsv`
holds every still against every reference.

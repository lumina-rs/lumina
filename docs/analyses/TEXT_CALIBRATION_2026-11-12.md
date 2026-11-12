# Lumina's text beside Linux's and a browser's — 2026-11-12

How far lumina's text sits from the text a Linux desktop and a browser draw, in numbers, before
anything is tuned. Measured on one machine with the text calibration job
(`tests/text_calibration.rs`) at `99f6af5f` plus the branch that adds the job. Point-in-time: the
numbers describe this machine, these library versions and this tree, and this file is not updated
as they change. macOS and Windows are not measured here; the job is built so each adds its own
reference and reuses the scoring.

## Why

Lumina's raster glyphs are swash's coverage mask times the text colour
(`src/backend/shaders/text.wgsl`, `glyph_coverage`). Nothing adjusts them by ink colour or size,
and the only thing that changes their weight is the space the target blends in: encoded bytes on
a gamma target (lumina-ui's default), linear light on a linear one (lumina's default). The
distance-field lane is uncalibrated in the same way. Whether that text holds up beside a
platform's own had never been measured, so any correction would have been tuned by eye.

## Method

Every renderer draws the same lines from the same font files, and each lumina lane is scored
against each reference. References are scored against each other as well, which says how far
apart the platform's own renderers stand: a gap smaller than that is not a gap.

**Specimens.** 144 stills per pixel density: the word `Hamburgefonstiv` and the sentence
`The five boxing wizards jump quickly`, in Inter 400 and Inter 700 (the face lumina bundles) and
Noto Sans 400 (what fontconfig resolves `sans-serif` to here), at 11, 13, 14, 16, 20 and 32
logical px, in four ink-on-paper pairs: black on white, grey `#767676` on white, light `#c8c8c8`
on dark `#202020`, white on black. Plus the word in Inter 400 at 13 and 20 px, black on white,
moved one device pixel in eighths along its line and across it. All at 1x and 2x.

**Lumina's lanes.** Raster glyphs hinted (the default), raster glyphs unhinted
(`GlyphHinting::Unhinted`) and distance-field glyphs (`text-sdf`), each on an `Rgba8Unorm` target
(gamma) and an `Rgba8UnormSrgb` target (linear), drawn headless through
`Compositor::queue_positioned_text`, the path view text takes.

**References.** Both run outside the test process and link nothing into lumina:

- *Browser*: a page draws each specimen on an opaque 2D canvas and posts the pixels back, in
  headless Chromium started at the sheet's device scale factor with software raster
  (`--disable-gpu`). Before the job was written, canvas text was compared with a screenshot of
  the same line as DOM text (Inter 400, 14 px, black on white, 1x and 2x): the ink was
  byte-identical. That check is not part of the job.
- *Pango + cairo*: `scripts/text_reference_pango.py`, the stack GTK applications draw with, over
  FreeType. Hinting is whatever fontconfig gives each face (slight, for all three). It is drawn
  twice, with grayscale and with LCD-subpixel antialiasing, because that choice lives in the
  desktop's settings and not in fontconfig. Hint metrics are off, as in GTK 4.

**Scores** (`lumina::testing::text_calibration`). A render is read as ink per pixel: how far each
pixel sits from the paper colour toward the ink colour, on the encoded bytes a display is sent.
Two renders are overlaid by whole pixels, then:

| Score | Meaning |
|---|---|
| weight | ink on the lane ÷ ink on the reference; below 1 the lane's text is lighter |
| density | `Σa²/Σa` of the lane ÷ the reference's; below 1 its strokes are softer |
| similarity | mean SSIM over 8×8 windows that hold ink |
| width | the width the lane's line runs ÷ the reference's |
| offset | the fraction of a pixel left between the two, by least-squares registration |
| flicker | a moving line's heaviest step less its lightest, over its mean |
| tracking | RMS of how far a moving line is from where it was asked to be, in px |

Tracking reads 0.29 for a renderer that snaps to whole pixels and about 0.09 for one that places
to quarter pixels.

## The machine

A Linux workstation: CachyOS (kernel 7.3.4), NVIDIA GeForce RTX 5090 on Vulkan for lumina's
side. FreeType 2.15.0 with `FREETYPE_PROPERTIES` unset (stem darkening at FreeType's default),
fontconfig 2.18.3, Pango 1.58.2, cairo 1.18.6, Chromium 156.0.8078.79. Lumina's text stack is
cosmic-text 0.19.0 and swash 0.2.10. The desktop is KDE Plasma on Wayland at a 1.7 scale, set to
slight hinting and RGB subpixel antialiasing (`Xft.hintstyle: hintslight`, `Xft.rgba: rgb`);
fontconfig itself reports slight hinting and no subpixel order. The job took about three minutes.

## Results

Full tables, every still's scores and every render are written by the job
(`TEXT_CALIBRATION_DIR`); the ones below carry the findings. "Chromium" is the browser
reference, "Pango" the grayscale one unless stated.

### 1. On a gamma target, hinted raster text already matches FreeType's

| | 1x vs Chromium | 1x vs Pango | 2x vs Chromium | 2x vs Pango |
|---|---|---|---|---|
| weight, mean | 0.996 | 1.016 | 0.990 | 1.001 |
| weight, range | 0.921–1.183 | 0.994–1.152 | 0.962–1.020 | 0.997–1.005 |
| similarity | 0.961 | 0.734 | 0.991 | 0.648 |
| width | 1.000 | 0.997 | 1.000 | 0.996 |
| offset along the line, px | 0.00 | 0.29 | 0.00 | 0.45 |

Against Pango the weight is the same for every ink and paper (1.016 at 1x, 1.001 at 2x): cairo
blends coverage on encoded bytes exactly as lumina's gamma target does, and at 2x the two
rasterizers agree to a tenth of a percent. The outliers at 1x are one case, finding 3. Without it
the 1x weight against Chromium is 0.980 (0.921–1.026) and the similarity 0.991 (lowest 0.970).

Lumina places its glyphs where Chromium does: width 1.000 and no offset along the line at
either density. Pango spaces the same glyphs differently, its lines running 0.978 to 1.031 of
Chromium's width, and that, not the rasterization, is what holds its similarity to Chromium at
0.76 (1x) and 0.65 (2x), and lumina's similarity to Pango at about the same. The cause in Pango
was not investigated.

### 2. The references differ from each other by ink luminance

Chromium's ink over Pango's, by size:

| 1x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 0.981 | 0.982 | 0.986 | 0.989 | 0.984 | 0.993 |
| grey on white | 1.024 | 1.021 | 1.021 | 1.022 | 1.011 | 1.009 |
| light on dark | 1.040 | 1.034 | 1.035 | 1.033 | 1.020 | 1.015 |
| white on black | 1.070 | 1.059 | 1.059 | 1.054 | 1.037 | 1.026 |

At 2x the same pattern at half the size: 0.992, 1.009, 1.015 and 1.026 on average. Chromium
draws dark text a little lighter and light text heavier than a plain blend on encoded bytes, more
so at small sizes. So against Chromium lumina's gamma lane reads 1.031 for black on white and
0.967 for white on black at 1x (1.008 and 0.975 at 2x): the whole of that spread is the browser's
own adjustment, since against Pango there is none.

LCD-subpixel antialiasing changes Pango's weight by 0.2% and its density to 0.917 of grayscale at
1x (0.964 at 2x), the ink its coloured fringe spreads sideways.

### 3. Inter at 13 px, 1x, is drawn a pixel taller than FreeType draws it

Hinted raster, gamma target, against Chromium, 1x, black on white:

| px | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| weight | 1.019 | 1.119 | 1.012 | 1.011 | 1.018 | 1.007 |
| similarity (all colours) | 0.993 | 0.810 | 0.988 | 0.991 | 0.990 | 0.992 |

The 13 px column is Inter alone: both weights read 1.16 to 1.18 black on white, similarity 0.72
and 0.45 px of vertical offset, while Noto Sans at 13 px reads 1.013 and 0.996. In the render the
lowercase body is 8 rows tall where Chromium and Pango both draw 7, and the ascenders stand 3
rows above it where they draw 2. The same glyphs unhinted score 1.013 and 0.960 against
Chromium, so it is the hinting: swash runs the font's own instructions, FreeType's slight
hinting does not, and at 13 px per em the two round Inter's x-height to different rows. At 2x
(26 px per em) it does not occur. Thirteen pixels is a common size for interface text, and Inter
is lumina's default face.

### 4. On a linear target the weight is off by up to a third, by ink and by size

Hinted raster, linear target, against Chromium:

| 1x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 0.681 | 0.792 | 0.732 | 0.761 | 0.810 | 0.881 |
| grey on white | 0.846 | 0.955 | 0.871 | 0.884 | 0.912 | 0.942 |
| light on dark | 1.186 | 1.273 | 1.152 | 1.135 | 1.119 | 1.072 |
| white on black | 1.228 | 1.310 | 1.187 | 1.164 | 1.144 | 1.089 |

| 2x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 0.823 | 0.853 | 0.869 | 0.881 | 0.905 | 0.942 |
| white on black | 1.127 | 1.106 | 1.103 | 1.089 | 1.072 | 1.049 |

(The 13 px column at 1x also carries finding 3.) Dark text on light paper is lighter than the
platform's, light text on dark is heavier, and both errors grow as text shrinks. What sets the
size of the error is the glyph's size in device pixels, not its logical size or the density
separately: 16 px at 2x and 32 px at 1x both read 0.881 black on white, and 11 px at 2x (0.823)
sits beside 20 px at 1x (0.810). The similarity falls with it, to 0.925 at 1x.

The linear lanes also flicker in motion, which the gamma lanes and both references do not:

| moved along the line | 13 px, 1x | 20 px, 1x | 13 px, 2x | 20 px, 2x |
|---|---|---|---|---|
| raster, gamma | 0.1% | 0.0% | 0.0% | 0.0% |
| raster, linear | 8.2% | 0.7% | 1.9% | 0.7% |
| SDF, gamma | 0.5% | 0.2% | 0.2% | 0.1% |
| SDF, linear | 7.3% | 1.5% | 1.9% | 1.3% |
| Chromium | 0.4% | 0.2% | 0.2% | 0.1% |
| Pango | 0.0% | 0.0% | 0.0% | 0.0% |

A partly covered pixel holds less encoded ink under a linear blend than its coverage, so a stem
that straddles two pixels is lighter than the same stem standing on one, and the line's ink
changes with its position.

### 5. Distance-field text weighs what unhinted raster text does, and is softer

| gamma target, vs Chromium | weight | density | similarity | vertical offset, px |
|---|---|---|---|---|
| raster unhinted, 1x | 0.975 (0.893–1.065) | 0.980 | 0.953 | 0.15 |
| SDF, 1x | 0.982 (0.902–1.073) | 0.956 | 0.934 | 0.18 |
| raster unhinted, 2x | 0.980 (0.923–1.029) | 0.992 | 0.942 | 0.24 |
| SDF, 2x | 0.984 (0.928–1.036) | 0.979 | 0.949 | 0.23 |

Both draw the outlines as designed, and their weights follow each other size by size (black on
white at 1x: unhinted 1.032, 1.043, 0.975, 0.993, 1.025, 0.984; SDF 1.047, 1.053, 0.984, 0.998,
1.031, 0.988). The distance field costs density at small sizes: 0.933 of Chromium's at 11 px and
0.940 at 14 px at 1x, 0.983 by 32 px, and 0.970 or better at 2x. Both sit a fraction of a pixel
above or below the hinted references depending on face and size (the SDF lane from −0.28 to
+0.42 px at 1x), which is hinted against unhinted outlines and was accepted on 2026-10-17. On a
linear target the SDF lane has the raster lanes' error (finding 4): 0.676 at 11 px and 0.853 at
32 px, black on white at 1x.

### 6. In motion lumina's raster text behaves as Chromium's does

| tracking, px | along, 1x | across, 1x | along, 2x | across, 2x |
|---|---|---|---|---|
| raster (both targets, hinted or not) | 0.09–0.12 | 0.29 | 0.08–0.09 | 0.29 |
| SDF | 0.02–0.05 | 0.02–0.03 | 0.01–0.02 | 0.01–0.02 |
| Chromium | 0.03–0.06 | 0.29 | 0.02 | 0.29 |
| Pango | 0.09–0.11 | 0.09 | 0.09 | 0.09 |

Lumina's raster glyphs move along the line in quarter pixels and across it in whole pixels;
Chromium moves along it more finely and across it in whole pixels too. Pango places to a quarter
pixel both ways. Distance-field text follows every fraction on both axes.

## What this suggests the calibration step needs

These are the author's readings of the numbers, not decisions.

1. **The gamma target needs no darkening on Linux.** Against FreeType through cairo it is within
   1.6% at 1x and 0.1% at 2x, for every ink. A profile for Linux that matched the browser instead
   would be a small correction by ink luminance and size, the table in finding 2: at most +7%
   (white on black, 11 px) and −2% (black on white). Whether lumina-ui on Linux should look like a
   GTK application or like a browser is a choice to make before fitting anything.
2. **The linear target needs a correction keyed to ink luminance and to device pixels per em**,
   with its sign following which of ink and paper is lighter: the table in finding 4 is its target,
   and its key is size × scale, not either alone. Dilating outlines would move the weight but not
   the flicker, which comes from the blend; a correction on coverage, as a function of the ink's
   luminance, addresses both. The shader knows the ink but not the paper under each pixel, and the
   grey-on-white row (0.85–0.96 against black-on-white's 0.68–0.88) shows the paper matters; how
   much of the error a correction that sees only the ink can remove is the first thing to work out.
3. **Hinting is a separate question from weight**, and finding 3 is a defect in its own right:
   lumina's default face at a common size is 12 to 18% heavier and a row taller than the
   platform draws it, on the target lumina-ui uses. The options (follow FreeType's slight
   hinting, hint vertically only, or leave hinting off at the sizes where the two disagree) need
   the other platforms' numbers first: CoreText does not hint at all.
4. **The distance-field lane needs the same blend correction and nothing else for weight.** Its
   softness at small sizes at 1x is a sharpness question, apart from calibration.
5. **Glyph placement needs no work against the browser.**

## Not measured

- **macOS (CoreText) and Windows (DirectWrite).** Each needs its own reference script beside
  `scripts/text_reference_pango.py` and a line in `references()`; the browser reference runs there
  as it is. No desktop face is chosen off Linux yet.
- **Other browsers.** Firefox and Safari were not run; the page is not specific to Chromium, the
  launcher is. Chromium was measured with software raster, headless, not as it draws to a window
  with GPU raster.
- **Qt**, the toolkit of this machine's own desktop, and GTK 3's rounded glyph advances. The
  Pango reference is one configuration of one toolkit.
- **Other FreeType configurations**: full or no hinting, the autohinter forced, stem darkening on.
- **Fractional densities.** This machine's own display runs at 1.7; only 1x and 2x were drawn.
- **Coloured ink or paper.** All four pairs are greys.
- **Other scripts, italics, variable fonts, emoji, and sizes under 11 px.**
- **Where a line sits in its box.** Renderers were overlaid by whole pixels before scoring, so a
  difference in vertical metrics or baseline placement does not show.
- **A second GPU.** Lumina's side was drawn on one adapter.
- **Lumina's other text paths**: the clipped path, vibrant text and text in a scroll container's
  cached layer draw through other pipelines.

## Reproducing

```sh
TEXT_CALIBRATION_DIR=target/text_calibration \
  cargo test --features testing,text-sdf --test text_calibration -- --ignored --nocapture
```

Needs a Chrome or Chromium (`LUMINA_CHROME` names one) and, for the Linux reference, python3
with python-gobject, Pango and pycairo. A reference the machine cannot run is listed as not
measured and the rest still run. `target/text_calibration/index.html` shows every renderer's
cells side by side.

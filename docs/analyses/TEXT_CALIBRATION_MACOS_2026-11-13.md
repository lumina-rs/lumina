# Lumina's text beside a Mac's and a browser's — 2026-11-13

How far lumina's text sits from the text macOS and a browser on macOS draw, in numbers, before
anything is tuned. The sibling of `TEXT_CALIBRATION_2026-11-12.md`, which measured Linux and
explains the job, the specimens and the scores; this file says only what differs. Measured on one
machine with the text calibration job (`tests/text_calibration.rs`) at `8aba20c8` plus the branch
that adds the Core Text reference. Point-in-time: the numbers describe this machine, these
versions and this tree, and this file is not updated as they change.

## What was added to the job

- **A Core Text reference**, `scripts/text_reference_coretext.swift`: Core Text and Core Graphics
  drawing into an opaque sRGB bitmap context, run as an external process like the Pango script.
  It is drawn twice, with font smoothing on and off, for the reason Pango is drawn in grayscale
  and subpixel: the choice belongs to the application, not to the machine. Everything else is the
  context's default.
- **A desktop face for macOS**: the system font, from the file Core Text names for it. It is a
  variable font, and every renderer is held to one instance of it. That is a compromise with a
  limitation behind it; see "The system face" below before reading its rows.
- **A check in lumina's lanes** that a face's file holds the family it is asked for by. Without
  it a misnamed family drew in a fallback font and was scored as if it had not.

## Method, where it differs from Linux

**Specimens.** The same 144 stills and four glides per density. The third face is the system font
(`.SF NS`, regular) in place of Noto Sans.

**References.**

- *Browser*: the same canvas page in headless Chrome, software raster.
- *Core Text, smoothed*: font smoothing on, which is Core Graphics' default. A one-off check
  outside the job drew one line (Inter 400, 16 px, black on white and white on black, 1x and 2x)
  in an AppKit view cached to a bitmap and in the script's context: the pixels were identical.
- *Core Text, unsmoothed*: font smoothing off, as an application that turns it off draws, or a
  page with `-webkit-font-smoothing: antialiased`.

Core Text does not antialias by LCD subpixels: no pixel of either reference is coloured.

## The machine

A MacBook Air (Apple M4, `Mac16,12`), macOS 27.2 (26B123), built-in display at 2x; lumina's side
on Metal. Google Chrome 154.0.8037.99, Swift 6.4. `AppleFontSmoothing` is unset. Lumina's text
stack is cosmic-text 0.19.0 and swash 0.2.10. The job took two minutes, forty seconds with the
build.

## Results

"Chrome" is the browser reference. A lane named without a target is on the gamma target. Tables
by size are means over faces and texts unless a face is named.

### 1. On a gamma target, lumina's text is Core Text's with font smoothing off

Weight against Core Text unsmoothed, every still:

| | 1x | 2x |
|---|---|---|
| raster, hinted | 0.997 (0.90–1.03) | 1.022 (0.99–1.06) |
| raster, unhinted | 0.981 (0.92–1.03) | 1.004 (1.00–1.01) |
| SDF | 0.985 (0.92–1.04) | 1.006 (1.00–1.02) |

The weight is the same for every ink and paper (hinted raster at 1x: 0.997, 0.992, 1.002, 0.997
for the four pairs): with smoothing off Core Graphics blends coverage on encoded bytes, as
lumina's gamma target does. At 2x the unhinted lane and Core Text agree to half a percent on
every still and to 0.00 px vertically. The spread at 1x is finding 4.

### 2. Font smoothing makes the Mac's default text 12 to 39% heavier

Core Text smoothed over Core Text unsmoothed:

| 1x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 1.130 | 1.120 | 1.134 | 1.130 | 1.151 | 1.150 |
| grey on white | 1.184 | 1.174 | 1.189 | 1.184 | 1.215 | 1.215 |
| light on dark | 1.240 | 1.229 | 1.246 | 1.239 | 1.282 | 1.243 |
| white on black | 1.342 | 1.330 | 1.354 | 1.342 | 1.389 | 1.242 |

| 2x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 1.152 | 1.151 | 1.151 | 1.150 | 1.150 | 1.122 |
| grey on white | 1.216 | 1.215 | 1.215 | 1.215 | 1.194 | 1.122 |
| light on dark | 1.282 | 1.281 | 1.278 | 1.243 | 1.194 | 1.122 |
| white on black | 1.355 | 1.299 | 1.278 | 1.242 | 1.194 | 1.122 |

Single stills run from 8 to 46%. Smoothing adds more to light ink than to dark, and what sets it
is again the glyph's size in device pixels: 32 px at 1x and 16 px at 2x read the same in all four
rows, as do 20 px at 1x and 11 px at 2x in three. By 64 device px per em it is 12% for every ink.
The two references otherwise draw the same glyphs in the same place (similarity 0.93 at 1x, no
offset along the line).

Chrome draws smoothed text. Its canvas over Core Text smoothed reads 0.973, 0.983, 1.051 and
0.983 for the four pairs at 1x and 0.988, 0.977, 1.009 and 0.998 at 2x, with a similarity of 0.96
(1x) and 0.93 (2x) on Inter. So on this platform the browser and the toolkit agree, and the
question Linux raised (match GTK or the browser) does not come up; smoothed or unsmoothed does.

### 3. Beside the Mac's default text, lumina's gamma text is 9 to 29% light

Hinted raster, gamma target, over Core Text smoothed:

| 1x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 0.889 | 0.911 | 0.867 | 0.858 | 0.859 | 0.890 |
| grey on white | 0.843 | 0.864 | 0.823 | 0.815 | 0.810 | 0.841 |
| light on dark | 0.816 | 0.835 | 0.794 | 0.787 | 0.775 | 0.826 |
| white on black | 0.751 | 0.769 | 0.728 | 0.725 | 0.714 | 0.824 |

Unhinted raster at 2x, which is free of finding 4:

| 2x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white | 0.876 | 0.873 | 0.873 | 0.871 | 0.872 | 0.894 |
| grey on white | 0.827 | 0.825 | 0.824 | 0.823 | 0.838 | 0.893 |
| light on dark | 0.790 | 0.788 | 0.788 | 0.809 | 0.841 | 0.895 |
| white on black | 0.746 | 0.775 | 0.787 | 0.807 | 0.840 | 0.894 |

These are finding 2 turned over: lumina's glyphs are right and unthickened. Against Chrome the
gamma lanes read about the same (0.90 black on white, 0.77 white on black at 1x).

### 4. At 1x Core Text fits small text to whole rows, and lumina's hinted lane is the closer one

Core Text is described as drawing outlines unhinted. At 2x it does. At 1x and 16 px or under it
draws the lowercase a whole number of rows tall. Inter 400, 1x, rows of the lowercase body in the
render (the outline's x-height in brackets):

| px | 13 (7.1) | 14 (7.6) | 16 (8.7) | 20 (10.9) |
|---|---|---|---|---|
| Core Text | 8 | 8 | 9 | 11 |
| lumina raster, hinted | 8 | 8 | 9 | 11 |
| lumina raster, unhinted | 7 and a part row | 7 and a part row | 8 and a part row | 11 |

The system font, which carries no hinting instructions, is fitted the same way (8 rows at 14 px
where its outline is a little over 7), so this is Core Text's doing and not the font's. How it
decides was not investigated, nor where between 16 and 20 px per em it stops. Against Core Text
unsmoothed, Inter, 1x:

| px | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| hinted: weight | 0.999 | 1.026 | 1.017 | 1.000 | 0.996 | 1.020 |
| unhinted: weight | 1.018 | 0.922 | 0.984 | 0.989 | 1.008 | 1.002 |
| hinted: similarity | 0.961 | 0.909 | 0.913 | 0.948 | 0.929 | 0.916 |
| unhinted: similarity | 0.975 | 0.849 | 0.957 | 0.949 | 0.946 | 0.961 |
| hinted: vertical offset, px | −0.06 | −0.15 | −0.12 | −0.08 | −0.03 | −0.30 |
| unhinted: vertical offset, px | −0.04 | +0.40 | +0.14 | +0.11 | −0.01 | 0.00 |

Inter at 13 px, 1x, hinted is the case the Linux analysis called a defect: a row taller than
FreeType draws it. Core Text draws that same extra row, and there the unhinted lane is the one
that is off (8% light, 0.4 px low). The two platforms' own renderers disagree at that size.

At 2x Core Text fits nothing and the unhinted lane is the match: weight 1.004 and vertical offset
0.00 px at every size, against the hinted lane's 1.02 (1.05 at 13 px) and up to 0.44 px.

### 5. On a linear target the error is the one Linux showed, and smoothing moves its target

Hinted raster, linear target:

| 1x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white, over unsmoothed | 0.671 | 0.718 | 0.717 | 0.730 | 0.785 | 0.894 |
| white on black, over unsmoothed | 1.325 | 1.294 | 1.238 | 1.194 | 1.172 | 1.143 |
| black on white, over smoothed | 0.595 | 0.643 | 0.634 | 0.647 | 0.683 | 0.779 |
| white on black, over smoothed | 0.988 | 0.974 | 0.916 | 0.892 | 0.846 | 0.921 |

| 2x | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| black on white, over unsmoothed | 0.823 | 0.889 | 0.891 | 0.894 | 0.904 | 0.949 |
| white on black, over unsmoothed | 1.182 | 1.200 | 1.177 | 1.143 | 1.101 | 1.074 |
| black on white, over smoothed | 0.716 | 0.774 | 0.775 | 0.779 | 0.787 | 0.847 |
| white on black, over smoothed | 0.873 | 0.924 | 0.922 | 0.921 | 0.922 | 0.958 |

Against unsmoothed text this is the Linux table: dark on light too light, light on dark too
heavy, both growing as text shrinks. Against the Mac's default the two effects meet: light text
on dark is within 15% uncorrected, because the linear blend's excess and the smoothing's
thickening have the same sign, while dark text on light is 22 to 40% light at 1x.

The linear lanes flicker in motion as on Linux (8.2% at 13 px 1x, 1.9% at 2x; SDF 7.3% and
1.9%). Neither Core Text reference does (0.0 to 0.1%), nor Chrome (0.1 to 0.5%).

### 6. Distance-field text weighs what unhinted raster text does

Against Core Text unsmoothed the SDF lane reads 0.985 at 1x and 1.006 at 2x, within about one
percent of unhinted raster at every size. Its density on Inter is 0.96 to 0.98 of Core Text's
from 11 to 16 px at 1x and 0.98 or better at 2x: the same softness at small 1x sizes the Linux
run found. On a linear target it has the raster lanes' error.

### 7. Lumina places glyphs where Chrome does; Core Text keeps its own grid

Lumina against Chrome: line width 0.999 to 1.000 and 0.01 px along the line, at both densities
and in all three faces. Core Text sits to the left of both by a steady fraction of a pixel on
Inter: 0.13 px at 11 px rising to 0.27 px at 32 px at 1x, 0.25 to 0.27 px up to 16 px at 2x, and
anywhere within half a pixel either way at 20 and 32 px at 2x. Line widths agree (0.998 to
1.002), so it is each glyph's position and not the spacing. A one-off check outside the job
turned off Core Graphics' subpixel quantization and the line's centre of ink moved right by
0.14 px at 1x and 0.23 px at 2x (Inter 400, 16 px), most of the gap. This holds every lane's
similarity to Core Text on Inter near 0.85 to 0.95 where the weights agree.

| tracking, px | along, 1x | across, 1x | along, 2x | across, 2x |
|---|---|---|---|---|
| raster (both targets, hinted or not) | 0.09–0.12 | 0.29 | 0.08–0.09 | 0.29 |
| SDF | 0.02–0.05 | 0.02–0.03 | 0.01–0.02 | 0.01–0.02 |
| Chrome | 0.02–0.06 | 0.29 | 0.01–0.02 | 0.29 |
| Core Text (either) | 0.05–0.06 | 0.52 | 0.07–0.10 | 0.52 |

Along the line Core Text follows finely at 1x and in coarser steps at 2x. Across it, it does not
move at all within a pixel: 0.52 is the score of a line that stays on one row for all eight
steps, where a renderer that rounds to the nearest row (lumina's raster, Chrome) scores 0.29.

### 8. The system face draws as Inter does, and Core Text spaces it differently

With every renderer held to one instance (next section), lumina's lines of the system font are
exactly as wide as Chrome's (1.000 at every size, both densities) and weigh against Core Text
unsmoothed what Inter does: unhinted raster 0.970 at 1x, with finding 4's dip at 14 and 16 px,
and 1.004 at 2x.

Core Text spaces this font by its tracking table, size by size, and the others do not. Lumina's
line over Core Text's, black on white, 1x:

| px | 11 | 13 | 14 | 16 | 20 | 32 |
|---|---|---|---|---|---|---|
| width | 0.988 | 1.011 | 1.030 | 1.047 | 1.053 | 0.976 |

The glyphs drift apart along the line, so every renderer's similarity to Core Text on this face
is 0.2 to 0.7 and says nothing about rasterization. The job's "every still" tables average the
three faces: for similarity, width and offset against Core Text, read the per-face numbers.
Weight and density are not affected.

## The system face: a limitation

**Lumina cannot draw the Mac's system font as the Mac draws it.** The font is variable. macOS
gives its interface text an optical size taken from the font size and spaces it by the font's
tracking table. Lumina sets one axis, weight, so it draws the font's default optical size (28) at
every size, and it applies no tracking. Width of the word `Hamburgefonstiv` in ems, by Core Text
outside the job:

| px | 11 | 13 | 17 | 20 | 28 | 32 |
|---|---|---|---|---|---|---|
| the system's interface text | 8.18 | 8.01 | 7.71 | 7.54 | 7.39 | 7.37 |
| lumina (measured as Chrome held to the same instance) | 7.18 | 7.18 | 7.18 | 7.18 | 7.18 | 7.18 |

A lumina label in the system font at 13 px is 10% narrower than a native one and is drawn in
the outlines meant for 28 pt. Chrome, loading the same file as a page would, applies the optical
size and not the tracking (8.09 em up to 17 px).

What the job does about it: the manifest pins every axis but weight at its default, the browser
page passes that as the font face's variation settings, and the Core Text script sets it in
place of the automatic optical size. All three then rasterize the same outlines, which is what a
weight comparison needs, and Chrome and lumina agree on them exactly. Core Text's tracking has
no public switch and stays. So the system face's rows compare rasterizers on shared outlines;
they do not say how lumina's system-font text looks beside native text, and its spacing scores
against Core Text are tracking.

The alternatives, for whoever decides:

- **A static installed face instead** (Arial is one file, static, with no tracking table). All
  three renderers would agree on it in full. It is not a face the Mac draws its interface in.
- **Close the gap in lumina**: an optical-size axis that follows font size, and tracking tables.
  That changes how text is drawn and was out of scope here.

## What this suggests the calibration step needs

These are the author's readings of the numbers, not decisions.

1. **The Mac has a choice Linux did not: smoothed or unsmoothed.** Lumina's gamma target already
   is unsmoothed Core Text. Matching what AppKit and Chrome draw by default is a darkening of 12
   to 39%, larger for light ink and for fewer device pixels per em: the table in finding 2 is its
   target. This is the platform where a darkening step keyed to ink luminance and size has
   something to do.
2. **Hinting has no one answer across platforms.** At 1x Core Text fits small text to rows much
   as swash's hinting does, and FreeType's slight hinting does not; at 2x Core Text fits nothing
   and unhinted is the match. Mac displays are mostly 2x, this one included.
3. **The linear target's correction has the Linux key** (ink luminance, device pixels per em).
   If the Mac's target is smoothed text, light on dark needs little of it and dark on light needs
   more than on Linux.
4. **The distance-field lane follows the unhinted raster lane** here as on Linux.
5. **Glyph placement needs no work against the browser.** Core Text's coarser grid is its own.

## Not measured

- **Text in a live window.** The AppKit check cached a view to a bitmap; the window server's own
  compositing of a layer was not captured.
- **Other font smoothing settings.** `AppleFontSmoothing` was left unset; whether its values
  change a bitmap context's smoothing was not tried.
- **Safari, and Chrome as it draws to a window.** Chrome was run headless with software raster,
  and its canvas text was not compared with its DOM text on this platform.
- **A 1x display.** The 1x sheets were drawn at 1x on a machine whose own display is 2x.
- **Wide-gamut targets.** Everything is sRGB.
- **The system font as the system draws it** (see above), other optical sizes, other weights.
- **Core Text's row fitting** beyond seeing it: its rule, and where between 16 and 20 px per em
  it ends.
- **Windows (DirectWrite).**
- As on Linux: fractional densities, coloured inks, other scripts, italics, emoji, sizes under
  11 px, where a line sits in its box, a second GPU, and lumina's clipped, vibrant and cached
  text paths.

## Reproducing

```sh
TEXT_CALIBRATION_DIR=target/text_calibration \
  cargo test --features testing,text-sdf --test text_calibration -- --ignored --nocapture
```

Needs Google Chrome or Chromium (`LUMINA_CHROME` names one) and `swift`, which comes with
Apple's developer tools. `target/text_calibration/index.html` shows every renderer's cells side
by side, and `scores.tsv` holds every still against every reference.

# Font Loading and On-Demand Fallback

Lumina bundles Inter (Latin, Cyrillic, Greek). On native platforms the
system's fonts fill in everything else automatically. On WASM there are no
system fonts — anything Inter doesn't cover renders as tofu unless you load
coverage yourself or enable on-demand fallback.

## Loading fonts manually

`load_font` accepts TTF, OTF, TTC, WOFF, and WOFF2 — the WOFF formats
(what every webfont CDN serves) are detected and decompressed
transparently:

```rust
// Compositor, Renderer, or TextRenderer — same contract at every level.
renderer.load_font(include_bytes!("fonts/NotoSansJP-Regular.woff2"))?;
```

Loading a font invalidates all shaped text, so content already on screen
picks up new coverage on the next frame. The `Renderer` variant also
requests a redraw. This is the right tool when you *know* your scripts:
a Japanese-only app should just load a Japanese font at startup.

## Default features per family

OpenType features belong to a font: `zero` means the same slashed zero
everywhere, but a `cv` tag selects a different alternate in every family.
So defaults are registered per family name, and every run in that family
is shaped with them unless it sets the same tag itself:

```rust
// Compositor, Renderer, or TextRenderer — same contract at every level.
renderer.set_family_default_features(
    "Inter",
    FontFeatures::new().slashed_zero().set(b"cv05", 1),
)?;

// A run opts out per tag; the family's other defaults still apply.
View::new().text("0O").font_features(FontFeatures::new().disable(b"zero"));
```

Runs that name no family resolve to the generic sans-serif, so defaults
registered for the bundled font cover unstyled text too. Registering
invalidates shaped text the way a font load does; the `Renderer` variant
also requests a redraw. An empty set removes the family's entry.

## On-demand fallback (WASM)

When you can't know the scripts in advance — any app with a text field —
enable fallback instead:

```rust
#[cfg(target_arch = "wasm32")]
renderer.enable_font_fallback()?;
```

From then on, codepoints that shape to tofu trigger a fetch of the matching
Noto family slice from Google Fonts' CDN (`fonts.gstatic.com`), and the
text swaps from tofu to real glyphs when it lands — the same progressive
behavior as a CSS webfont. Costs and behavior:

- A user who never types a script never downloads it.
- First miss per family fetches one small CSS manifest (~30 KB) plus the
  covering slice (~15–120 KB); everything is HTTP-cached across sessions.
- Each resource is fetched once. A fetch that fails for want of a network
  (or on a 408, 429 or 5xx) is retried after 1 s, then 2, 4, 8 and 16 s,
  then every 30 s for as long as it keeps failing, so glyphs appear within
  30 s of the network returning. One the server refuses (a 404, any other
  4xx, or a body that is no font or manifest) is never fetched again.
- Han unification follows the shaping locale: set
  `CompositorBuilder::locale("ja-JP")` (etc.) to pin the CJK variant;
  the default is the browser's `navigator.language`.
- **Color emoji (`color-fonts` feature):** CBDT, sbix, and COLRv0 color fonts
  loaded manually via `load_font` work under the standard `text` feature.
  Google Fonts serves `Noto Color Emoji` as pure COLRv1 (vector paint graphs
  with gradients and composites), which requires the opt-in `color-fonts`
  feature (`features = ["color-fonts"]`). When `color-fonts` is enabled,
  `Noto Color Emoji` is included in the default fallback family table so
  emoji resolve on demand just like CJK; when `color-fonts` is disabled,
  emoji blocks are omitted from automatic fallback so the browser never
  downloads COLRv1 slices it cannot rasterize.

## Privacy: self-hosting instead of Google's CDN

`enable_font_fallback()` contacts Google's servers from your user's
browser, disclosing their IP address to Google. EU case law (LG München,
2022, on Google Fonts specifically) has treated exactly this as a GDPR
violation absent consent. If that matters for your deployment, self-host:

1. Download the WOFF2 files for the families you want to offer —
   [google-webfonts-helper](https://gwfh.mranftl.com/fonts) emits them
   ready to serve, or subset your own with `pyftsubset`.
2. Serve them from your app's origin (any static file host; make sure
   CORS allows your canvas origin if they live on a subdomain).
3. Describe them in a manifest and enable fallback with it:

```rust
use lumina::text::{FontSlice, FontSliceManifest};

let manifest = FontSliceManifest::new(vec![
    FontSlice {
        family: "Noto Sans JP".into(),
        locales: vec!["ja".into()],
        ranges: vec![0x3040..=0x30FF, 0x4E00..=0x9FFF],
        url: "/fonts/noto-sans-jp.woff2".into(),
    },
    FontSlice {
        family: "Noto Sans Arabic".into(),
        locales: vec![],
        ranges: vec![0x0600..=0x06FF, 0xFB50..=0xFDFF, 0xFE70..=0xFEFF],
        url: "/fonts/noto-sans-arabic.woff2".into(),
    },
]);

#[cfg(target_arch = "wasm32")]
renderer.enable_font_fallback_with(manifest)?;
```

A manifest slice can be one file per script (simplest) or many
`unicode-range` slices per family (smaller downloads, like Google's own
slicing). Only URLs listed in the manifest are ever fetched.

## When to bundle instead

Fallback trades a one-round-trip tofu flash for binary size. If your app's
scripts are known and its aesthetic can't tolerate the swap, bundle the
font in the binary (`load_font(include_bytes!(...))` at startup) and skip
fallback entirely. Kanji-heavy bundles are large (~16 MB per CJK weight) —
that trade is yours to make.

## First-paint behavior

Until coverage arrives, missing glyphs render as `.notdef` tofu, exactly
like a browser's `font-display: swap`; there is no invisible-text phase.
Tofu is rarely as wide as the glyphs that replace it (a CJK glyph is a
full em, wider than the box standing in for it), so when the font lands the
text is measured again and the layout reflows around it in that same frame,
as it would with any webfont swap.

## Checking it in a browser

`python3 scripts/web_font_fallback.py` serves lumina-ui's form demo, built
against this checkout, in headless Chrome and types 你好 with Google Fonts
unreachable for 18 s, then lets them through. It checks that the family
manifest was retried on the backoff schedule and that the font loaded,
reports the frames the idle page drew, and saves screenshots to
`target/web-font-fallback/out/` to confirm the glyphs drew whole.
`--offline 0` skips the outage. It needs trunk, the `wasm32-unknown-unknown`
target, Chrome, and network access to Google Fonts.

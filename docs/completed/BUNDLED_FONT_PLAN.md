# Bundled Default Font Plan

> **Status:** COMPLETE — implemented as designed: all four Inter weights load behind the `default-fonts` feature (`src/text/renderer.rs`) with the fallback probe for `default-fonts = false`, and lumina-ui's theme resolves its system font family to Inter.
>
> **Problem:** lumina currently relies on system fonts for native builds, leading to platform-specific rendering (Helvetica Neue on macOS, Segoe UI on Windows, whatever sans-serif exists on Linux), variable font weight-matching failures, and no guarantee that any particular font — or any font at all — is available. This contradicts lumina's core promise of identical visuals everywhere.
>
> **Solution:** Bundle Inter as the default font on all platforms. System fonts remain available but are no longer the default.

---

## Problem Analysis

### Current state

| Platform | Default font | Source | Bold works? |
|---|---|---|---|
| macOS | Helvetica Neue | System, hardcoded fallback | Yes (static weight files) |
| Windows | Segoe UI | System, hardcoded name | Yes (system has separate faces) |
| Linux | `sans-serif` | Whatever fontdb finds | Varies by distro |
| WASM | Inter | Bundled (`fonts/Inter-{Regular,Bold}.ttf`) | Yes |

The WASM path already bundles Inter behind the `default-fonts` feature flag. Native platforms don't use it.

### What goes wrong

1. **Linux has no guaranteed font.** A minimal server or container may have nothing. fontdb's `SansSerif` default ("Arial") often doesn't exist. Users see missing text or a random fallback.

2. **macOS system font is a variable font.** fontdb indexes `.SF NS` as a single weight-400 face. Bold requests fall through to an unrelated font family. We currently work around this by using Helvetica Neue instead — a different font from what macOS apps normally use.

3. **Cross-platform visual inconsistency.** A lumina app looks different on every platform. A UI builder that previews user designs can't show one thing on the developer's Mac and another on the user's Linux machine.

4. **The renderer already has font-family fallback logic** (`known_families` check, `SansSerif` probe list) that exists solely to paper over the system font problem. This complexity goes away with a bundled default.

### Why Inter

- **Designed for screens.** Tall x-height, open apertures, optimized for 11–14px — the exact range used in UI panels and inspectors.
- **Disambiguation.** Stylistic set `ss02` makes I/l/1 and 0/O/o unambiguous. Individual character variants (`cv05`, `cv08`, `zero`) provide fine-grained control. This requires OpenType feature support in lumina (in progress).
- **Already bundled.** `fonts/Inter-Regular.ttf` and `fonts/Inter-Bold.ttf` are in the repository, licensed under SIL OFL 1.1.
- **Proven.** Used by Figma, GitHub, Linear, Vercel, Mozilla.
- **Weight coverage.** Static files available for every weight from Thin (100) through Black (900). Variable font available for future use when cosmic-text supports variable font weight matching.

---

## Design

### Principle: bundled by default, overridable by the app

Inter ships with lumina and is loaded on all platforms when the `default-fonts` feature is enabled (which it is by default). Apps can disable the feature and load their own fonts, or override the default family via `system_font_family()` / theme configuration.

### Font files to bundle

| File | Weight | Size | Purpose |
|---|---|---|---|
| `Inter-Regular.ttf` | 400 | ~400 KB | Body text, labels, captions |
| `Inter-Medium.ttf` | 500 | ~400 KB | Subheadings, emphasis |
| `Inter-SemiBold.ttf` | 600 | ~400 KB | Section headings, active tabs |
| `Inter-Bold.ttf` | 700 | ~400 KB | Headings, strong emphasis |

**Total: ~1.6 MB** added to the binary (currently ~800 KB for Regular + Bold).

Medium and SemiBold are included because UI typography needs more than two weights. A heading hierarchy of Regular/Medium/SemiBold/Bold is standard in design systems. These files are only needed until cosmic-text supports variable font weight axes, at which point all four can be replaced by a single ~880 KB `InterVariable.ttf`.

### What changes

#### 1. `lumina/src/text/renderer.rs` — TextRenderer::new()

Load Inter on **all** platforms, not just WASM:

```rust
pub fn new() -> Self {
    #[cfg(not(target_arch = "wasm32"))]
    let mut font_system = FontSystem::new();

    #[cfg(target_arch = "wasm32")]
    let mut font_system = {
        let db = cosmic_text::fontdb::Database::new();
        FontSystem::new_with_locale_and_db("en-US".to_string(), db)
    };

    // Load bundled Inter on all platforms so apps get a guaranteed
    // default font with full weight coverage.
    #[cfg(feature = "default-fonts")]
    {
        let db = font_system.db_mut();
        db.load_font_data(include_bytes!("../../fonts/Inter-Regular.ttf").to_vec());
        db.load_font_data(include_bytes!("../../fonts/Inter-Medium.ttf").to_vec());
        db.load_font_data(include_bytes!("../../fonts/Inter-SemiBold.ttf").to_vec());
        db.load_font_data(include_bytes!("../../fonts/Inter-Bold.ttf").to_vec());
        db.set_sans_serif_family("Inter");
    }

    // ... known_families, fallback logic ...
}
```

On native, system fonts are still scanned (`FontSystem::new()` does this). Inter is loaded on top, so it's available alongside system fonts. Apps that reference "Helvetica Neue" or "Segoe UI" explicitly still get those fonts.

The `known_families` check and `SansSerif` fallback probe can be simplified — `"Inter"` will always be in `known_families` when `default-fonts` is enabled, and fontdb's `SansSerif` will point to it. The probe list becomes a fallback only for the `default-fonts = false` case.

#### 2. `lumina-ui/src/theme/mod.rs` — system_font_family()

Replace the platform-specific names with a single default:

```rust
pub fn system_font_family() -> &'static str {
    "Inter"
}
```

The platform-specific logic is no longer needed. If an app disables `default-fonts` and doesn't load Inter, the font won't be found and fontdb's `SansSerif` fallback will be used — the same behavior as today's Linux path.

#### 3. `lumina/fonts/` — add weight files

Download Inter static TTF files from the [Inter GitHub releases](https://github.com/rsms/inter/releases):

```
fonts/Inter-Regular.ttf     (already exists)
fonts/Inter-Medium.ttf      (new)
fonts/Inter-SemiBold.ttf    (new)
fonts/Inter-Bold.ttf        (already exists)
fonts/Inter-LICENSE.txt     (already exists, SIL OFL 1.1)
```

#### 4. `lumina/Cargo.toml` — update feature description

```toml
# Bundled Inter font — provides a guaranteed default on all platforms.
# Adds ~1.6MB to the binary. Disable if you load your own fonts.
default-fonts = []
```

### What doesn't change

- **The `default-fonts` feature flag.** Apps that want minimal binary size can still disable it and load their own fonts.
- **`font_system_mut()` API.** Apps can still load additional fonts at runtime.
- **System font scanning on native.** `FontSystem::new()` still scans system directories. Bundled Inter is added on top, not instead of.
- **Theme overrideability.** Custom themes can still return any family from `font_family()`.

---

## Future Work

### Variable font migration

When cosmic-text adds proper variable font weight axis support ([cosmic-text #406](https://github.com/pop-os/cosmic-text/issues/406)), replace the four static files with a single `InterVariable.ttf` (~880 KB). This halves the size cost and gives access to every weight from 100–900 plus the optical size axis.

### OpenType feature activation

When lumina gains OpenType feature support (in progress), enable Inter's `ss02` disambiguation set by default in lumina-ui's theme. This makes I/l/1 and 0/O/o unambiguous without changing the font.

---

## Size Impact

| Configuration | Binary size delta |
|---|---|
| Current (Regular + Bold, WASM only) | +800 KB (WASM), +0 (native) |
| Proposed (4 weights, all platforms) | +1.6 MB (all platforms) |
| Future (variable font) | +880 KB (all platforms) |

For context, a typical lumina app binary is 15–30 MB. The font adds 5–10% to that.

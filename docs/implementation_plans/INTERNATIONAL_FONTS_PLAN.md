# International Font Support Plan

> **Status:** PROPOSED — partially superseded by `ON_DEMAND_FONT_FALLBACK_PLAN.md`
> (2026-07-17). Phases 1–3 (ergonomic `load_font`, locale, WASM fetch helper)
> are absorbed there with the invalidation semantics that plan requires; the
> "runtime Unicode block detection" exclusion below is deliberately reversed
> there (a lumina-ui form on WASM Chrome Android proved app developers cannot
> predict which scripts users will type). Phases 4 (opt-in compile-time
> bundles) and 5 (atlas sizing guidance) remain valid, independent work.
>
> **Problem:** Lumina bundles Inter, which covers Latin, Cyrillic, and Greek. Users rendering CJK, Arabic, Devanagari, Thai, or other scripts must manually load fonts through a low-level API (`text_renderer.font_system_mut().db_mut().load_font_data(bytes)`). On WASM, where no system fonts exist, non-Latin text produces tofu (missing glyph rectangles) with no clear path to fix it. The locale is hardcoded to `"en-US"`, which affects Han unification glyph selection for CJK users.
>
> **Constraint:** Small binary size is a defining feature of Lumina. International font bundles must never be included in the default build. This plan makes it trivially easy for users who need international support to bring their own fonts.

---

## Design Principles

1. **Zero default binary cost.** The `default` feature set stays exactly as it is — Inter only (~1.6 MB).
2. **One-call font loading.** Users should not need to know about `font_system_mut().db_mut()`. A single method on Compositor or Renderer loads a font.
3. **WASM parity.** Web apps need async font loading from URLs. This is the platform with the worst story today and the highest need.
4. **Locale-aware shaping.** Users must be able to set locale so Han unification, Turkish i-dotting, and other locale-sensitive shaping works correctly.
5. **Opt-in bundles.** Feature flags for common font sets (Noto Sans subsets) for users who prefer compile-time embedding over runtime loading.

---

## Problem Analysis

### Per-platform font availability

| Platform | System fonts? | Bundled fonts | Non-Latin coverage |
|----------|--------------|---------------|-------------------|
| Linux | Yes (varies by distro) | Inter (Latin/Cyrillic/Greek) | Depends on installed packages |
| macOS | Yes (broad coverage) | Inter | Good — system has CJK, Arabic, etc. |
| Windows | Yes (broad coverage) | Inter | Good — system has CJK, Arabic, etc. |
| WASM | **No** | Inter | **None** |

On native platforms, cosmic-text's HarfBuzz shaping + fontdb system font scanning means non-Latin scripts often "just work" because the OS ships with broad Unicode coverage. The gap is WASM, where the font database starts empty.

### Current font loading path

```rust
// User must reach through three layers:
let compositor = /* ... */;
let text_renderer = compositor.text_renderer_mut().unwrap();
let db = text_renderer.font_system_mut().db_mut();
db.load_font_data(include_bytes!("NotoSansCJK-Regular.ttf").to_vec());
```

This works but violates Lumina's ergonomics principle. Users need to know about `TextRenderer`, `FontSystem`, and `fontdb::Database` — none of which are Lumina types.

---

## Implementation

### Phase 1: Ergonomic Font Loading API

Add high-level font loading methods to `Compositor` and `Renderer` so users never touch cosmic-text internals for this operation.

#### 1.1 `Compositor::load_font`

```rust
// src/compositor/compositor.rs

impl Compositor {
    /// Load a font from raw bytes (TTF/OTF/WOFF2).
    ///
    /// The font becomes available immediately for all subsequent text rendering.
    /// Cosmic-text's HarfBuzz shaper will automatically use it as a fallback
    /// when the primary font family lacks glyphs for certain characters.
    ///
    /// # Example
    /// ```rust
    /// compositor.load_font(include_bytes!("fonts/NotoSansCJK-Regular.ttf"));
    /// ```
    pub fn load_font(&mut self, data: &[u8]) -> Result<(), TextError> {
        let text_renderer = self.text_renderer_mut()
            .ok_or(TextError::TextNotEnabled)?;
        text_renderer.font_system_mut().db_mut().load_font_data(data.to_vec());
        // Rebuild known_families cache so the font is immediately usable
        // by family name in TextBuilder::font_family().
        text_renderer.rebuild_known_families();
        Ok(())
    }

    /// Load multiple fonts at once.
    ///
    /// More efficient than individual `load_font` calls because
    /// the known-families cache is rebuilt only once.
    pub fn load_fonts(&mut self, fonts: &[&[u8]]) -> Result<(), TextError> {
        let text_renderer = self.text_renderer_mut()
            .ok_or(TextError::TextNotEnabled)?;
        let db = text_renderer.font_system_mut().db_mut();
        for data in fonts {
            db.load_font_data(data.to_vec());
        }
        text_renderer.rebuild_known_families();
        Ok(())
    }
}
```

#### 1.2 Mirror on `Renderer`

```rust
// src/backend/renderer.rs

impl Renderer {
    /// Load a font from raw bytes. See [`Compositor::load_font`].
    pub fn load_font(&mut self, data: &[u8]) -> Result<(), TextError> {
        self.compositor_mut().load_font(data)
    }

    pub fn load_fonts(&mut self, fonts: &[&[u8]]) -> Result<(), TextError> {
        self.compositor_mut().load_fonts(fonts)
    }
}
```

#### 1.3 `TextRenderer::rebuild_known_families`

Currently, `known_families` is built once in `TextRenderer::new()`. Add a method to rebuild it after loading new fonts so that `TextBuilder::font_family("Noto Sans CJK")` works immediately.

```rust
// src/text/renderer.rs

impl TextRenderer {
    /// Rebuild the known font families cache.
    ///
    /// Call after loading new fonts so they are recognized by name
    /// in `font_family()` lookups.
    pub fn rebuild_known_families(&mut self) {
        self.known_families = self.font_system
            .db()
            .faces()
            .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
            .collect();
    }
}
```

### Phase 2: Locale Configuration

#### 2.1 `CompositorBuilder::locale`

```rust
// src/compositor/builder.rs

impl CompositorBuilder {
    /// Set the text locale for shaping.
    ///
    /// Affects Han unification (same Unicode codepoint renders differently
    /// for Chinese, Japanese, and Korean), Turkish i-dotting, and other
    /// locale-sensitive shaping rules.
    ///
    /// Defaults to the system locale on native platforms, `"en-US"` on WASM.
    ///
    /// # Examples
    /// ```rust
    /// // Japanese app — ensures CJK glyphs use Japanese variants
    /// Compositor::builder().locale("ja-JP")
    /// // Chinese (Simplified) app
    /// Compositor::builder().locale("zh-CN")
    /// ```
    pub fn locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }
}
```

#### 2.2 Propagate to `FontSystem`

On native, `FontSystem::new()` auto-detects the system locale. On WASM, we currently hardcode `"en-US"`. With this change:

```rust
// src/text/renderer.rs — TextRenderer::new_with_locale()

pub fn new_with_locale(locale: Option<&str>) -> Self {
    #[cfg(not(target_arch = "wasm32"))]
    let mut font_system = match locale {
        Some(loc) => {
            let db = cosmic_text::fontdb::Database::new();
            // Load system fonts into the db first
            db.load_system_fonts();
            FontSystem::new_with_locale_and_db(loc.to_string(), db)
        }
        None => FontSystem::new(), // auto-detect system locale
    };

    #[cfg(target_arch = "wasm32")]
    let mut font_system = {
        let db = cosmic_text::fontdb::Database::new();
        let loc = locale.unwrap_or("en-US");
        FontSystem::new_with_locale_and_db(loc.to_string(), db)
    };

    // ... rest of initialization
}
```

#### 2.3 Runtime locale change

```rust
impl Compositor {
    /// Change the text shaping locale at runtime.
    ///
    /// Clears the text buffer cache since shaped text may change.
    pub fn set_locale(&mut self, locale: &str) -> Result<(), TextError> {
        let text_renderer = self.text_renderer_mut()
            .ok_or(TextError::TextNotEnabled)?;
        text_renderer.font_system_mut().set_locale(locale.to_string());
        text_renderer.clear_buffer_cache();
        Ok(())
    }
}
```

### Phase 3: Async Font Loading (WASM)

This is the highest-impact change for international WASM users. Without system fonts, they need a way to load fonts from URLs at runtime.

#### 3.1 `Compositor::load_font_async` (WASM only)

```rust
// src/compositor/font_loader.rs (new file, gated on wasm32)

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Request, RequestInit, Response};

/// Fetch font bytes from a URL.
///
/// Works with any URL that returns font data (TTF, OTF, WOFF2).
/// Google Fonts, CDN-hosted fonts, and relative paths all work.
///
/// # Example
/// ```rust
/// let font_data = lumina::text::fetch_font(
///     "https://cdn.example.com/NotoSansCJK-Regular.woff2"
/// ).await?;
/// compositor.load_font(&font_data)?;
/// ```
pub async fn fetch_font(url: &str) -> Result<Vec<u8>, FontLoadError> {
    let window = web_sys::window().ok_or(FontLoadError::NoWindow)?;
    let resp_value = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|_| FontLoadError::FetchFailed)?;
    let resp: Response = resp_value.dyn_into()
        .map_err(|_| FontLoadError::FetchFailed)?;

    if !resp.ok() {
        return Err(FontLoadError::HttpError(resp.status()));
    }

    let buffer = JsFuture::from(
        resp.array_buffer().map_err(|_| FontLoadError::FetchFailed)?
    ).await.map_err(|_| FontLoadError::FetchFailed)?;

    let uint8_array = js_sys::Uint8Array::new(&buffer);
    Ok(uint8_array.to_vec())
}

#[derive(Debug)]
pub enum FontLoadError {
    NoWindow,
    FetchFailed,
    HttpError(u16),
}
```

#### 3.2 Convenience method on Compositor

```rust
// src/compositor/compositor.rs (wasm32 only)

#[cfg(target_arch = "wasm32")]
impl Compositor {
    /// Fetch and load a font from a URL.
    ///
    /// This is a convenience wrapper around `fetch_font` + `load_font`.
    ///
    /// # Example
    /// ```rust
    /// // Load Noto Sans Japanese from Google Fonts CDN
    /// compositor.load_font_from_url(
    ///     "https://fonts.gstatic.com/s/notosansjp/v53/...woff2"
    /// ).await?;
    /// ```
    pub async fn load_font_from_url(&mut self, url: &str) -> Result<(), FontLoadError> {
        let data = crate::text::fetch_font(url).await?;
        self.load_font(&data).map_err(|_| FontLoadError::FetchFailed)?;
        Ok(())
    }
}
```

### Phase 4: Opt-In Font Bundles (Feature Flags)

For users who want compile-time international fonts without runtime loading. Each flag is opt-in, never in `default`.

#### 4.1 Feature flags

```toml
# Cargo.toml

## Opt-in international font bundles.
## These are NOT included in the default build to keep binary size small.

# Noto Sans core: Latin, Cyrillic, Greek, Arabic, Devanagari, Thai, Hebrew
# Covers most non-CJK international scripts. ~500 KB.
fonts-noto-core = ["text"]

# Noto Sans CJK (Chinese, Japanese, Korean). ~16 MB per weight.
# Only Regular weight is bundled to limit binary size.
# For multiple CJK weights, load additional fonts at runtime.
fonts-noto-cjk = ["text"]

# Noto Color Emoji. ~10 MB.
# On native platforms, system emoji fonts are usually available.
# This is primarily useful for WASM where no system fonts exist.
fonts-noto-emoji = ["text"]
```

#### 4.2 Font loading in `TextRenderer::new`

```rust
// src/text/renderer.rs

#[cfg(feature = "fonts-noto-core")]
{
    let db = font_system.db_mut();
    db.load_font_data(
        include_bytes!("../../fonts/NotoSans-Regular.ttf").to_vec()
    );
}

#[cfg(feature = "fonts-noto-cjk")]
{
    let db = font_system.db_mut();
    db.load_font_data(
        include_bytes!("../../fonts/NotoSansCJK-Regular.ttc").to_vec()
    );
}

#[cfg(feature = "fonts-noto-emoji")]
{
    let db = font_system.db_mut();
    db.load_font_data(
        include_bytes!("../../fonts/NotoColorEmoji.ttf").to_vec()
    );
}
```

#### 4.3 Font files

Font files go in `fonts/` alongside Inter. Each must include its license file.

```
fonts/
├── Inter-Regular.ttf          (existing)
├── Inter-Medium.ttf           (existing)
├── Inter-SemiBold.ttf         (existing)
├── Inter-Bold.ttf             (existing)
├── Inter-LICENSE.txt          (existing, SIL OFL 1.1)
├── NotoSans-Regular.ttf       (fonts-noto-core, SIL OFL 1.1)
├── NotoSansCJK-Regular.ttc    (fonts-noto-cjk, SIL OFL 1.1)
├── NotoColorEmoji.ttf         (fonts-noto-emoji, SIL OFL 1.1)
└── Noto-LICENSE.txt           (SIL OFL 1.1)
```

**Important:** These font files are only downloaded/committed when their corresponding feature flag exists. They are not included in the default checkout. A build script or `README` can point users to the download URLs.

> **Alternative:** Instead of checking large font files into the repo, use a build script that downloads them on first build when the feature is enabled. This keeps the repo small while still providing the ergonomic `include_bytes!` pattern.

### Phase 5: Glyph Atlas Guidance

CJK character sets have thousands of unique glyphs. The default atlas size (1024, growing to 4096 max) may not be enough for CJK-heavy applications.

#### 5.1 Document atlas sizing in `CompositorBuilder`

The builder already has `glyph_atlas_max_size()`. Add doc guidance:

```rust
/// Set the maximum glyph atlas texture size.
///
/// The atlas starts at 1024×1024 (2048 on HiDPI) and grows as needed
/// up to this limit. When full, least-recently-used glyphs are evicted.
///
/// **Sizing guide:**
/// - Latin-only apps: 4096 (default) is sufficient
/// - CJK apps with moderate text: 8192 recommended
/// - CJK apps with large text variety: 16384
///
/// Each doubling of atlas size quadruples GPU memory usage:
/// - 4096: ~64 MB
/// - 8192: ~256 MB
/// - 16384: ~1 GB (not recommended on mobile/embedded)
pub fn glyph_atlas_max_size(mut self, max_size: u32) -> Self {
    self.glyph_atlas_max_size = max_size;
    self
}
```

#### 5.2 CJK convenience preset

```rust
impl CompositorBuilder {
    /// Configure atlas sizing for CJK (Chinese, Japanese, Korean) text.
    ///
    /// Sets the max atlas size to 8192, which supports ~16,000 cached
    /// glyphs — enough for typical CJK applications.
    pub fn cjk_optimized(self) -> Self {
        self.glyph_atlas_max_size(8192)
    }
}
```

---

## Size Budget

| Configuration | Binary delta | Who pays |
|--------------|-------------|----------|
| Default (`default-fonts`) | +1.6 MB | Everyone (Inter only) |
| `fonts-noto-core` | +500 KB | Opt-in |
| `fonts-noto-cjk` | +16 MB | Opt-in |
| `fonts-noto-emoji` | +10 MB | Opt-in |
| Runtime `load_font()` | +0 | User provides bytes |
| WASM `load_font_from_url()` | +0 (binary), network cost at runtime | User provides URL |

The default binary size does not change. International support is always additive.

---

## Phasing

| Phase | Scope | Complexity |
|-------|-------|-----------|
| **1** | `load_font()` / `load_fonts()` on Compositor + Renderer | Small — wraps existing API |
| **2** | Locale configuration (builder + runtime) | Small — plumbing to cosmic-text |
| **3** | Async font loading (WASM) | Medium — web_sys fetch, error handling |
| **4** | Opt-in font bundle feature flags | Medium — build system, font file management |
| **5** | Atlas sizing docs + CJK preset | Small — docs and one method |

Phases 1 and 2 are the highest value for lowest effort. Phase 3 is essential for WASM international users. Phase 4 is convenience. Phase 5 is documentation.

---

## Example: CJK WASM App

After all phases, a user building a Japanese web app writes:

```rust
let mut compositor = Compositor::builder()
    .with_text()
    .locale("ja-JP")
    .cjk_optimized()
    .build(device, queue, format)?;

// Option A: bundled at compile time (requires fonts-noto-cjk feature)
compositor.load_font(include_bytes!("fonts/NotoSansCJK-Regular.ttc"))?;

// Option B: loaded from CDN at runtime (zero binary cost)
#[cfg(target_arch = "wasm32")]
compositor.load_font_from_url(
    "https://fonts.example.com/NotoSansJP-Regular.woff2"
).await?;

// Text just works — HarfBuzz handles shaping, cosmic-text handles fallback
compositor.text("こんにちは世界")
    .at(100.0, 100.0)
    .size(24.0)
    .color(Color::WHITE)
    .queue();
```

## Example: Arabic Native App

On native platforms with system fonts:

```rust
let mut compositor = Compositor::builder()
    .with_text()
    .locale("ar-SA")
    .build(device, queue, format)?;

// System fonts include Arabic — no additional loading needed.
// HarfBuzz handles right-to-left shaping and Arabic joining.
compositor.text("مرحبا بالعالم")
    .at(100.0, 100.0)
    .size(24.0)
    .color(Color::WHITE)
    .queue();
```

On WASM, the same app would need `load_font` or `load_font_from_url` with an Arabic font.

---

## What This Plan Does NOT Include

- **Automatic font subsetting.** We don't subset fonts at build time to reduce binary size. Users who want smaller CJK fonts can use tools like `pyftsubset` before bundling.
- **Runtime Unicode block detection.** We don't detect which scripts are being rendered and auto-fetch missing fonts. This would add complexity and unpredictable network requests.
- **Browser font access.** We don't tap into the browser's font stack via CSS or the experimental Local Font Access API. This would add a platform-specific rendering path that breaks Lumina's "identical everywhere" principle.

These are all possible future enhancements but are out of scope for the initial international support story.

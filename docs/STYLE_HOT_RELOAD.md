# Style Hot Reload Implementation

**Status:** Proposal
**Phase:** 11 (Developer Tooling)
**Scope:** Runtime style token loading with file watching

## Existing Foundation

Lumina already has substantial infrastructure for TOML-based styles in `src/tools/style_format.rs`:

| Component | Status | Location |
|-----------|--------|----------|
| `ThemeFile` struct | Complete | `style_format.rs:48` |
| `StyleDef` (all Style properties) | Complete | `style_format.rs:208` |
| `ColorPalette` with `$references` | Complete | `style_format.rs:100` |
| TOML parsing | Complete | Uses `toml` crate |
| Dimension parsing (`100px`, `50%`, `auto`) | Complete | `style_format.rs:503` |
| Flex/layout parsing | Complete | `style_format.rs:525-556` |
| `notify` crate | In Cargo.toml | `dev-tools` feature |

**What's missing:**
1. File watching wrapper (`Theme::load_and_watch()`)
2. Change diffing and cache invalidation
3. Notification callbacks
4. WASM polling support
5. `StyleOverride` generation (for hover/pressed states)

This proposal extends the existing foundation rather than replacing it.

## Problem Statement

Rust compile times create a painful feedback loop for visual iteration:

1. Change `corner_radius` from `8.0` to `12.0`
2. Wait 5-30 seconds for incremental build
3. Restart app, navigate to the screen
4. Realize you wanted `10.0`
5. Repeat

Designers and developers need sub-second feedback on visual changes. The HOT_RELOAD_ARCHITECTURE.md proposal (action-driven code reload) was rejected because:

- It requires a fundamental API paradigm shift (closures → messages)
- It only works on desktop (not WASM, not embedded)
- It introduces dangerous TLS destructor issues
- It solves zero user stories without significant downsides

**This document proposes style-only hot reload**, which:

- Requires zero API changes
- Works on all platforms (desktop, WASM, embedded)
- Has no unsafe code or ABI concerns
- Addresses the actual pain point (visual iteration)

## User Stories Addressed

| Persona | Use Case |
|---------|----------|
| Sarah (Web) | Tweak blur radii and colors while React app runs |
| Marcus (Desktop) | Iterate on "sci-fi hardware" aesthetic without rebuilds |
| Ravi (Embedded) | Adjust touch feedback styling via SD card config |
| Alex (Game) | Fine-tune HUD colors to match game palette |
| Elias (OS) | Configure shell theme without recompiling compositor |

## Architecture Overview

```
┌─────────────────────────────────────────────────────────────┐
│                    User's Rust Code                         │
│  View::new()                                                │
│      .style(theme.style("button"))                          │
│      .hover_style(theme.style("button.hover"))              │
│      .on_click(|_| { ... })  // Closures unchanged          │
└─────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────┐
│                     Theme (runtime)                         │
│  ┌─────────────┐  ┌─────────────┐  ┌─────────────────────┐  │
│  │ StyleMap    │  │ TokenMap    │  │ Watcher (optional)  │  │
│  │ name → Style│  │ name → value│  │ notify / HTTP poll  │  │
│  └─────────────┘  └─────────────┘  └─────────────────────┘  │
└─────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────┐
│                   Style Definition File                     │
│  theme.toml / theme.json / theme.css                        │
│  (watched for changes, parsed at runtime)                   │
└─────────────────────────────────────────────────────────────┘
```

### Core Principle: Separation of Concerns

| Layer | Compiled | Hot-Reloadable |
|-------|----------|----------------|
| **Structure** (what views exist) | ✓ | |
| **Behavior** (event handlers) | ✓ | |
| **Layout** (flexbox/grid rules) | ✓ | Optional |
| **Styles** (colors, radii, effects) | | ✓ |
| **Tokens** (design system values) | | ✓ |

## File Format Design

### Primary Format: TOML

TOML is human-readable, has excellent Rust support (serde), and handles nested structures well.

```toml
# theme.toml

# === Design Tokens ===
# Named values reusable across styles

[tokens]
# Colors (hex or rgba)
primary = "#3B82F6"
primary_hover = "#60A5FA"
primary_pressed = "#2563EB"
surface = "rgba(255, 255, 255, 0.8)"
text = "#1F2937"
text_muted = "#6B7280"

# Spacing scale
space_xs = 4.0
space_sm = 8.0
space_md = 16.0
space_lg = 24.0
space_xl = 32.0

# Typography
font_size_sm = 12.0
font_size_md = 14.0
font_size_lg = 18.0
font_size_xl = 24.0

# Effects
blur_radius = 12.0
corner_radius = 8.0
shadow_offset = [0.0, 2.0]
shadow_blur = 8.0


# === Component Styles ===
# Named styles that reference tokens via ${token_name}

[styles.button]
background = "${primary}"
corner_radius = "${corner_radius}"
padding = [12.0, 24.0]  # [vertical, horizontal]
font_size = "${font_size_md}"
text_color = "#FFFFFF"

[styles.button.hover]
background = "${primary_hover}"

[styles.button.pressed]
background = "${primary_pressed}"
scale = 0.98

[styles.button.disabled]
background = "${text_muted}"
opacity = 0.5


[styles.card]
background = "${surface}"
corner_radius = 12.0
padding = "${space_md}"
blur_radius = "${blur_radius}"
shadow_color = "rgba(0, 0, 0, 0.1)"
shadow_offset = "${shadow_offset}"
shadow_blur = "${shadow_blur}"


[styles.input]
background = "rgba(255, 255, 255, 0.6)"
corner_radius = 6.0
border_width = 1.0
border_color = "#E5E7EB"
padding = [8.0, 12.0]

[styles.input.focused]
border_color = "${primary}"
border_width = 2.0
```

### Alternative Formats

**JSON** (for WASM/web tooling integration):
```json
{
  "tokens": {
    "primary": "#3B82F6"
  },
  "styles": {
    "button": {
      "background": "${primary}",
      "corner_radius": 8.0
    }
  }
}
```

**CSS Subset** (familiar to web developers):
```css
/* Only a strict subset - not full CSS */
:root {
  --primary: #3B82F6;
  --corner-radius: 8px;
}

.button {
  background: var(--primary);
  corner-radius: var(--corner-radius);
  padding: 12px 24px;
}

.button:hover {
  background: #60A5FA;
}
```

### Format Selection

| Format | Pros | Cons | Use Case |
|--------|------|------|----------|
| TOML | Native Rust, clear hierarchy | Less familiar to designers | Default |
| JSON | Universal, web tooling | Verbose, no comments | WASM, API |
| CSS | Familiar to designers | Parser complexity, limited | Web-focused apps |

**Recommendation:** Ship TOML as primary, JSON as secondary. CSS subset is Phase 2 if demanded.

## Rust API Design

### Theme Loading

```rust
use lumina::{Theme, ThemeError};

// === Static Loading (no hot reload) ===

// From embedded string (compile-time)
let theme = Theme::from_toml(include_str!("theme.toml"))?;

// From file (runtime, one-shot)
let theme = Theme::load("assets/theme.toml")?;


// === Hot Reload Loading ===

// Desktop: file watcher
let theme = Theme::load_and_watch("assets/theme.toml")?;

// WASM: HTTP polling
let theme = Theme::load_and_poll("https://localhost:3000/theme.toml",
    Duration::from_millis(500))?;

// Embedded: manual reload trigger
let theme = Theme::load("theme.toml")?;
// Later, on button press or signal:
theme.reload()?;
```

### Style Application

```rust
use lumina::{View, Style, StyleOverride, Theme};

fn my_button(theme: &Theme, label: &str) -> View {
    View::new()
        // Base style from theme
        .style(theme.style("button"))
        // State styles from theme (returns Option<StyleOverride>)
        .hover_style(theme.style_override("button.hover"))
        .pressed_style(theme.style_override("button.pressed"))
        .disabled_style(theme.style_override("button.disabled"))
        // Transition from theme or default
        .transition(theme.transition("button").unwrap_or(Transition::SNAPPY))
        // Text (not from theme - structural)
        .text(label)
        // Handlers unchanged - closures work fine
        .on_click(|_| EventResult::Consume)
}
```

### Token Access

```rust
// Direct token access for custom logic
let primary: Color = theme.color("primary")?;
let spacing: f32 = theme.float("space_md")?;
let shadow_offset: [f32; 2] = theme.float2("shadow_offset")?;

// With fallback
let corner = theme.float("corner_radius").unwrap_or(8.0);

// Type-safe token enum (generated or manual)
let primary = theme.get(Token::Primary)?;
```

### Change Notification

```rust
// Callback on theme change
theme.on_change(|changed_keys| {
    println!("Styles changed: {:?}", changed_keys);
    // Trigger re-render
    window.request_redraw();
});

// Or poll for changes
if theme.has_changes() {
    theme.apply_changes();
    // Views will pick up new styles on next frame
}
```

## Internal Architecture

### Relationship to Existing Code

```
┌─────────────────────────────────────────────────────────────┐
│  Theme (NEW - this proposal)                                │
│  - Wraps ThemeFile with Arc<RwLock<>>                       │
│  - Adds file watching                                       │
│  - Adds change notifications                                │
│  - Adds caching                                             │
└─────────────────────────────────────────────────────────────┘
                              │
                              │ wraps
                              ▼
┌─────────────────────────────────────────────────────────────┐
│  ThemeFile (EXISTING - style_format.rs:48)                  │
│  - colors: ColorPalette                                     │
│  - styles: HashMap<String, StyleDef>                        │
│  - from_toml(), to_toml(), get_style()                      │
└─────────────────────────────────────────────────────────────┘
                              │
                              │ contains
                              ▼
┌─────────────────────────────────────────────────────────────┐
│  StyleDef (EXISTING - style_format.rs:208)                  │
│  - All Style properties as Option<T>                        │
│  - to_style(&ColorPalette) -> Style                         │
└─────────────────────────────────────────────────────────────┘
```

### Core Types

```rust
/// A loaded theme with optional hot-reload support.
///
/// This wraps the existing `ThemeFile` from `style_format.rs` and adds:
/// - File watching for automatic reload
/// - Change notification callbacks
/// - Style caching for performance
pub struct Theme {
    /// The underlying theme data (existing type)
    inner: Arc<RwLock<ThemeFile>>,
    /// Source path for reloading
    path: Option<PathBuf>,
    /// Resolved styles cache (avoids re-resolving on every access)
    cache: RefCell<HashMap<String, Style>>,
    /// File watcher handle (desktop only)
    #[cfg(not(target_arch = "wasm32"))]
    watcher: Option<WatcherHandle>,
    /// Change subscribers
    subscribers: Arc<Mutex<Vec<Box<dyn Fn(&[String]) + Send>>>>,
    /// Dirty flag for polling (WASM)
    dirty: AtomicBool,
}

/// A token value before resolution.
#[derive(Clone, Debug)]
pub enum TokenValue {
    Color(Color),
    Float(f32),
    Float2([f32; 2]),
    Float4([f32; 4]),
    String(String),
}

/// A style definition that may contain token references.
#[derive(Clone, Debug)]
struct ParsedStyle {
    /// Raw values, some may be "${token}" references
    properties: HashMap<String, PropertyValue>,
}

#[derive(Clone, Debug)]
enum PropertyValue {
    Literal(TokenValue),
    TokenRef(String),  // "${token_name}"
}
```

### Resolution Pipeline

```
┌──────────────┐     ┌──────────────┐     ┌──────────────┐
│  TOML File   │────▶│  ParsedStyle │────▶│    Style     │
│  (on disk)   │     │  (with refs) │     │  (resolved)  │
└──────────────┘     └──────────────┘     └──────────────┘
                            │                    ▲
                            │    resolve()       │
                            ▼                    │
                     ┌──────────────┐            │
                     │   TokenMap   │────────────┘
                     │  (values)    │
                     └──────────────┘
```

### Hot Reload Flow

```
File Change Detected
        │
        ▼
┌───────────────────┐
│ Parse new TOML    │
│ (in background)   │
└───────────────────┘
        │
        ▼
┌───────────────────┐
│ Diff against old  │
│ (find changed)    │
└───────────────────┘
        │
        ▼
┌───────────────────┐
│ Invalidate cache  │
│ (only changed)    │
└───────────────────┘
        │
        ▼
┌───────────────────┐
│ Notify subscribers│
│ (request redraw)  │
└───────────────────┘
        │
        ▼
┌───────────────────┐
│ Next frame: views │
│ get new styles    │
└───────────────────┘
```

## Platform-Specific Implementation

### Desktop (macOS, Linux, Windows)

```rust
#[cfg(not(target_arch = "wasm32"))]
impl Theme {
    pub fn load_and_watch(path: impl AsRef<Path>) -> Result<Self, ThemeError> {
        let path = path.as_ref().to_owned();
        let theme = Self::load(&path)?;

        // Use `notify` crate for cross-platform file watching
        let (tx, rx) = std::sync::mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |res| {
            if let Ok(event) = res {
                let _ = tx.send(event);
            }
        })?;

        watcher.watch(&path, RecursiveMode::NonRecursive)?;

        // Spawn background thread to process events
        let theme_clone = theme.clone_inner();
        std::thread::spawn(move || {
            for event in rx {
                if matches!(event.kind, EventKind::Modify(_)) {
                    if let Err(e) = theme_clone.reload_from_path(&path) {
                        log::warn!("Theme reload failed: {}", e);
                    }
                }
            }
        });

        Ok(theme)
    }
}
```

### WASM (Browser)

```rust
#[cfg(target_arch = "wasm32")]
impl Theme {
    pub fn load_and_poll(url: &str, interval: Duration) -> Result<Self, ThemeError> {
        let theme = Self::load_from_url_blocking(url)?;

        // Use setInterval for polling
        let theme_clone = theme.clone_inner();
        let url = url.to_owned();

        let closure = Closure::wrap(Box::new(move || {
            wasm_bindgen_futures::spawn_local({
                let theme = theme_clone.clone();
                let url = url.clone();
                async move {
                    if let Ok(new_content) = fetch_text(&url).await {
                        let _ = theme.reload_from_string(&new_content);
                    }
                }
            });
        }) as Box<dyn Fn()>);

        web_sys::window()
            .unwrap()
            .set_interval_with_callback_and_timeout_and_arguments_0(
                closure.as_ref().unchecked_ref(),
                interval.as_millis() as i32,
            )?;

        closure.forget(); // Leak intentionally - runs forever

        Ok(theme)
    }
}
```

### Embedded (No Hot Reload by Default)

```rust
#[cfg(feature = "embedded")]
impl Theme {
    /// Load from path, no automatic watching.
    /// Call `reload()` manually when needed.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ThemeError> {
        let content = std::fs::read_to_string(path)?;
        Self::from_toml(&content)
    }

    /// Explicit reload trigger (e.g., on button press, USB insert)
    pub fn reload(&self) -> Result<(), ThemeError> {
        // Re-read and re-parse
    }
}
```

## Error Handling

### Parse Errors

```rust
#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    #[error("Failed to read theme file: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid TOML: {0}")]
    TomlParse(#[from] toml::de::Error),

    #[error("Invalid token reference '${{{0}}}': token not found")]
    UnknownToken(String),

    #[error("Type mismatch for '{0}': expected {1}, got {2}")]
    TypeMismatch(String, &'static str, &'static str),

    #[error("Invalid color format '{0}': {1}")]
    InvalidColor(String, String),

    #[error("Circular token reference detected: {0}")]
    CircularReference(String),
}
```

### Graceful Degradation

On hot-reload parse error:
1. Log warning with line number
2. Keep previous valid theme
3. Show error in Visual Inspector (if enabled)
4. Do NOT crash the app

```rust
fn reload_from_string(&self, content: &str) -> Result<(), ThemeError> {
    match Self::parse_toml(content) {
        Ok(new_data) => {
            self.apply_changes(new_data);
            Ok(())
        }
        Err(e) => {
            log::warn!("Theme reload failed (keeping previous): {}", e);
            // Optionally notify inspector
            #[cfg(feature = "inspector")]
            self.set_error(Some(e.to_string()));
            Err(e)
        }
    }
}
```

## Integration with Visual Inspector

The Visual Inspector (Phase 11) should integrate with style hot reload:

```
┌─────────────────────────────────────────────────────────┐
│ Visual Inspector (F12)                              [X] │
├─────────────────────────────────────────────────────────┤
│ Selected: button#submit                                 │
├─────────────────────────────────────────────────────────┤
│ Style: "button" (from theme.toml:15)                    │
│                                                         │
│ ┌─ Live Edit ─────────────────────────────────────────┐ │
│ │ background    [#3B82F6    ] ◀─ color picker         │ │
│ │ corner_radius [    8.0    ] ◀─ slider               │ │
│ │ padding       [12.0, 24.0 ]                         │ │
│ │ blur_radius   [   12.0    ] ◀─ slider               │ │
│ └─────────────────────────────────────────────────────┘ │
│                                                         │
│ [Save to theme.toml]  [Reset]  [Copy as TOML]           │
└─────────────────────────────────────────────────────────┘
```

When a value is edited in the inspector:
1. Update the in-memory theme
2. Write back to `theme.toml`
3. File watcher detects change
4. Other running instances pick up the change

## Implementation Phases

### Phase 1: StyleOverride Support

Building on existing `style_format.rs`:

- [ ] Add `StyleOverrideDef` struct (subset of `StyleDef` properties)
- [ ] Extend TOML format: `[styles.button.hover]`, `[styles.button.pressed]`
- [ ] Add `ThemeFile::get_style_override()` method
- [ ] Add transition parsing: `transition = "snappy"` or `transition = { stiffness = 300, damping = 20 }`
- [ ] Unit tests for override parsing

**Deliverable:** Can parse hover/pressed/disabled states from TOML.

### Phase 2: Theme Wrapper with Watching

- [ ] Create `Theme` struct wrapping `ThemeFile` with:
  - `Arc<RwLock<ThemeFile>>` for interior mutability
  - File path storage for reload
  - Subscriber list for change notifications
- [ ] Implement `Theme::load_and_watch()` using `notify` crate
- [ ] Add debouncing (100ms default, configurable)
- [ ] Implement change diffing (track which style names changed)
- [ ] Add `theme.on_change(|changed: &[String]| { ... })`
- [ ] Integration test: modify file, verify callback fires

**Deliverable:** Desktop hot reload works end-to-end.

### Phase 3: WASM Support

- [ ] `Theme::load_from_url()` using `fetch` API
- [ ] `Theme::load_and_poll(url, interval)` for dev servers
- [ ] Optional: WebSocket support for instant updates
- [ ] Trunk dev server integration example
- [ ] Conditional compilation (`#[cfg(target_arch = "wasm32")]`)

**Deliverable:** WASM hot reload works with trunk.

### Phase 4: API Ergonomics & Examples

- [ ] Add `theme.style("name")` → `Style` (panics if missing, for ergonomics)
- [ ] Add `theme.try_style("name")` → `Option<Style>` (explicit fallibility)
- [ ] Add `theme.style_override("name.hover")` → `Option<StyleOverride>`
- [ ] Add `theme.transition("name")` → `Option<Transition>`
- [ ] Create `examples/theme_hot_reload.rs` demo
- [ ] Update existing demos to optionally use theme files
- [ ] Documentation in rustdoc

**Deliverable:** Production-ready, well-documented feature.

## Dependencies

All required dependencies are already in `Cargo.toml` under the `dev-tools` feature:

```toml
# Already present:
serde = { version = "1.0", features = ["derive"], optional = true }
serde_json = { version = "1.0", optional = true }
toml = { version = "0.9.8", optional = true }
notify = { ... }  # File watching

dev-tools = ["dep:serde", "dep:serde_json", "dep:toml", "dep:notify"]
```

No new dependencies required. WASM uses existing `web-sys`/`wasm-bindgen`.

## Example: Full Integration

```rust
use lumina::{Renderer, Theme, View, EventResult, Transition};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Load theme with hot reload
    let theme = Theme::load_and_watch("assets/theme.toml")?;

    // Request redraw on theme change
    let window = /* ... */;
    theme.on_change({
        let window = window.clone();
        move |_| window.request_redraw()
    });

    let mut renderer = Renderer::new(&window)?;

    // App state
    let count = std::cell::Cell::new(0);

    loop {
        // Build UI - styles come from theme, behavior from code
        let root = View::new()
            .style(theme.style("card"))
            .children(vec![
                View::new()
                    .style(theme.style("heading"))
                    .text(&format!("Count: {}", count.get())),

                View::new()
                    .style(theme.style("button"))
                    .hover_style(theme.style_override("button.hover"))
                    .pressed_style(theme.style_override("button.pressed"))
                    .transition(Transition::SNAPPY)
                    .text("Increment")
                    .on_click(|_| {
                        count.set(count.get() + 1);
                        EventResult::Consume
                    }),
            ]);

        renderer.render(&root)?;
    }
}
```

**Workflow:**
1. Run app: `cargo run`
2. Open `assets/theme.toml` in editor
3. Change `button.background` from `#3B82F6` to `#EF4444`
4. Save file
5. App updates instantly - button is now red
6. No rebuild, no restart, sub-100ms feedback

## Non-Goals

This proposal explicitly does NOT include:

- **Code hot reload**: Changing Rust logic still requires rebuild
- **Layout hot reload**: Flexbox/grid rules are compiled (could be Phase 2)
- **Asset hot reload**: Images, fonts, shaders (separate feature)
- **State preservation**: Theme reload doesn't save/restore app state

These may be addressed in future proposals if demand exists.

## Conclusion

Style hot reload provides 80% of the iteration speed benefit with 10% of the complexity of full code hot reload. It:

- Works on all platforms (desktop, WASM, embedded)
- Requires zero API changes
- Has no unsafe code or ABI concerns
- Directly addresses the visual iteration pain point

This should be the Phase 11 priority over the action-driven architecture.

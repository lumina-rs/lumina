# Phase 8: WASM/Web Target

**Goal:** Full browser support with TypeScript interop for User Story 1 (Web WASM Developer).

**New Dependencies:** `wasm-bindgen`, `web-sys`, `js-sys`, `console_error_panic_hook`

---

## 8.1: Add WASM Dependencies

**Cargo.toml additions:**
```toml
[target.'cfg(target_arch = "wasm32")'.dependencies]
wasm-bindgen = "0.2"
wasm-bindgen-futures = "0.4"
web-sys = { version = "0.3", features = [
    "Window",
    "Document",
    "Element",
    "HtmlCanvasElement",
    "WebGl2RenderingContext",
    "Performance",
    "console",
] }
js-sys = "0.3"
console_error_panic_hook = "0.1"

[features]
wasm = ["wasm-bindgen", "web-sys", "js-sys", "console_error_panic_hook"]
```

**Note:** `wgpu` already supports WebGL2/WebGPU via `wgpu/webgl` and `wgpu/webgpu` features.

---

## 8.2: Create WASM-Specific Backend

**New File: `src/backend/web.rs`**

```rust
//! WASM/Web-specific backend implementation

use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, Window};

/// Web-specific renderer context
pub struct WebContext {
    canvas: HtmlCanvasElement,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
}

impl WebContext {
    /// Create a new WebContext from a canvas element ID
    pub async fn from_canvas_id(canvas_id: &str) -> Result<Self, WebError> {
        // Get canvas element
        let window = web_sys::window().ok_or(WebError::NoWindow)?;
        let document = window.document().ok_or(WebError::NoDocument)?;
        let canvas = document
            .get_element_by_id(canvas_id)
            .ok_or(WebError::CanvasNotFound(canvas_id.to_string()))?
            .dyn_into::<HtmlCanvasElement>()
            .map_err(|_| WebError::NotACanvas)?;

        // Create wgpu instance for web
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL,
            ..Default::default()
        });

        // Create surface from canvas
        let surface = instance.create_surface_from_canvas(canvas.clone())?;

        // Request adapter
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .ok_or(WebError::NoAdapter)?;

        // Request device
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await?;

        Ok(Self {
            canvas,
            device,
            queue,
            surface,
        })
    }

    /// Get canvas dimensions in physical pixels
    pub fn physical_size(&self) -> (u32, u32) {
        (self.canvas.width(), self.canvas.height())
    }

    /// Get device pixel ratio for HiDPI
    pub fn device_pixel_ratio(&self) -> f64 {
        web_sys::window()
            .map(|w| w.device_pixel_ratio())
            .unwrap_or(1.0)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("No window object available")]
    NoWindow,
    #[error("No document object available")]
    NoDocument,
    #[error("Canvas element not found: {0}")]
    CanvasNotFound(String),
    #[error("Element is not a canvas")]
    NotACanvas,
    #[error("No suitable graphics adapter found")]
    NoAdapter,
    #[error("Surface creation failed: {0}")]
    Surface(#[from] wgpu::CreateSurfaceError),
    #[error("Device request failed: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
}
```

**Module structure:**
```
src/backend/
├── mod.rs          # Conditionally exports web or desktop
├── renderer.rs     # Desktop renderer (existing)
├── web.rs          # WASM renderer (new)
└── ...
```

**Conditional compilation in `src/backend/mod.rs`:**
```rust
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{WebContext, WebError};

#[cfg(not(target_arch = "wasm32"))]
mod renderer;
#[cfg(not(target_arch = "wasm32"))]
pub use renderer::Renderer;
```

---

## 8.3: Implement JS↔Rust Bridge for State Updates

**New File: `src/bridge.rs`** (WASM-only)

```rust
//! JavaScript interop bridge for state updates

use wasm_bindgen::prelude::*;
use crate::api::Signal;

/// Lumina instance exposed to JavaScript
#[wasm_bindgen]
pub struct LuminaApp {
    // Internal state
    compositor: Compositor,
    signals: HashMap<String, Box<dyn Any>>,
}

#[wasm_bindgen]
impl LuminaApp {
    /// Create a new Lumina app attached to a canvas
    #[wasm_bindgen(constructor)]
    pub async fn new(canvas_id: &str) -> Result<LuminaApp, JsValue> {
        console_error_panic_hook::set_once();

        let context = WebContext::from_canvas_id(canvas_id).await
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        // ... initialize compositor

        Ok(Self {
            compositor,
            signals: HashMap::new(),
        })
    }

    /// Update a signal value from JavaScript
    #[wasm_bindgen]
    pub fn set_signal(&mut self, name: &str, value: JsValue) -> Result<(), JsValue> {
        // Convert JsValue to appropriate Rust type and update signal
        // ...
        Ok(())
    }

    /// Request animation frame
    #[wasm_bindgen]
    pub fn render(&mut self) -> Result<(), JsValue> {
        // Render frame
        // ...
        Ok(())
    }

    /// Get current FPS
    #[wasm_bindgen]
    pub fn fps(&self) -> f64 {
        // Return current frame rate
        60.0
    }
}

/// Typed signal bridge for specific data types
#[wasm_bindgen]
pub struct NumberSignal {
    inner: Signal<f64>,
}

#[wasm_bindgen]
impl NumberSignal {
    #[wasm_bindgen(constructor)]
    pub fn new(initial: f64) -> Self {
        Self { inner: Signal::new(initial) }
    }

    #[wasm_bindgen]
    pub fn get(&self) -> f64 {
        self.inner.get()
    }

    #[wasm_bindgen]
    pub fn set(&self, value: f64) {
        self.inner.set(value);
    }
}
```

---

## 8.4: Browser Accessibility Tree Integration

**Challenge:** AccessKit targets native accessibility APIs. For WASM, we need to sync with ARIA.

**New File: `src/a11y/web.rs`**

```rust
//! Web accessibility bridge using ARIA attributes

use wasm_bindgen::prelude::*;
use web_sys::{Element, Document};
use crate::a11y::{Role, AccessibilityAttrs};

/// Sync Lumina's accessibility tree to DOM ARIA attributes
pub struct WebAccessibilityBridge {
    container: Element,
    shadow_nodes: Vec<Element>,
}

impl WebAccessibilityBridge {
    pub fn new(container: Element) -> Self {
        Self {
            container,
            shadow_nodes: Vec::new(),
        }
    }

    /// Update the DOM with current accessibility state
    pub fn sync(&mut self, nodes: &[AccessibilityAttrs]) {
        // Clear previous shadow nodes
        for node in self.shadow_nodes.drain(..) {
            node.remove();
        }

        // Create visually-hidden DOM nodes for screen readers
        for attrs in nodes {
            let elem = self.create_a11y_element(attrs);
            self.container.append_child(&elem).ok();
            self.shadow_nodes.push(elem);
        }
    }

    fn create_a11y_element(&self, attrs: &AccessibilityAttrs) -> Element {
        let document = web_sys::window().unwrap().document().unwrap();
        let elem = document.create_element("div").unwrap();

        // Set ARIA role
        let role = match attrs.role {
            Role::Button => "button",
            Role::Text => "text",
            Role::Image => "img",
            Role::List => "list",
            Role::ListItem => "listitem",
            // ... map all roles
        };
        elem.set_attribute("role", role).ok();

        // Set label
        if let Some(label) = &attrs.label {
            elem.set_attribute("aria-label", label).ok();
        }

        // Position offscreen but accessible
        elem.set_attribute("style",
            "position:absolute;left:-10000px;width:1px;height:1px;overflow:hidden;"
        ).ok();

        elem
    }
}
```

---

## 8.5: Create Web Demo Example

**New Directory: `examples/web_demo/`**

```
examples/web_demo/
├── Cargo.toml      # Workspace member with wasm features
├── src/
│   └── lib.rs      # WASM entry point
├── index.html      # HTML shell
├── style.css       # Minimal styling
└── Trunk.toml      # Trunk build configuration
```

**`examples/web_demo/Cargo.toml`:**
```toml
[package]
name = "lumina-web-demo"
version = "0.1.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
lumina = { path = "../..", features = ["wasm"] }
wasm-bindgen = "0.2"
wasm-bindgen-futures = "0.4"
web-sys = { version = "0.3", features = ["console"] }
console_error_panic_hook = "0.1"
```

**`examples/web_demo/src/lib.rs`:**
```rust
use wasm_bindgen::prelude::*;
use lumina::{LuminaApp, Color, QuadInstance};

#[wasm_bindgen(start)]
pub async fn main() -> Result<(), JsValue> {
    console_error_panic_hook::set_once();

    let app = LuminaApp::new("lumina-canvas").await?;

    // Create some quads
    let quads = vec![
        QuadInstance::new(100.0, 100.0, 200.0, 150.0)
            .color(Color::from_hex("#3498db"))
            .corner_radius(12.0)
            .shadow(16.0, Color::BLACK.with_alpha(0.2), 0.0, 8.0),
    ];

    // Start render loop
    app.start_loop(move |frame| {
        frame.render_quads(&quads)?;
        Ok(())
    })?;

    Ok(())
}
```

**`examples/web_demo/index.html`:**
```html
<!DOCTYPE html>
<html>
<head>
    <meta charset="utf-8">
    <title>Lumina Web Demo</title>
    <style>
        body { margin: 0; background: #1a1a2e; }
        #lumina-canvas { width: 100vw; height: 100vh; }
    </style>
</head>
<body>
    <canvas id="lumina-canvas"></canvas>
    <link data-trunk rel="rust" href="Cargo.toml" />
</body>
</html>
```

**`examples/web_demo/Trunk.toml`:**
```toml
[build]
target = "index.html"
dist = "dist"

[watch]
watch = ["src", "index.html"]
```

**Build command:** `trunk serve` (auto-reloads on changes)

---

## 8.6: TypeScript Type Definitions

**New File: `examples/web_demo/lumina.d.ts`** (generated or hand-written)

```typescript
declare module 'lumina-wasm' {
    export class LuminaApp {
        constructor(canvasId: string);
        static new(canvasId: string): Promise<LuminaApp>;
        setSignal(name: string, value: any): void;
        render(): void;
        fps(): number;
    }

    export class NumberSignal {
        constructor(initial: number);
        get(): number;
        set(value: number): void;
    }

    export interface QuadStyle {
        x: number;
        y: number;
        width: number;
        height: number;
        color?: string;        // Hex color
        cornerRadius?: number;
        shadow?: {
            blur: number;
            color: string;
            offsetX: number;
            offsetY: number;
        };
    }
}
```

**npm package structure (future):**
```
lumina-wasm/
├── package.json
├── lumina.d.ts
├── lumina_bg.wasm
└── lumina.js
```

---

## 8.7: Framework Integration Documentation

**New File: `docs/WEB_INTEGRATION.md`**

```markdown
# Lumina Web Integration Guide

## React Integration

\`\`\`tsx
import { useEffect, useRef } from 'react';
import init, { LuminaApp } from 'lumina-wasm';

function LuminaCanvas({ data }) {
    const appRef = useRef<LuminaApp | null>(null);

    useEffect(() => {
        async function setup() {
            await init();
            appRef.current = await LuminaApp.new('lumina-canvas');
        }
        setup();

        return () => appRef.current?.destroy();
    }, []);

    useEffect(() => {
        if (appRef.current) {
            appRef.current.setSignal('data', data);
        }
    }, [data]);

    return <canvas id="lumina-canvas" />;
}
\`\`\`

## Vue Integration
...

## Svelte Integration
...
```

---

## Testing Requirements

**Target: 100% coverage for all new code. Minimum 30 new tests.**

### Test Infrastructure Setup

```toml
# Cargo.toml additions for WASM testing
[target.'cfg(target_arch = "wasm32")'.dev-dependencies]
wasm-bindgen-test = "0.3"
web-sys = { version = "0.3", features = ["console"] }
```

### 8.1 Tests: WASM Compilation

```rust
// tests/wasm_compile.rs
// This file exists to ensure WASM target compiles

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::*;
wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen_test]
fn wasm_compiles_with_all_features() {
    // If this test runs, WASM compilation succeeded
    assert!(true);
}

#[wasm_bindgen_test]
fn quad_instance_available_in_wasm() {
    let quad = lumina::QuadInstance::new(0.0, 0.0, 100.0, 100.0);
    assert_eq!(quad.size, [100.0, 100.0]);
}

#[wasm_bindgen_test]
fn color_type_available_in_wasm() {
    let color = lumina::Color::from_hex("#ff0000");
    assert_eq!(color.r, 1.0);
}
```

### 8.2 Tests: WebContext

```rust
// src/backend/web.rs (inline tests)

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    async fn web_context_creation_with_valid_canvas() {
        // Create a test canvas
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas = document.create_element("canvas").unwrap();
        canvas.set_id("test-canvas");
        document.body().unwrap().append_child(&canvas).unwrap();

        let result = WebContext::from_canvas_id("test-canvas").await;
        assert!(result.is_ok());

        // Cleanup
        canvas.remove();
    }

    #[wasm_bindgen_test]
    async fn web_context_invalid_canvas_returns_error() {
        let result = WebContext::from_canvas_id("nonexistent-canvas").await;
        assert!(matches!(result, Err(WebError::CanvasNotFound(_))));
    }

    #[wasm_bindgen_test]
    async fn web_context_wrong_element_type_returns_error() {
        let document = web_sys::window().unwrap().document().unwrap();
        let div = document.create_element("div").unwrap();
        div.set_id("not-a-canvas");
        document.body().unwrap().append_child(&div).unwrap();

        let result = WebContext::from_canvas_id("not-a-canvas").await;
        assert!(matches!(result, Err(WebError::NotACanvas)));

        div.remove();
    }

    #[wasm_bindgen_test]
    fn web_error_display_messages() {
        let err = WebError::CanvasNotFound("my-canvas".to_string());
        assert!(err.to_string().contains("my-canvas"));

        let err = WebError::NoAdapter;
        assert!(err.to_string().contains("adapter"));
    }

    #[wasm_bindgen_test]
    async fn device_pixel_ratio_detected() {
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas = document.create_element("canvas").unwrap();
        canvas.set_id("dpr-test");
        document.body().unwrap().append_child(&canvas).unwrap();

        let ctx = WebContext::from_canvas_id("dpr-test").await.unwrap();
        let dpr = ctx.device_pixel_ratio();
        assert!(dpr >= 1.0); // Should be at least 1.0

        canvas.remove();
    }
}
```

### 8.3 Tests: JS Bridge

```rust
// src/bridge.rs (inline tests)

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn number_signal_get_set() {
        let signal = NumberSignal::new(42.0);
        assert_eq!(signal.get(), 42.0);

        signal.set(100.0);
        assert_eq!(signal.get(), 100.0);
    }

    #[wasm_bindgen_test]
    fn number_signal_handles_special_values() {
        let signal = NumberSignal::new(f64::INFINITY);
        assert!(signal.get().is_infinite());

        signal.set(f64::NAN);
        assert!(signal.get().is_nan());

        signal.set(f64::MIN);
        assert_eq!(signal.get(), f64::MIN);

        signal.set(f64::MAX);
        assert_eq!(signal.get(), f64::MAX);
    }

    #[wasm_bindgen_test]
    async fn lumina_app_creation() {
        // Setup test canvas
        let document = web_sys::window().unwrap().document().unwrap();
        let canvas = document.create_element("canvas").unwrap();
        canvas.set_id("app-test");
        document.body().unwrap().append_child(&canvas).unwrap();

        let app = LuminaApp::new("app-test").await;
        assert!(app.is_ok());

        canvas.remove();
    }

    #[wasm_bindgen_test]
    fn set_signal_with_various_js_types() {
        // Test that JsValue conversion works
        let mut app = create_test_app();

        // Number
        app.set_signal("count", JsValue::from(42.0)).unwrap();

        // String
        app.set_signal("name", JsValue::from("test")).unwrap();

        // Boolean
        app.set_signal("active", JsValue::from(true)).unwrap();
    }
}
```

### 8.4 Tests: Web Accessibility

```rust
// src/a11y/web.rs (inline tests)

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn accessibility_bridge_creates_aria_elements() {
        let document = web_sys::window().unwrap().document().unwrap();
        let container = document.create_element("div").unwrap();
        container.set_id("a11y-container");
        document.body().unwrap().append_child(&container).unwrap();

        let container_elem = document.get_element_by_id("a11y-container").unwrap();
        let mut bridge = WebAccessibilityBridge::new(container_elem);

        let nodes = vec![
            AccessibilityAttrs {
                role: Role::Button,
                label: Some("Click me".to_string()),
                ..Default::default()
            },
        ];

        bridge.sync(&nodes);

        // Check that ARIA element was created
        let aria_elem = container.first_child().unwrap();
        let elem = aria_elem.dyn_ref::<web_sys::Element>().unwrap();
        assert_eq!(elem.get_attribute("role").unwrap(), "button");
        assert_eq!(elem.get_attribute("aria-label").unwrap(), "Click me");

        container.remove();
    }

    #[wasm_bindgen_test]
    fn role_to_aria_mapping() {
        assert_eq!(role_to_aria_string(Role::Button), "button");
        assert_eq!(role_to_aria_string(Role::Text), "text");
        assert_eq!(role_to_aria_string(Role::Image), "img");
        assert_eq!(role_to_aria_string(Role::List), "list");
        assert_eq!(role_to_aria_string(Role::ListItem), "listitem");
    }

    #[wasm_bindgen_test]
    fn sync_clears_previous_nodes() {
        let document = web_sys::window().unwrap().document().unwrap();
        let container = document.create_element("div").unwrap();
        document.body().unwrap().append_child(&container).unwrap();

        let mut bridge = WebAccessibilityBridge::new(container.clone());

        // First sync
        bridge.sync(&vec![AccessibilityAttrs::default(); 3]);
        assert_eq!(container.child_element_count(), 3);

        // Second sync with fewer nodes
        bridge.sync(&vec![AccessibilityAttrs::default(); 1]);
        assert_eq!(container.child_element_count(), 1);

        container.remove();
    }
}
```

### 8.5 Tests: Web Demo Integration

```rust
// tests/wasm_integration.rs

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::*;
use lumina::web::*;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen_test]
async fn full_render_cycle() {
    let (canvas, _cleanup) = create_test_canvas("render-cycle");

    let ctx = WebContext::from_canvas_id("render-cycle").await.unwrap();

    let quads = vec![
        lumina::QuadInstance::new(10.0, 10.0, 100.0, 100.0)
            .color(lumina::Color::RED),
    ];

    // This should not panic
    ctx.render(&quads).unwrap();
}

#[wasm_bindgen_test]
async fn resize_handling() {
    let (canvas, _cleanup) = create_test_canvas("resize-test");

    let mut ctx = WebContext::from_canvas_id("resize-test").await.unwrap();

    // Initial size
    assert_eq!(ctx.physical_size(), (300, 150)); // Default canvas size

    // Resize canvas
    canvas.set_width(800);
    canvas.set_height(600);

    ctx.handle_resize();
    assert_eq!(ctx.physical_size(), (800, 600));
}

#[wasm_bindgen_test]
fn performance_timing_available() {
    let window = web_sys::window().unwrap();
    let performance = window.performance().unwrap();
    let now = performance.now();
    assert!(now >= 0.0);
}

// Helper to create and cleanup test canvases
fn create_test_canvas(id: &str) -> (web_sys::HtmlCanvasElement, impl Drop) {
    let document = web_sys::window().unwrap().document().unwrap();
    let canvas = document
        .create_element("canvas")
        .unwrap()
        .dyn_into::<web_sys::HtmlCanvasElement>()
        .unwrap();
    canvas.set_id(id);
    document.body().unwrap().append_child(&canvas).unwrap();

    struct Cleanup(web_sys::HtmlCanvasElement);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            self.0.remove();
        }
    }

    (canvas.clone(), Cleanup(canvas))
}
```

### 8.6 Tests: TypeScript Type Compatibility

```rust
// tests/wasm_typescript_compat.rs
// These tests verify the shape of exported types matches TypeScript definitions

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::*;
use wasm_bindgen::JsValue;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen_test]
fn lumina_app_has_expected_methods() {
    // Verify the wasm-bindgen exports match TypeScript definitions
    let app_proto = js_sys::Reflect::get(
        &JsValue::from(lumina::web::LuminaApp::prototype()),
        &JsValue::from("setSignal"),
    );
    assert!(app_proto.is_ok());
}

#[wasm_bindgen_test]
fn number_signal_is_constructible() {
    // TypeScript: new NumberSignal(42)
    let signal = lumina::web::NumberSignal::new(42.0);
    assert_eq!(signal.get(), 42.0);
}
```

### Browser Compatibility Tests

```rust
// tests/wasm_browser_compat.rs

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen_test]
fn webgl2_context_available() {
    let document = web_sys::window().unwrap().document().unwrap();
    let canvas = document
        .create_element("canvas")
        .unwrap()
        .dyn_into::<web_sys::HtmlCanvasElement>()
        .unwrap();

    let context = canvas.get_context("webgl2").unwrap();
    assert!(context.is_some(), "WebGL2 should be available");
}

#[wasm_bindgen_test]
fn request_animation_frame_available() {
    let window = web_sys::window().unwrap();
    // This should not panic
    let _id = window.request_animation_frame(
        &js_sys::Function::new_no_args("")
    ).unwrap();
}
```

### Test CI Configuration

```yaml
# .github/workflows/wasm-tests.yml
wasm-tests:
  runs-on: ubuntu-latest
  steps:
    - uses: actions/checkout@v4

    - name: Install wasm-pack
      run: cargo install wasm-pack

    - name: Install Chrome
      uses: browser-actions/setup-chrome@latest

    - name: Run WASM tests (Chrome)
      run: |
        wasm-pack test --headless --chrome --features wasm

    - name: Run WASM tests (Firefox)
      run: |
        wasm-pack test --headless --firefox --features wasm
```

### Test Coverage Checklist

- [ ] WASM compilation succeeds
- [ ] `WebContext::from_canvas_id()` - valid canvas
- [ ] `WebContext::from_canvas_id()` - invalid canvas ID
- [ ] `WebContext::from_canvas_id()` - wrong element type
- [ ] `WebError` - all variants have descriptive messages
- [ ] `LuminaApp::new()` - successful creation
- [ ] `LuminaApp::set_signal()` - various JS types
- [ ] `NumberSignal` - get/set operations
- [ ] `NumberSignal` - special float values (NaN, Infinity)
- [ ] `WebAccessibilityBridge::sync()` - creates ARIA elements
- [ ] `WebAccessibilityBridge::sync()` - clears previous elements
- [ ] Role to ARIA string mapping complete
- [ ] Full render cycle doesn't panic
- [ ] Resize handling works
- [ ] WebGL2 context available in test browser
- [ ] Doc tests compile in WASM target

---

## Verification Checklist

- [ ] `cargo build --target wasm32-unknown-unknown` succeeds
- [ ] `trunk serve` in web_demo launches browser
- [ ] Renders quads with WebGL2 fallback
- [ ] Works in Chrome, Firefox, Safari
- [ ] TypeScript types match Rust API
- [ ] Accessibility nodes appear in browser dev tools
- [ ] Performance: 60fps with 1000+ quads

---

## Phase 7 Review (Required After Completion)

After completing Phase 8, apply the [Phase 7 Review Process](./PHASE_7_API_ERGONOMICS.md#phase-7-review-process) to all new types.

### Types to Review

| Type | File | Review Focus |
|------|------|--------------|
| `WebContext` | `src/backend/web.rs` | Builder pattern, Result on creation |
| `WebError` | `src/backend/web.rs` | thiserror derive, actionable messages |
| `LuminaApp` | `src/bridge.rs` | wasm_bindgen exports, constructor pattern |
| `NumberSignal` | `src/bridge.rs` | Consistent with `Signal<T>` |
| `WebAccessibilityBridge` | `src/a11y/web.rs` | Follows a11y module patterns |

### Re-exports Required

Add to `src/lib.rs`:
```rust
#[cfg(target_arch = "wasm32")]
pub mod web {
    pub use crate::backend::web::{WebContext, WebError};
    pub use crate::bridge::{LuminaApp, NumberSignal};
}
```

### Sign-off Checklist

- [ ] All fallible operations return `Result`
- [ ] All types re-exported from crate root (feature-gated)
- [ ] Builder patterns where appropriate
- [ ] Naming consistent with desktop APIs
- [ ] Documentation complete

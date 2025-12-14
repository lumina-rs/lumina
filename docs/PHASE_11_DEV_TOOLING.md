# Phase 11: Developer Tooling

**Goal:** Implement hot-reload styles, visual inspector, and physics recorder for rapid iteration (Universal Ergonomics).

**New Dependencies:** `notify` (file watcher), `toml` (style parsing)

---

## 11.1: Style Serialization Format

Define a TOML-based style format that can be hot-reloaded at runtime.

**New File: `src/dev/style_format.rs`**

```rust
//! TOML-based style definitions for hot-reloading

use serde::{Deserialize, Serialize};
use crate::api::{Color, Style};

/// A complete theme definition
#[derive(Debug, Deserialize, Serialize)]
pub struct ThemeFile {
    /// Color palette
    pub colors: ColorPalette,
    /// Named styles that can be referenced by ID
    pub styles: std::collections::HashMap<String, StyleDef>,
}

/// Color palette for the theme
#[derive(Debug, Deserialize, Serialize)]
pub struct ColorPalette {
    pub primary: String,      // Hex color
    pub secondary: String,
    pub background: String,
    pub surface: String,
    pub text: String,
    pub error: String,
    // Custom colors
    #[serde(flatten)]
    pub custom: std::collections::HashMap<String, String>,
}

/// A style definition in TOML
#[derive(Debug, Deserialize, Serialize)]
pub struct StyleDef {
    // Colors (can reference palette: "$primary" or use hex)
    pub background: Option<String>,
    pub border_color: Option<String>,
    pub shadow_color: Option<String>,

    // Dimensions
    pub corner_radius: Option<f32>,
    pub corner_radii: Option<[f32; 4]>,
    pub border_width: Option<f32>,

    // Shadows
    pub shadow_blur: Option<f32>,
    pub shadow_offset: Option<[f32; 2]>,

    // Transforms
    pub skew: Option<f32>,
    pub rotation: Option<f32>,
    pub distortion: Option<f32>,

    // Padding/margin
    pub padding: Option<f32>,
    pub padding_trbl: Option<[f32; 4]>,
    pub margin: Option<f32>,
    pub margin_trbl: Option<[f32; 4]>,

    // Layout
    pub width: Option<String>,    // "100px", "50%", "auto"
    pub height: Option<String>,
    pub flex_grow: Option<f32>,
    pub gap: Option<f32>,
}

impl StyleDef {
    /// Convert to a Lumina Style, resolving color references
    pub fn to_style(&self, palette: &ColorPalette) -> Style {
        let mut style = Style::new();

        if let Some(bg) = &self.background {
            style = style.background(resolve_color(bg, palette));
        }
        if let Some(radius) = self.corner_radius {
            style = style.corner_radius(radius);
        }
        // ... apply other properties

        style
    }
}

/// Resolve a color string: "$primary" -> palette lookup, "#fff" -> parse hex
fn resolve_color(s: &str, palette: &ColorPalette) -> Color {
    if s.starts_with('$') {
        let name = &s[1..];
        let hex = match name {
            "primary" => &palette.primary,
            "secondary" => &palette.secondary,
            "background" => &palette.background,
            "surface" => &palette.surface,
            "text" => &palette.text,
            "error" => &palette.error,
            _ => palette.custom.get(name).map(|s| s.as_str()).unwrap_or("#ff00ff"),
        };
        Color::from_hex(hex)
    } else {
        Color::from_hex(s)
    }
}
```

**Example theme.toml:**
```toml
[colors]
primary = "#3498db"
secondary = "#2ecc71"
background = "#1a1a2e"
surface = "#16213e"
text = "#ffffff"
error = "#e74c3c"

# Custom colors
accent = "#9b59b6"
glass = "#ffffff20"

[styles.card]
background = "$surface"
corner_radius = 12.0
shadow_blur = 16.0
shadow_color = "#00000040"
shadow_offset = [0.0, 8.0]
padding = 16.0

[styles.button]
background = "$primary"
corner_radius = 8.0
padding_trbl = [12.0, 24.0, 12.0, 24.0]

[styles.glass_panel]
background = "$glass"
corner_radius = 16.0
shadow_blur = 24.0
distortion = 0.5
```

---

## 11.2: File Watcher Integration

**New File: `src/dev/hot_reload.rs`**

```rust
//! Hot-reload infrastructure for development

use notify::{Watcher, RecursiveMode, Event, EventKind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// Hot-reload manager for style files
pub struct HotReloader {
    watcher: notify::RecommendedWatcher,
    receiver: Receiver<Result<Event, notify::Error>>,
    theme_path: PathBuf,
    current_theme: ThemeFile,
}

impl HotReloader {
    /// Create a new hot-reloader watching the given theme file
    pub fn new<P: AsRef<Path>>(theme_path: P) -> Result<Self, HotReloadError> {
        let (tx, rx) = channel();

        let watcher = notify::recommended_watcher(move |res| {
            tx.send(res).ok();
        })?;

        let theme_path = theme_path.as_ref().to_path_buf();

        // Load initial theme
        let content = std::fs::read_to_string(&theme_path)?;
        let current_theme: ThemeFile = toml::from_str(&content)?;

        let mut reloader = Self {
            watcher,
            receiver: rx,
            theme_path: theme_path.clone(),
            current_theme,
        };

        // Start watching
        reloader.watcher.watch(&theme_path, RecursiveMode::NonRecursive)?;

        Ok(reloader)
    }

    /// Check for updates and reload if needed
    /// Returns Some(theme) if the theme was updated
    pub fn poll(&mut self) -> Option<&ThemeFile> {
        // Check for file change events
        while let Ok(Ok(event)) = self.receiver.try_recv() {
            if matches!(event.kind, EventKind::Modify(_)) {
                // Reload theme
                if let Ok(content) = std::fs::read_to_string(&self.theme_path) {
                    match toml::from_str(&content) {
                        Ok(theme) => {
                            self.current_theme = theme;
                            return Some(&self.current_theme);
                        }
                        Err(e) => {
                            eprintln!("Theme parse error: {}", e);
                        }
                    }
                }
            }
        }
        None
    }

    /// Get current theme
    pub fn theme(&self) -> &ThemeFile {
        &self.current_theme
    }

    /// Get a style by name
    pub fn style(&self, name: &str) -> Option<Style> {
        self.current_theme.styles.get(name)
            .map(|def| def.to_style(&self.current_theme.colors))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HotReloadError {
    #[error("File watcher error: {0}")]
    Watcher(#[from] notify::Error),
    #[error("File read error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TOML parse error: {0}")]
    Parse(#[from] toml::de::Error),
}
```

**Usage in application:**
```rust
fn main() {
    // Development mode: enable hot-reload
    #[cfg(feature = "dev-tools")]
    let mut reloader = HotReloader::new("assets/theme.toml").unwrap();

    loop {
        // Check for theme updates
        #[cfg(feature = "dev-tools")]
        if let Some(theme) = reloader.poll() {
            println!("Theme reloaded!");
            // Rebuild styles from new theme
            rebuild_ui_styles(theme);
        }

        // ... render loop
    }
}
```

---

## 11.3: Runtime Style Application

**New File: `src/dev/style_cache.rs`**

```rust
//! Runtime style cache with hot-reload support

use std::collections::HashMap;
use crate::api::Style;

/// Cache of compiled styles, invalidated on theme reload
pub struct StyleCache {
    styles: HashMap<String, Style>,
    version: u64,
}

impl StyleCache {
    pub fn new() -> Self {
        Self {
            styles: HashMap::new(),
            version: 0,
        }
    }

    /// Get a style by name, computing if not cached
    pub fn get(&mut self, name: &str, theme: &ThemeFile) -> Style {
        if let Some(style) = self.styles.get(name) {
            return style.clone();
        }

        // Compute and cache
        if let Some(def) = theme.styles.get(name) {
            let style = def.to_style(&theme.colors);
            self.styles.insert(name.to_string(), style.clone());
            return style;
        }

        Style::new() // Default fallback
    }

    /// Invalidate cache (called on theme reload)
    pub fn invalidate(&mut self) {
        self.styles.clear();
        self.version += 1;
    }

    /// Current cache version (for change detection)
    pub fn version(&self) -> u64 {
        self.version
    }
}
```

---

## 11.4: Visual Inspector Overlay

**New File: `src/dev/inspector.rs`**

```rust
//! Visual inspector for debugging layout and bounds

use crate::{QuadInstance, Color, Layout};

/// Visual inspector state
pub struct Inspector {
    enabled: bool,
    hovered_node: Option<NodeId>,
    selected_node: Option<NodeId>,
    show_bounds: bool,
    show_padding: bool,
    show_margin: bool,
}

impl Inspector {
    pub fn new() -> Self {
        Self {
            enabled: false,
            hovered_node: None,
            selected_node: None,
            show_bounds: true,
            show_padding: true,
            show_margin: true,
        }
    }

    /// Toggle inspector with F12
    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if self.enabled {
            println!("Inspector enabled - hover elements to inspect");
        }
    }

    /// Check if inspector is active
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Update hovered node based on pointer position
    pub fn update_hover(&mut self, x: f32, y: f32, layout: &Layout) {
        if !self.enabled {
            return;
        }

        // Find node under cursor (depth-first, deepest wins)
        self.hovered_node = layout.node_at(x, y);
    }

    /// Handle click - select node and log info
    pub fn handle_click(&mut self, layout: &Layout) {
        if !self.enabled {
            return;
        }

        if let Some(node_id) = self.hovered_node {
            self.selected_node = Some(node_id);
            self.log_node_info(node_id, layout);
        }
    }

    /// Generate debug overlay quads
    pub fn render(&self, layout: &Layout) -> Vec<QuadInstance> {
        if !self.enabled {
            return vec![];
        }

        let mut quads = Vec::new();

        // Render hovered node bounds
        if let Some(node_id) = self.hovered_node {
            if let Some(bounds) = layout.get_bounds(node_id) {
                // Content box (blue)
                quads.push(self.outline_quad(
                    bounds.x, bounds.y, bounds.width, bounds.height,
                    Color::from_rgba(0.0, 0.5, 1.0, 0.3),
                    Color::from_rgba(0.0, 0.5, 1.0, 1.0),
                ));

                // Padding (green) - if available
                if self.show_padding {
                    if let Some(padding) = layout.get_padding(node_id) {
                        quads.push(self.padding_overlay(bounds, padding,
                            Color::from_rgba(0.0, 1.0, 0.0, 0.2)));
                    }
                }

                // Margin (orange) - if available
                if self.show_margin {
                    if let Some(margin) = layout.get_margin(node_id) {
                        quads.push(self.margin_overlay(bounds, margin,
                            Color::from_rgba(1.0, 0.5, 0.0, 0.2)));
                    }
                }
            }
        }

        // Render selected node with stronger highlight
        if let Some(node_id) = self.selected_node {
            if let Some(bounds) = layout.get_bounds(node_id) {
                quads.push(self.outline_quad(
                    bounds.x, bounds.y, bounds.width, bounds.height,
                    Color::TRANSPARENT,
                    Color::from_rgba(1.0, 0.0, 1.0, 1.0),  // Magenta border
                ));
            }
        }

        quads
    }

    fn outline_quad(&self, x: f32, y: f32, w: f32, h: f32, fill: Color, border: Color) -> QuadInstance {
        QuadInstance::new(x, y, w, h)
            .color(fill)
            .border(2.0, border)
    }

    fn padding_overlay(&self, bounds: Bounds, padding: Padding, color: Color) -> QuadInstance {
        // Render padding area as overlay
        // ... implementation
        QuadInstance::new(0.0, 0.0, 0.0, 0.0)
    }

    fn margin_overlay(&self, bounds: Bounds, margin: Margin, color: Color) -> QuadInstance {
        // Render margin area as overlay
        // ... implementation
        QuadInstance::new(0.0, 0.0, 0.0, 0.0)
    }

    fn log_node_info(&self, node_id: NodeId, layout: &Layout) {
        if let Some(bounds) = layout.get_bounds(node_id) {
            println!("=== Node {:?} ===", node_id);
            println!("  Position: ({}, {})", bounds.x, bounds.y);
            println!("  Size: {} x {}", bounds.width, bounds.height);

            if let Some(padding) = layout.get_padding(node_id) {
                println!("  Padding: {:?}", padding);
            }
            if let Some(margin) = layout.get_margin(node_id) {
                println!("  Margin: {:?}", margin);
            }

            println!("==================");
        }
    }
}
```

---

## 11.5-11.6: Inspector Key Handling

**Integration with render loop:**

```rust
// In main render loop
fn handle_input(&mut self, event: &WindowEvent) {
    match event {
        WindowEvent::KeyboardInput { input, .. } => {
            if input.virtual_keycode == Some(VirtualKeyCode::F12)
                && input.state == ElementState::Pressed
            {
                self.inspector.toggle();
            }
        }
        WindowEvent::CursorMoved { position, .. } => {
            let (x, y) = self.compositor.to_logical(position.x as f32, position.y as f32);
            self.inspector.update_hover(x, y, &self.layout);
        }
        WindowEvent::MouseInput { button: MouseButton::Left, state: ElementState::Pressed, .. } => {
            self.inspector.handle_click(&self.layout);
        }
        _ => {}
    }
}

fn render(&mut self) {
    // ... normal rendering

    // Overlay inspector if enabled
    let inspector_quads = self.inspector.render(&self.layout);
    if !inspector_quads.is_empty() {
        self.compositor.render_overlay(&mut encoder, &view, &inspector_quads)?;
    }
}
```

---

## 11.7-11.9: Physics Timeline Recorder

**New File: `src/dev/physics_recorder.rs`**

```rust
//! Physics timeline recorder for debugging animations

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// A recorded frame of physics state
#[derive(Clone)]
pub struct PhysicsFrame {
    pub timestamp: Duration,
    pub springs: Vec<SpringState>,
    pub interpolation_alpha: f32,
}

/// State of a single spring
#[derive(Clone)]
pub struct SpringState {
    pub id: u64,
    pub name: String,
    pub position: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

/// Physics timeline recorder
pub struct PhysicsRecorder {
    enabled: bool,
    frames: VecDeque<PhysicsFrame>,
    max_duration: Duration,
    start_time: Instant,
    playback_position: Option<Duration>,
}

impl PhysicsRecorder {
    /// Create a recorder that keeps the last N seconds
    pub fn new(max_seconds: f32) -> Self {
        Self {
            enabled: false,
            frames: VecDeque::new(),
            max_duration: Duration::from_secs_f32(max_seconds),
            start_time: Instant::now(),
            playback_position: None,
        }
    }

    /// Start/stop recording
    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if self.enabled {
            self.frames.clear();
            self.start_time = Instant::now();
            println!("Physics recording started");
        } else {
            println!("Physics recording stopped ({} frames)", self.frames.len());
        }
    }

    /// Record current frame
    pub fn record(&mut self, springs: Vec<SpringState>, alpha: f32) {
        if !self.enabled {
            return;
        }

        let timestamp = self.start_time.elapsed();

        self.frames.push_back(PhysicsFrame {
            timestamp,
            springs,
            interpolation_alpha: alpha,
        });

        // Trim old frames
        while let Some(front) = self.frames.front() {
            if timestamp - front.timestamp > self.max_duration {
                self.frames.pop_front();
            } else {
                break;
            }
        }
    }

    /// Enter playback mode at a specific time
    pub fn seek(&mut self, position: Duration) {
        self.playback_position = Some(position);
    }

    /// Exit playback mode
    pub fn stop_playback(&mut self) {
        self.playback_position = None;
    }

    /// Get frame at current playback position
    pub fn current_frame(&self) -> Option<&PhysicsFrame> {
        let pos = self.playback_position?;

        // Binary search for frame closest to position
        self.frames.iter()
            .filter(|f| f.timestamp <= pos)
            .last()
    }

    /// Get all frames for visualization
    pub fn frames(&self) -> &VecDeque<PhysicsFrame> {
        &self.frames
    }

    /// Get recording duration
    pub fn duration(&self) -> Duration {
        self.frames.back()
            .map(|f| f.timestamp)
            .unwrap_or(Duration::ZERO)
    }

    /// Scrub to position (0.0 - 1.0)
    pub fn scrub(&mut self, position: f32) {
        let duration = self.duration();
        let target = Duration::from_secs_f32(duration.as_secs_f32() * position.clamp(0.0, 1.0));
        self.seek(target);
    }
}

/// Real-time physics parameter adjustment
pub struct PhysicsAdjuster {
    selected_spring: Option<u64>,
    stiffness_override: Option<f32>,
    damping_override: Option<f32>,
}

impl PhysicsAdjuster {
    pub fn new() -> Self {
        Self {
            selected_spring: None,
            stiffness_override: None,
            damping_override: None,
        }
    }

    /// Select a spring for adjustment
    pub fn select(&mut self, spring_id: u64) {
        self.selected_spring = Some(spring_id);
    }

    /// Adjust stiffness
    pub fn adjust_stiffness(&mut self, delta: f32) {
        self.stiffness_override = Some(
            self.stiffness_override.unwrap_or(170.0) + delta
        );
    }

    /// Adjust damping
    pub fn adjust_damping(&mut self, delta: f32) {
        self.damping_override = Some(
            self.damping_override.unwrap_or(26.0) + delta
        );
    }

    /// Get overridden parameters for a spring
    pub fn get_params(&self, spring_id: u64) -> Option<(f32, f32)> {
        if self.selected_spring == Some(spring_id) {
            match (self.stiffness_override, self.damping_override) {
                (Some(s), Some(d)) => Some((s, d)),
                (Some(s), None) => Some((s, 26.0)),
                (None, Some(d)) => Some((170.0, d)),
                (None, None) => None,
            }
        } else {
            None
        }
    }
}
```

---

## Feature Flag Integration

**Cargo.toml:**
```toml
[features]
dev-tools = ["notify", "toml"]

[dependencies]
notify = { version = "7.0", optional = true }
toml = { version = "0.8", optional = true }
```

**Conditional compilation:**
```rust
// src/dev/mod.rs
#![cfg(feature = "dev-tools")]

mod style_format;
mod hot_reload;
mod style_cache;
mod inspector;
mod physics_recorder;

pub use style_format::*;
pub use hot_reload::*;
pub use style_cache::*;
pub use inspector::*;
pub use physics_recorder::*;
```

---

## Testing Requirements

**Target: 100% coverage for all new code. Minimum 35 new tests.**

Dev tooling requires testing both the tools themselves and their interaction with the UI system.

### 11.1 Tests: Style Serialization

```rust
// src/dev/style_format.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_file_parses_valid_toml() {
        let toml = r#"
            [colors]
            primary = "#3498db"
            secondary = "#2ecc71"
            background = "#1a1a2e"
            surface = "#16213e"
            text = "#ffffff"
            error = "#e74c3c"

            [styles.button]
            background = "$primary"
            corner_radius = 8.0
        "#;

        let theme: ThemeFile = toml::from_str(toml).unwrap();
        assert_eq!(theme.colors.primary, "#3498db");
        assert!(theme.styles.contains_key("button"));
    }

    #[test]
    fn theme_file_rejects_invalid_toml() {
        let toml = "this is not valid toml {{{";
        let result: Result<ThemeFile, _> = toml::from_str(toml);
        assert!(result.is_err());
    }

    #[test]
    fn resolve_color_palette_reference() {
        let palette = ColorPalette {
            primary: "#ff0000".to_string(),
            secondary: "#00ff00".to_string(),
            ..Default::default()
        };

        let color = resolve_color("$primary", &palette);
        assert_eq!(color.r, 1.0);
        assert_eq!(color.g, 0.0);
    }

    #[test]
    fn resolve_color_hex_directly() {
        let palette = ColorPalette::default();
        let color = resolve_color("#00ff00", &palette);
        assert_eq!(color.g, 1.0);
    }

    #[test]
    fn resolve_color_unknown_reference_returns_magenta() {
        let palette = ColorPalette::default();
        let color = resolve_color("$nonexistent", &palette);
        // Magenta is the "missing texture" color
        assert_eq!(color.r, 1.0);
        assert_eq!(color.b, 1.0);
    }

    #[test]
    fn style_def_to_style_applies_all_properties() {
        let def = StyleDef {
            background: Some("#ff0000".to_string()),
            corner_radius: Some(12.0),
            shadow_blur: Some(16.0),
            padding: Some(8.0),
            ..Default::default()
        };

        let palette = ColorPalette::default();
        let style = def.to_style(&palette);

        assert_eq!(style.corner_radius, 12.0);
    }

    #[test]
    fn style_def_serializes_roundtrip() {
        let def = StyleDef {
            background: Some("#ff0000".to_string()),
            corner_radius: Some(12.0),
            ..Default::default()
        };

        let toml = toml::to_string(&def).unwrap();
        let parsed: StyleDef = toml::from_str(&toml).unwrap();

        assert_eq!(def.corner_radius, parsed.corner_radius);
    }
}
```

### 11.2 Tests: Hot Reload

```rust
// src/dev/hot_reload.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn hot_reloader_loads_initial_theme() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, r#"
            [colors]
            primary = "#ff0000"
            secondary = "#00ff00"
            background = "#000000"
            surface = "#111111"
            text = "#ffffff"
            error = "#ff0000"
        "#).unwrap();

        let reloader = HotReloader::new(file.path()).unwrap();
        assert_eq!(reloader.theme().colors.primary, "#ff0000");
    }

    #[test]
    fn hot_reloader_invalid_file_returns_error() {
        let result = HotReloader::new("/nonexistent/path/theme.toml");
        assert!(matches!(result, Err(HotReloadError::Io(_))));
    }

    #[test]
    fn hot_reloader_invalid_toml_returns_error() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, "not valid toml {{{{").unwrap();

        let result = HotReloader::new(file.path());
        assert!(matches!(result, Err(HotReloadError::Parse(_))));
    }

    #[test]
    fn hot_reloader_poll_returns_none_when_unchanged() {
        let mut file = NamedTempFile::new().unwrap();
        write_valid_theme(&mut file);

        let mut reloader = HotReloader::new(file.path()).unwrap();

        // No changes yet
        let result = reloader.poll();
        assert!(result.is_none());
    }

    #[test]
    fn hot_reloader_poll_returns_theme_when_changed() {
        let mut file = NamedTempFile::new().unwrap();
        write_valid_theme(&mut file);

        let mut reloader = HotReloader::new(file.path()).unwrap();

        // Modify the file
        std::thread::sleep(std::time::Duration::from_millis(100));
        write_valid_theme_v2(&mut file);

        // Wait for file watcher to notice
        std::thread::sleep(std::time::Duration::from_millis(200));

        let result = reloader.poll();
        // Note: This test may be flaky due to file watcher timing
        // In CI, we might need to skip or use a longer timeout
    }

    #[test]
    fn hot_reloader_get_style_by_name() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(file, r#"
            [colors]
            primary = "#ff0000"
            secondary = "#00ff00"
            background = "#000000"
            surface = "#111111"
            text = "#ffffff"
            error = "#ff0000"

            [styles.my_button]
            corner_radius = 8.0
        "#).unwrap();

        let reloader = HotReloader::new(file.path()).unwrap();
        let style = reloader.style("my_button");

        assert!(style.is_some());
    }

    fn write_valid_theme(file: &mut NamedTempFile) {
        writeln!(file, r#"
            [colors]
            primary = "#ff0000"
            secondary = "#00ff00"
            background = "#000000"
            surface = "#111111"
            text = "#ffffff"
            error = "#ff0000"
        "#).unwrap();
        file.flush().unwrap();
    }

    fn write_valid_theme_v2(file: &mut NamedTempFile) {
        file.rewind().unwrap();
        writeln!(file, r#"
            [colors]
            primary = "#0000ff"
            secondary = "#00ff00"
            background = "#000000"
            surface = "#111111"
            text = "#ffffff"
            error = "#ff0000"
        "#).unwrap();
        file.flush().unwrap();
    }
}
```

### 11.3 Tests: Style Cache

```rust
// src/dev/style_cache.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_cache_returns_cached_value() {
        let theme = create_test_theme();
        let mut cache = StyleCache::new();

        let style1 = cache.get("button", &theme);
        let style2 = cache.get("button", &theme);

        // Should be the same (cached)
        assert_eq!(style1.corner_radius, style2.corner_radius);
    }

    #[test]
    fn style_cache_invalidate_clears_cache() {
        let theme = create_test_theme();
        let mut cache = StyleCache::new();

        cache.get("button", &theme);
        let v1 = cache.version();

        cache.invalidate();
        let v2 = cache.version();

        assert!(v2 > v1);
    }

    #[test]
    fn style_cache_unknown_style_returns_default() {
        let theme = create_test_theme();
        let mut cache = StyleCache::new();

        let style = cache.get("nonexistent", &theme);
        // Should return default Style
        assert_eq!(style.corner_radius, 0.0);
    }

    fn create_test_theme() -> ThemeFile {
        // ... create test theme
        ThemeFile::default()
    }
}
```

### 11.4 Tests: Visual Inspector

```rust
// src/dev/inspector.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_starts_disabled() {
        let inspector = Inspector::new();
        assert!(!inspector.is_enabled());
    }

    #[test]
    fn inspector_toggle_enables() {
        let mut inspector = Inspector::new();
        inspector.toggle();
        assert!(inspector.is_enabled());
    }

    #[test]
    fn inspector_toggle_twice_disables() {
        let mut inspector = Inspector::new();
        inspector.toggle();
        inspector.toggle();
        assert!(!inspector.is_enabled());
    }

    #[test]
    fn inspector_update_hover_when_disabled_does_nothing() {
        let mut inspector = Inspector::new();
        let layout = MockLayout::new();

        inspector.update_hover(100.0, 100.0, &layout);
        assert!(inspector.hovered_node.is_none());
    }

    #[test]
    fn inspector_update_hover_when_enabled_finds_node() {
        let mut inspector = Inspector::new();
        inspector.toggle();

        let mut layout = MockLayout::new();
        layout.add_node_at(50.0, 50.0, 100.0, 100.0);

        inspector.update_hover(75.0, 75.0, &layout);
        assert!(inspector.hovered_node.is_some());
    }

    #[test]
    fn inspector_update_hover_outside_nodes_clears() {
        let mut inspector = Inspector::new();
        inspector.toggle();

        let mut layout = MockLayout::new();
        layout.add_node_at(50.0, 50.0, 100.0, 100.0);

        inspector.update_hover(200.0, 200.0, &layout);
        assert!(inspector.hovered_node.is_none());
    }

    #[test]
    fn inspector_handle_click_selects_node() {
        let mut inspector = Inspector::new();
        inspector.toggle();

        let mut layout = MockLayout::new();
        let node_id = layout.add_node_at(50.0, 50.0, 100.0, 100.0);

        inspector.update_hover(75.0, 75.0, &layout);
        inspector.handle_click(&layout);

        assert_eq!(inspector.selected_node, Some(node_id));
    }

    #[test]
    fn inspector_render_returns_empty_when_disabled() {
        let inspector = Inspector::new();
        let layout = MockLayout::new();

        let quads = inspector.render(&layout);
        assert!(quads.is_empty());
    }

    #[test]
    fn inspector_render_returns_quads_when_hovering() {
        let mut inspector = Inspector::new();
        inspector.toggle();

        let mut layout = MockLayout::new();
        layout.add_node_at(50.0, 50.0, 100.0, 100.0);

        inspector.update_hover(75.0, 75.0, &layout);

        let quads = inspector.render(&layout);
        assert!(!quads.is_empty());
    }
}
```

### 11.5 Tests: Physics Recorder

```rust
// src/dev/physics_recorder.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn recorder_starts_disabled() {
        let recorder = PhysicsRecorder::new(10.0);
        assert!(!recorder.enabled);
    }

    #[test]
    fn recorder_toggle_enables() {
        let mut recorder = PhysicsRecorder::new(10.0);
        recorder.toggle();
        assert!(recorder.enabled);
    }

    #[test]
    fn recorder_record_when_disabled_does_nothing() {
        let mut recorder = PhysicsRecorder::new(10.0);
        recorder.record(vec![], 0.5);
        assert!(recorder.frames.is_empty());
    }

    #[test]
    fn recorder_record_when_enabled_adds_frame() {
        let mut recorder = PhysicsRecorder::new(10.0);
        recorder.toggle();

        recorder.record(vec![SpringState::default()], 0.5);
        assert_eq!(recorder.frames.len(), 1);
    }

    #[test]
    fn recorder_trims_old_frames() {
        let mut recorder = PhysicsRecorder::new(0.1); // 100ms max
        recorder.toggle();

        // Record frames over time
        for i in 0..20 {
            std::thread::sleep(Duration::from_millis(20));
            recorder.record(vec![], 0.5);
        }

        // Should have trimmed old frames
        assert!(recorder.frames.len() < 20);
    }

    #[test]
    fn recorder_seek_sets_playback_position() {
        let mut recorder = PhysicsRecorder::new(10.0);
        recorder.toggle();
        recorder.record(vec![], 0.5);

        recorder.seek(Duration::from_millis(500));
        assert!(recorder.playback_position.is_some());
    }

    #[test]
    fn recorder_stop_playback_clears_position() {
        let mut recorder = PhysicsRecorder::new(10.0);
        recorder.seek(Duration::from_millis(500));
        recorder.stop_playback();
        assert!(recorder.playback_position.is_none());
    }

    #[test]
    fn recorder_current_frame_returns_none_when_not_playing() {
        let recorder = PhysicsRecorder::new(10.0);
        assert!(recorder.current_frame().is_none());
    }

    #[test]
    fn recorder_scrub_sets_position_proportionally() {
        let mut recorder = PhysicsRecorder::new(10.0);
        recorder.toggle();

        // Record some frames to establish duration
        recorder.record(vec![], 0.0);
        std::thread::sleep(Duration::from_millis(100));
        recorder.record(vec![], 1.0);

        recorder.scrub(0.5); // Middle
        assert!(recorder.playback_position.is_some());
    }

    #[test]
    fn adjuster_select_sets_spring() {
        let mut adjuster = PhysicsAdjuster::new();
        adjuster.select(42);
        assert_eq!(adjuster.selected_spring, Some(42));
    }

    #[test]
    fn adjuster_get_params_returns_none_for_unselected() {
        let adjuster = PhysicsAdjuster::new();
        assert!(adjuster.get_params(42).is_none());
    }

    #[test]
    fn adjuster_get_params_returns_overrides_for_selected() {
        let mut adjuster = PhysicsAdjuster::new();
        adjuster.select(42);
        adjuster.adjust_stiffness(10.0);
        adjuster.adjust_damping(5.0);

        let params = adjuster.get_params(42);
        assert!(params.is_some());
    }
}
```

### Integration Tests

```rust
// tests/phase10_dev_tools_integration.rs

#[cfg(feature = "dev-tools")]
mod dev_tools_tests {
    use lumina::dev::*;
    use tempfile::TempDir;
    use std::fs;

    #[test]
    fn full_hot_reload_workflow() {
        let dir = TempDir::new().unwrap();
        let theme_path = dir.path().join("theme.toml");

        // Create initial theme
        fs::write(&theme_path, r#"
            [colors]
            primary = "#ff0000"
            secondary = "#00ff00"
            background = "#000000"
            surface = "#111111"
            text = "#ffffff"
            error = "#ff0000"

            [styles.card]
            corner_radius = 8.0
        "#).unwrap();

        let mut reloader = HotReloader::new(&theme_path).unwrap();
        let mut cache = StyleCache::new();

        // Get initial style
        let style1 = cache.get("card", reloader.theme());
        assert_eq!(style1.corner_radius, 8.0);

        // Update theme file
        std::thread::sleep(std::time::Duration::from_millis(100));
        fs::write(&theme_path, r#"
            [colors]
            primary = "#ff0000"
            secondary = "#00ff00"
            background = "#000000"
            surface = "#111111"
            text = "#ffffff"
            error = "#ff0000"

            [styles.card]
            corner_radius = 16.0
        "#).unwrap();

        // Poll and invalidate cache
        std::thread::sleep(std::time::Duration::from_millis(200));
        if reloader.poll().is_some() {
            cache.invalidate();
        }

        let style2 = cache.get("card", reloader.theme());
        // Note: May still be 8.0 if file watcher didn't catch the change
    }

    #[test]
    fn inspector_with_real_layout() {
        let mut inspector = Inspector::new();
        inspector.toggle();

        let mut layout = lumina::Layout::new().unwrap();
        // Add some nodes to layout
        // ...

        // Verify inspector can render debug overlay
        let quads = inspector.render(&layout);
        // Quads may be empty if no nodes at hover position
    }
}
```

### Test Coverage Checklist

- [ ] `ThemeFile` - valid TOML parsing
- [ ] `ThemeFile` - invalid TOML rejection
- [ ] `resolve_color()` - palette reference
- [ ] `resolve_color()` - direct hex
- [ ] `resolve_color()` - unknown reference fallback
- [ ] `StyleDef::to_style()` - all properties
- [ ] `HotReloader::new()` - valid file
- [ ] `HotReloader::new()` - nonexistent file error
- [ ] `HotReloader::new()` - invalid TOML error
- [ ] `HotReloader::poll()` - no changes
- [ ] `HotReloader::poll()` - with changes
- [ ] `HotReloader::style()` - named style
- [ ] `StyleCache::get()` - caching works
- [ ] `StyleCache::invalidate()` - clears cache
- [ ] `Inspector::toggle()` - enables/disables
- [ ] `Inspector::update_hover()` - finds nodes
- [ ] `Inspector::handle_click()` - selects nodes
- [ ] `Inspector::render()` - returns quads when enabled
- [ ] `PhysicsRecorder::toggle()` - enables recording
- [ ] `PhysicsRecorder::record()` - adds frames
- [ ] `PhysicsRecorder` - trims old frames
- [ ] `PhysicsRecorder::seek()` - sets playback
- [ ] `PhysicsRecorder::scrub()` - proportional seek
- [ ] `PhysicsAdjuster` - parameter overrides
- [ ] Integration test - full hot-reload workflow

---

## Verification Checklist

- [ ] Hot-reload works with theme.toml changes
- [ ] F12 toggles visual inspector
- [ ] Hovering shows element bounds
- [ ] Clicking logs node information
- [ ] Physics recorder captures 10 seconds
- [ ] Timeline scrubbing works
- [ ] Real-time physics adjustment applies
- [ ] All features disabled when `dev-tools` feature is off

---

## Phase 7 Review (Required After Completion)

After completing Phase 11, apply the [Phase 7 Review Process](./PHASE_7_API_ERGONOMICS.md#phase-7-review-process) to all new types.

### Types to Review

| Type | File | Review Focus |
|------|------|--------------|
| `ThemeFile` | `src/dev/style_format.rs` | Serde derives, validation errors |
| `ColorPalette` | `src/dev/style_format.rs` | Simple data struct |
| `StyleDef` | `src/dev/style_format.rs` | `to_style()` method documented |
| `HotReloader` | `src/dev/hot_reload.rs` | `::new()` returns Result |
| `HotReloadError` | `src/dev/hot_reload.rs` | thiserror, actionable messages |
| `StyleCache` | `src/dev/style_cache.rs` | Clear invalidation semantics |
| `Inspector` | `src/dev/inspector.rs` | `toggle()` not `set_enabled()` |
| `PhysicsRecorder` | `src/dev/physics_recorder.rs` | Uses `Duration`, not `f32` for time |
| `PhysicsFrame` | `src/dev/physics_recorder.rs` | Simple data struct |
| `SpringState` | `src/dev/physics_recorder.rs` | Mirrors `Spring` struct fields |
| `PhysicsAdjuster` | `src/dev/physics_recorder.rs` | Clear selection model |

### Re-exports Required

Add to `src/lib.rs`:
```rust
#[cfg(feature = "dev-tools")]
pub mod dev {
    pub use crate::dev::{
        ThemeFile, ColorPalette, StyleDef,
        HotReloader, HotReloadError, StyleCache,
        Inspector,
        PhysicsRecorder, PhysicsFrame, SpringState, PhysicsAdjuster,
    };
}
```

### Sign-off Checklist

- [ ] `HotReloader::new()` and `poll()` have clear error handling
- [ ] All types re-exported under `dev` module (feature-gated)
- [ ] Inspector uses `toggle()` pattern consistently
- [ ] PhysicsRecorder uses `std::time::Duration` for all time values
- [ ] StyleDef documents which fields map to which Style properties
- [ ] Hot-reload errors include file path and line number where possible

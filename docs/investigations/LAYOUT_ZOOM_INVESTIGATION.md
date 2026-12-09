# Layout-Aware Zoom Investigation

**Status:** Investigation needed
**Priority:** Medium (accessibility feature)
**Complexity:** High (affects core layout system)

## Problem Statement

Lumina needs to support accessibility zoom where users can magnify UI content to 200-400% while maintaining:
- Sharp text rendering (SDF handles this ✅)
- Correct layout reflow (content wraps, scrolls)
- Proper touch/click targets (scaled hit areas)
- Keyboard focus navigation (pan to focused element)

The current `RenderTransform` only handles **post-layout visual scaling**, which is insufficient for true accessibility zoom.

## Current State

### What Exists

```rust
// RenderTransform in src/layout/types.rs
pub struct RenderTransform {
    pub offset: (f32, f32),
    pub scale: f32,      // Visual scale only
    pub opacity: f32,
    pub pivot: Option<(f32, f32)>,
}

// Usage in ViewTree
tree.set_transform(RenderTransform::new().scale(0.95));  // Modal animation
```

**Behavior:**
1. Taffy computes layout at original size (e.g., 800×600)
2. `RenderTransform` scales rendered output visually
3. Content outside viewport is clipped (no scrolling)
4. Hit testing uses `apply_inverse()` to map back to layout coordinates

**Good for:** Modal animations, tooltips, transient effects
**Bad for:** Accessibility zoom, responsive scaling

### What's Missing

| Requirement | Status |
|-------------|--------|
| Layout recomputation at scaled sizes | ❌ Not implemented |
| Automatic scroll container wrapping | ❌ Manual only |
| Style dimension multiplication | ❌ Not implemented |
| Touch target scaling | ❌ Not implemented |
| Focus-follows-zoom (pan to cursor) | ❌ Not implemented |

## Proposed Approaches

### Approach A: Style Multiplication

Multiply all dimensional values in styles before layout.

```rust
impl Style {
    /// Returns a new style with all dimensions scaled.
    pub fn scaled(&self, factor: f32) -> Style {
        Style {
            width: self.width.scaled(factor),
            height: self.height.scaled(factor),
            min_width: self.min_width.scaled(factor),
            min_height: self.min_height.scaled(factor),
            max_width: self.max_width.scaled(factor),
            max_height: self.max_height.scaled(factor),
            padding: self.padding.scaled(factor),
            margin: self.margin.scaled(factor),
            gap: self.gap.scaled(factor),
            border_width: self.border_width * factor,
            corner_radius: self.corner_radius * factor,
            font_size: self.font_size.map(|s| s * factor),
            // ... all dimensional properties
        }
    }
}

impl Dimension {
    fn scaled(&self, factor: f32) -> Dimension {
        match self {
            Dimension::Points(p) => Dimension::Points(p * factor),
            Dimension::Percent(p) => Dimension::Percent(*p),  // Percentages don't scale
            Dimension::Auto => Dimension::Auto,
        }
    }
}
```

**Usage:**
```rust
fn build_zoomed_tree(root: View, zoom: f32) -> View {
    root.map_styles(|style| style.scaled(zoom))
}
```

**Pros:**
- Clean separation of concerns
- Works with existing Taffy integration
- Predictable behavior

**Cons:**
- Must traverse entire view tree to apply
- Creates new Style instances (allocation)
- Doesn't handle text content sizing automatically
- View tree rebuild required on zoom change

### Approach B: Viewport Scale Factor

Add a viewport-level scale factor that affects layout computation.

```rust
impl ViewTree {
    /// Sets the layout zoom factor.
    ///
    /// All layout calculations will use dimensions multiplied by this factor.
    /// A zoom of 2.0 means a 100px element becomes 200px in layout.
    ///
    /// This triggers a full layout recomputation.
    pub fn set_layout_zoom(&mut self, zoom: f32) {
        if (self.layout_zoom - zoom).abs() > f32::EPSILON {
            self.layout_zoom = zoom;
            self.invalidate_layout();
        }
    }

    /// Returns the current layout zoom factor.
    pub fn layout_zoom(&self) -> f32 {
        self.layout_zoom
    }
}
```

**Implementation in Taffy integration:**
```rust
// In tree_helpers.rs, when building Taffy nodes
fn build_taffy_style(style: &Style, zoom: f32) -> taffy::Style {
    taffy::Style {
        size: taffy::Size {
            width: to_taffy_dimension(style.width, zoom),
            height: to_taffy_dimension(style.height, zoom),
        },
        padding: to_taffy_rect(style.padding, zoom),
        // ... etc
    }
}

fn to_taffy_dimension(dim: Dimension, zoom: f32) -> taffy::Dimension {
    match dim {
        Dimension::Points(p) => taffy::Dimension::Points(p * zoom),
        Dimension::Percent(p) => taffy::Dimension::Percent(p),
        Dimension::Auto => taffy::Dimension::Auto,
    }
}
```

**Pros:**
- Centralized zoom logic
- No view tree modification needed
- Taffy sees scaled dimensions directly
- Can cache Taffy styles per zoom level

**Cons:**
- Requires plumbing zoom through all layout code paths
- Text measurement needs zoom-aware API
- More invasive to implement

### Approach C: Zoom Container Widget

Provide a widget that wraps content in a scrollable zoomed region.

```rust
/// Creates a zoomable container that scales its content and provides scrolling.
pub fn zoom_container(content: View, zoom: &Signal<f32>) -> View {
    let z = zoom.get();

    // Outer container: fixed to viewport size
    View::new()
        .style(Style::new()
            .width(Dimension::Percent(100.0))
            .height(Dimension::Percent(100.0))
            .overflow(Overflow::Scroll))
        .child(
            // Inner container: scaled size
            View::new()
                .style(Style::new()
                    .width(Dimension::Percent(100.0 * z))
                    .height(Dimension::Percent(100.0 * z)))
                .transform(Transform::scale(z, z))  // Visual scale
                .child(content)
        )
}
```

**Problem:** This still uses visual scaling, not layout scaling. The inner content doesn't reflow.

**Better version (requires Approach A or B):**
```rust
pub fn zoom_container(content: View, zoom: &Signal<f32>) -> View {
    let z = zoom.get();

    scroll_view(
        content.map_styles(|s| s.scaled(z))
    )
    .scroll_to_focus(true)  // Auto-pan to focused element
}
```

**Pros:**
- Composable widget approach
- User controls where zoom applies
- Works with existing scroll_view

**Cons:**
- Requires Approach A or B as foundation
- Zoom boundary must be explicit

### Approach D: Hybrid (Recommended)

Combine approaches for different use cases:

| Use Case | Mechanism |
|----------|-----------|
| Full-app accessibility zoom | Approach B (viewport scale) |
| Zoomable region in app | Approach C (zoom container) |
| Modal/tooltip animations | Existing `RenderTransform` |

## Technical Challenges

### 1. Text Measurement at Zoom

`TextMeasurer` currently measures at a specific font size. With zoom, we need:

```rust
trait TextMeasurer {
    fn measure(&self, text: &str, font_size: f32, max_width: Option<f32>) -> (f32, f32);

    // New: zoom-aware measurement
    fn measure_zoomed(
        &self,
        text: &str,
        base_font_size: f32,
        zoom: f32,
        max_width: Option<f32>
    ) -> (f32, f32) {
        self.measure(text, base_font_size * zoom, max_width.map(|w| w * zoom))
    }
}
```

**Question:** Should text measurement happen at zoomed size, or measure at base size and scale result?

Measuring at zoomed size is more accurate (text reflows correctly), but more expensive.

### 2. SDF vs Raster Text Threshold

With zoom, the effective font size changes:
- Base: 14px body text (raster)
- At 3x zoom: 42px effective (should use SDF)

```rust
impl TextStyle {
    fn effective_font_size(&self, zoom: f32) -> f32 {
        self.font_size * zoom
    }

    fn should_use_sdf(&self, zoom: f32, threshold: f32) -> bool {
        self.effective_font_size(zoom) > threshold
    }
}
```

### 3. Touch Target Minimums

Standard touch target guideline: 44×44pt minimum
At 3x zoom, a 44pt target becomes 132pt (good - easier to hit)

But what about the *logical* touch target for accessibility?
- User with motor impairment wants *larger* targets
- Zoom helps, but target should scale proportionally

```rust
// Minimum touch target after zoom
const MIN_TOUCH_TARGET: f32 = 44.0;

fn effective_touch_target(base_size: f32, zoom: f32) -> f32 {
    (base_size * zoom).max(MIN_TOUCH_TARGET)
}
```

### 4. Focus Navigation and Panning

When user tabs to a focused element at high zoom, the viewport should pan:

```rust
impl ViewTree {
    /// Ensures the focused view is visible, panning if necessary.
    pub fn scroll_to_focus(&mut self) {
        if let Some(focused_id) = self.focused() {
            if let Some(bounds) = self.bounds(focused_id) {
                // Find nearest scroll container ancestor
                if let Some(scroll_id) = self.find_scroll_ancestor(focused_id) {
                    self.scroll_to_reveal(scroll_id, bounds);
                }
            }
        }
    }
}
```

### 5. Incremental Layout

Full layout recomputation on every zoom change is expensive. Options:

1. **Debounce:** Only relayout after zoom gesture ends
2. **Visual scale during gesture:** Use `RenderTransform` while pinching, relayout on release
3. **Cached zoom levels:** Pre-compute layout at 100%, 150%, 200%, 300%, interpolate visually between

```rust
impl ViewTree {
    /// Cached layouts at discrete zoom levels
    cached_layouts: HashMap<ZoomLevel, CachedLayout>,

    fn get_or_compute_layout(&mut self, zoom: f32) -> &CachedLayout {
        let level = ZoomLevel::nearest(zoom);  // 1.0, 1.5, 2.0, 3.0
        self.cached_layouts.entry(level).or_insert_with(|| {
            self.compute_layout_at_zoom(level.factor())
        })
    }
}
```

### 6. Coordinate Space Confusion

With zoom, there are multiple coordinate spaces:

| Space | Description | Example |
|-------|-------------|---------|
| Design | Original layout coordinates | Button at (100, 50) |
| Layout | After zoom applied to layout | Button at (300, 150) at 3x |
| Screen | Physical pixels | Button at (600, 300) at 3x zoom + 2x HiDPI |

Hit testing must transform correctly:
```
Screen click (600, 300)
    ↓ ÷ scale_factor (2.0)
Logical click (300, 150)
    ↓ ÷ layout_zoom (3.0)
Design coordinates (100, 50)
    ↓ hit test against layout
Found: button_id
```

## Prior Art Research

### SwiftUI: `@ScaledMetric` + Dynamic Type

SwiftUI uses a **non-linear scaling system** tied to text styles, not a simple multiplier.

**Key insight:** Each text style (body, title, caption) has predefined sizes for each Dynamic Type level. They don't scale linearly.

```swift
// Scales padding relative to body text style
@ScaledMetric private var padding: CGFloat = 16

// Scales relative to a specific text style
@ScaledMetric(relativeTo: .largeTitle) private var spacing: CGFloat = 8
```

**What scales:**
- Font sizes (via Dynamic Type, automatic)
- Custom metrics (via `@ScaledMetric`, opt-in)
- SF Symbols (automatic)

**What doesn't scale:**
- Fixed layout dimensions (unless wrapped in `@ScaledMetric`)
- System UI chrome (navigation bars stay fixed height)

**Layout adaptation:** SwiftUI uses `AnyLayout` to switch between horizontal/vertical layouts based on `dynamicTypeSize`:

```swift
@Environment(\.dynamicTypeSize) var dynamicTypeSize

var layout: AnyLayout {
    dynamicTypeSize.isAccessibilitySize ? AnyLayout(VStackLayout()) : AnyLayout(HStackLayout())
}
```

**Sources:**
- [ScaledMetric Dynamic Type Support](https://www.avanderlee.com/swiftui/scaledmetric-dynamic-type-support/)
- [SwiftUI Field Guide - Dynamic Type](https://www.swiftuifieldguide.com/layout/dynamic-type/)
- [Use Your Loaf - ScaledMetric](https://useyourloaf.com/blog/the-@scaledmetric-property-wrapper/)

### Flutter: `MediaQuery.textScaleFactor` (deprecated) → `textScaler`

Flutter provides a **linear scale factor** that affects text rendering.

```dart
// Old API (deprecated)
final scale = MediaQuery.of(context).textScaleFactor;

// New API (supports non-linear scaling)
final scaler = MediaQuery.textScalerOf(context);
```

**Key issues discovered:**
1. **Fixed-size widgets break:** Material Design specifies AppBar as 56dp fixed height, but text inside scales. Result: clipped text.
2. **Common workaround:** Clamp scale factor to 1.0-1.5 range (but this harms accessibility!)

```dart
// Anti-pattern: clamping defeats accessibility
MediaQuery(
  data: MediaQuery.of(context).copyWith(
    textScaleFactor: textScaleFactor.clamp(1.0, 1.5),
  ),
  child: child,
)
```

**Better approach:** Make layouts responsive to text scale, not fixed-height.

**Sources:**
- [Flutter textScaleFactor API](https://api.flutter.dev/flutter/widgets/MediaQueryData/textScaleFactor.html)
- [Flutter Issue #12311 - Fixed widgets](https://github.com/flutter/flutter/issues/12311)
- [Restricting textScaleFactor](https://iiro.dev/restricting-system-text-scale-factor/)

### Web CSS: `zoom` vs `transform: scale()`

| Property | Affects Layout | Affects Rendering | Scrollable |
|----------|---------------|-------------------|------------|
| `zoom: 2` | ✅ Yes | ✅ Yes | ✅ Container grows |
| `transform: scale(2)` | ❌ No | ✅ Yes | ❌ Overflows/clips |

```css
/* Layout-aware zoom - content reflows */
.zoomed { zoom: 2; }

/* Visual-only scale - layout unchanged */
.scaled { transform: scale(2); }
```

**Note:** CSS `zoom` is non-standard (not in spec) but widely supported.

### Key Takeaways for Lumina

1. **Non-linear scaling is better** - SwiftUI's approach of per-style scaling is more nuanced than a simple multiplier
2. **Fixed-height containers are problematic** - Flutter learned this the hard way
3. **Layout adaptation matters** - Switching from hstack to vstack at high scale
4. **Don't clamp scale** - It defeats accessibility; fix the layout instead
5. **Text vs dimensions scale differently** - Not everything should scale equally

## Research Questions (Answered)

### 1. ~~How do other frameworks handle this?~~ ✅
See "Prior Art Research" section above.

---

### 2. Should zoom affect all dimensions equally?

**Research findings:**

| Dimension | SwiftUI Behavior | Flutter Behavior | CSS `zoom` |
|-----------|------------------|------------------|------------|
| Font size | ✅ Scales (Dynamic Type) | ✅ Scales (textScaleFactor) | ✅ Scales |
| Padding | ❌ Fixed by default | ❌ Fixed | ✅ Scales |
| Margin | ❌ Fixed by default | ❌ Fixed | ✅ Scales |
| Border width | ❌ Fixed | ❌ Fixed | ✅ Scales |
| Corner radius | ❌ Fixed (but see below) | ❌ Fixed | ✅ Scales |
| Icons/images | ⚠️ Opt-in via @ScaledMetric | ❌ Fixed | ✅ Scales |

**SwiftUI's nuanced approach:**
- Fonts scale automatically via Dynamic Type
- Other dimensions require explicit `@ScaledMetric` opt-in
- iOS 26 added `ContainerRelativeShape` for corner radius that adapts as content grows
- Reasoning: Not everything *should* scale equally

**CSS `zoom` is a blunt instrument:**
- Everything scales uniformly
- Simple but less refined
- Can make borders look chunky at high zoom

**Recommendation for Lumina:** Adopt a **hybrid approach** like SwiftUI:

```rust
/// Dimension scaling behavior
pub enum ScaleBehavior {
    /// Always scales with layout zoom (fonts, touch targets)
    Always,
    /// Scales with explicit opt-in (padding, margins)
    OptIn,
    /// Never scales (borders, hairlines)
    Never,
}

impl Style {
    // Font size always scales
    pub fn font_size(mut self, size: f32) -> Self { ... }

    // Padding scales by default, can opt out
    pub fn padding(mut self, p: f32) -> Self { ... }
    pub fn padding_fixed(mut self, p: f32) -> Self { ... }  // Never scales

    // Border never scales by default, can opt in
    pub fn border_width(mut self, w: f32) -> Self { ... }  // Fixed
    pub fn border_width_scaled(mut self, w: f32) -> Self { ... }  // Scales
}
```

**Default scaling matrix:**

| Property | Default | Rationale |
|----------|---------|-----------|
| `font_size` | Always | Core accessibility need |
| `padding` | OptIn (scale) | Maintains proportions |
| `margin` | OptIn (scale) | Maintains proportions |
| `gap` | OptIn (scale) | Maintains proportions |
| `min_width/height` | OptIn (scale) | Touch targets need scaling |
| `border_width` | Never | 1px hairlines should stay 1px |
| `corner_radius` | Never | Visual refinement, not readability |
| `shadow_blur` | Never | Visual effect, not content |

---

### 3. What's the performance budget?

**Research findings:**

From [Flutter animation optimization](https://toxigon.com/optimizing-flutter-animations-for-better-performance):
> "If any frame exceeds 16.67ms, Flutter drops it."

From [Flutter layout performance](https://medium.com/@fourstrokesdigital/struggling-with-flutter-animation-lag-heres-a-fix-82ac11e934db):
> "Using `transform: scale()` means you're only changing the scale, not the layout, which is much more efficient."

**Key insight:** There are two different operations:
1. **Pinch gesture (continuous):** Must be 60fps, cannot afford layout
2. **Zoom level change (discrete):** Can afford layout, user expects brief pause

**Recommendation for Lumina:** Use a **two-phase approach**:

```
Pinch gesture in progress:
├── Use RenderTransform for visual scaling (existing, fast)
├── No layout recomputation
├── SDF text stays sharp
└── Target: <2ms per frame

Pinch gesture ends:
├── Compute final zoom level (snap to 1.0, 1.5, 2.0, 3.0?)
├── Trigger full layout recomputation
├── Acceptable latency: 50-100ms
└── Animate transition from visual-scale to layout-scale
```

**Performance budget:**

| Phase | Budget | Mechanism |
|-------|--------|-----------|
| During pinch | <2ms/frame | `RenderTransform` (visual only) |
| On release | <100ms | Full Taffy layout at new zoom |
| Incremental typing | <16ms | Partial layout (text measure only) |

**Optional optimization:** Cache layouts at discrete zoom levels:

```rust
struct CachedLayout {
    zoom_level: ZoomLevel,  // 1.0, 1.5, 2.0, 3.0
    taffy_tree: TaffyTree,
    computed_layouts: HashMap<ViewId, Rect>,
}
```

---

### 4. Should this be in Lumina core or lumina-ui?

**Analysis:**

| Component | Location | Rationale |
|-----------|----------|-----------|
| `layout_zoom` field | Lumina core | Affects ViewTree layout computation |
| Taffy style scaling | Lumina core | Deep integration with layout engine |
| Text measurement zoom | Lumina core | TextMeasurer is core API |
| `zoom_container()` widget | lumina-ui | Convenience wrapper |
| Zoom gesture handling | lumina-ui | Application-level concern |
| Zoom level signal | lumina-ui | State management |

**Recommendation:** **Both**, with clear separation:

**Lumina core provides:**
```rust
impl ViewTree {
    /// Sets layout zoom factor. Triggers relayout.
    pub fn set_layout_zoom(&mut self, zoom: f32);

    /// Gets current layout zoom.
    pub fn layout_zoom(&self) -> f32;

    /// Scrolls to make focused element visible.
    pub fn scroll_to_focus(&mut self);
}

impl Style {
    /// Returns style with scalable dimensions multiplied by factor.
    pub fn scaled(&self, factor: f32) -> Style;
}
```

**lumina-ui provides:**
```rust
/// Zoomable region with gesture handling
pub fn zoom_container(
    content: View,
    zoom: &Signal<f32>,
    config: ZoomConfig,
) -> View;

/// Zoom configuration
pub struct ZoomConfig {
    pub min_zoom: f32,        // 1.0
    pub max_zoom: f32,        // 4.0
    pub snap_levels: Vec<f32>, // [1.0, 1.5, 2.0, 3.0]
    pub gesture_enabled: bool,
}
```

---

### 5. Should `layout_zoom` stack with `scale_factor`?

**Context:**
- `scale_factor`: HiDPI/Retina scaling (2.0 on Retina Mac)
- `layout_zoom`: Accessibility zoom (user preference)

**Research findings:**

From [Apple contentScaleFactor docs](https://developer.apple.com/documentation/uikit/uiview/1622657-contentscalefactor):
> "The scale factor applied to the view."

iOS treats these as **independent, multiplicative** factors:
- Physical pixels = logical pixels × scale_factor
- Accessibility zoom operates in logical pixel space
- They don't interfere with each other

**Example:**
```
Base button: 100×44 logical pixels
At 2x Retina: 200×88 physical pixels (for rendering)
At 3x accessibility zoom: 300×132 logical pixels
At 2x Retina + 3x zoom: 600×264 physical pixels
```

**Recommendation:** Yes, **multiplicative stacking**:

```rust
impl ViewTree {
    /// Total scale for coordinate conversion
    fn total_render_scale(&self) -> f32 {
        self.scale_factor * self.layout_zoom
    }

    /// Layout uses zoom only (logical space)
    fn layout_scale(&self) -> f32 {
        self.layout_zoom
    }
}
```

**Coordinate spaces:**

| Space | Scale Applied | Used For |
|-------|---------------|----------|
| Design | 1.0 | Original layout values |
| Logical | layout_zoom | Hit testing, layout |
| Physical | layout_zoom × scale_factor | GPU rendering |

---

### 6. Should zoom affect `z_index` behavior?

**Research findings:**

From [MDN Stacking Context](https://developer.mozilla.org/en-US/docs/Web/CSS/Guides/Positioned_layout/Stacking_context):
> "Elements within a stacking context are stacked independently from elements outside."

CSS `transform: scale()` **creates a new stacking context**, which can break tooltips/dropdowns that need to escape their container.

CSS `zoom` property does **NOT** create a stacking context (it affects layout, not compositing).

**Recommendation:** Zoom should **NOT** affect z_index:

```rust
// z_index remains unchanged regardless of zoom
// This preserves overlay/tooltip behavior

impl ViewTree {
    fn compute_z_order(&self) -> Vec<ViewId> {
        // z_index values are independent of zoom
        // A z_index: 100 element stays at 100 regardless of zoom level
    }
}
```

**Rationale:**
- Tooltips/dropdowns should still escape containers at any zoom
- Modal overlays should still stack correctly
- Zoom is about readability, not compositing order

---

### 7. How should animations interact with zoom?

**Research findings:**

From [WWDC23 "Animate with springs"](https://developer.apple.com/videos/play/wwdc2023/10158/):
> "Springs help to achieve continuous position and velocity, which prevents unnatural, sudden changes."

SwiftUI applies animations at the **final (zoomed) scale**:
- A 100px spring animation at 2x zoom moves 200 logical pixels
- The spring physics parameters (stiffness, damping) stay the same
- Result: animation feels consistent regardless of zoom

**Recommendation:** Animations should operate in **zoomed logical space**:

```rust
impl Spring {
    /// Animate in zoomed space
    fn animate(&mut self, target: f32, zoom: f32) {
        // Target is in zoomed units
        // Spring physics unchanged
        self.target = target;  // Already zoomed by caller
    }
}

// Usage in zoomed context:
let button_width = 100.0 * zoom;  // 200px at 2x zoom
spring.animate(button_width, zoom);
// Spring moves 200px with same feel as 100px at 1x
```

**Spring parameters should NOT scale:**
- `stiffness`: Same (feel of the spring)
- `damping`: Same (bounciness)
- `mass`: Same (inertia)

**Distances/positions SHOULD scale:**
- Target positions
- Velocity values
- Displacement thresholds

---

### 8. Should zoom be animatable?

**Research findings:**

From [WWDC24 "Enhance your UI animations"](https://developer.apple.com/videos/play/wwdc2024/10145/):
> iOS 18 zoom transitions are "continuously interactive, allowing you to grab and drag it around."

Dynamic Type changes in iOS are **NOT animated** - they take effect immediately when the user changes settings. This is intentional:
- Layout changes are expensive
- Partial relayout during animation looks broken
- Users expect immediate response to accessibility settings

**However**, pinch-to-zoom gestures **ARE animated**:
- Visual scale during gesture (RenderTransform)
- Smooth settle to final zoom level
- Layout snap at end

**Recommendation:** **Hybrid approach**:

```rust
/// Zoom change trigger determines animation behavior
pub enum ZoomTrigger {
    /// Accessibility setting change - instant, no animation
    AccessibilitySetting,
    /// Pinch gesture - animate visual, snap layout
    PinchGesture { velocity: f32 },
    /// Programmatic - optional animation
    Programmatic { animate: bool },
}

impl ViewTree {
    pub fn set_layout_zoom_with_trigger(&mut self, zoom: f32, trigger: ZoomTrigger) {
        match trigger {
            ZoomTrigger::AccessibilitySetting => {
                // Instant layout change, no animation
                self.layout_zoom = zoom;
                self.recompute_layout();
            }
            ZoomTrigger::PinchGesture { velocity } => {
                // Animate RenderTransform, snap layout at end
                self.animate_to_zoom(zoom, velocity);
            }
            ZoomTrigger::Programmatic { animate: true } => {
                // Smooth spring animation
                self.spring_to_zoom(zoom);
            }
            ZoomTrigger::Programmatic { animate: false } => {
                self.layout_zoom = zoom;
                self.recompute_layout();
            }
        }
    }
}
```

**Animation strategy during zoom transition:**

| Phase | Visual | Layout |
|-------|--------|--------|
| Gesture start | RenderTransform scales | Frozen at initial zoom |
| During gesture | RenderTransform updates | Frozen |
| Gesture end | Spring to final scale | Recompute at final zoom |
| Spring settles | Blend to layout scale | Already computed |

## Proposed Investigation Steps

### Phase 1: Research ✅ COMPLETE

- [x] Study SwiftUI `@ScaledMetric` and accessibility zoom implementation
- [x] Study Flutter `MediaQuery.textScaleFactor`
- [x] Study CSS `zoom` vs `transform: scale()` behavior differences
- [x] Document how each handles the coordinate space issue
- [x] Answer all open design questions with recommendations

**Key findings documented above.**

### Phase 2: Prototype Approach B (2-3 days)

- [ ] Add `layout_zoom: f32` field to `ViewTree`
- [ ] Modify `build_taffy_style()` to accept zoom parameter
- [ ] Update `compute_layout_with_text()` to pass zoom to text measurer
- [ ] Test with simple view tree at 2x, 3x zoom
- [ ] Measure performance impact

### Phase 3: Prototype scroll-to-focus (1 day)

- [ ] Implement `scroll_to_reveal()` in ViewTree
- [ ] Hook into focus change events
- [ ] Test with tab navigation at high zoom

### Phase 4: Evaluate and Document (1 day)

- [ ] Compare performance of approaches
- [ ] Document API surface
- [ ] Identify remaining gaps
- [ ] Create implementation plan if approved

## Files to Modify

| File | Changes |
|------|---------|
| `src/layout/view_tree.rs` | Add `layout_zoom` field, plumb through layout |
| `src/layout/tree_helpers.rs` | Zoom-aware Taffy style conversion |
| `src/layout/text_measurer.rs` | Zoom parameter in measurement |
| `src/layout/types.rs` | Coordinate space documentation |
| `src/api/style/style.rs` | Optional `Style::scaled()` method |

## Dependencies

- Taffy layout engine (no changes needed - we transform before passing)
- cosmic-text (no changes needed - we pass scaled font size)
- wgpu (no changes needed - rendering is separate)

## Success Criteria

1. User can set `tree.set_layout_zoom(3.0)` and see correctly reflowed content
2. Text remains sharp at all zoom levels (SDF auto-selection)
3. Tab navigation pans viewport to focused element
4. Touch targets scale correctly
5. Performance: <16ms layout time for typical UI at any zoom level

## Related Work

- `RenderTransform` (existing) - Post-layout visual transform
- `scroll_view` (existing) - Scrollable containers
- SDF text pipeline (existing) - Resolution-independent text
- `scale_factor` (existing) - HiDPI support (different from accessibility zoom)

## Open Questions (Resolved)

All major questions have been researched and answered above. Summary of recommendations:

| Question | Recommendation |
|----------|----------------|
| Stack with scale_factor? | ✅ Yes, multiplicatively |
| Affect z_index? | ❌ No, preserve stacking contexts |
| Animation interaction? | Spring physics unchanged, distances scale |
| Zoom animatable? | Hybrid: visual during gesture, instant for accessibility |
| What scales? | Fonts always, padding/margin opt-in, borders never |
| Performance? | <2ms during gesture, <100ms on release |
| Core vs UI? | Both: core API + UI widget |

---

**Next Action:** Begin Phase 2 - Prototype `ViewTree::set_layout_zoom()` in Lumina core.

**Owner:** TBD
**Created:** 2026-01-02
**Last Updated:** 2026-01-02
**Research Completed:** 2026-01-02

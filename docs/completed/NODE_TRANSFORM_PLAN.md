# Per-Node Render Transform (`NodeTransform`)

> **Status:** COMPLETE — shipped as the substrate of the presence/layout-animation work (`87e8628`, merged to main in `3cace57`)
>
> **Estimated scope:** ~2-3 days (storage + rendering + hit testing + bounds + persistence + tests)

---

## Problem

Lumina currently has no way to move or scale a keyed view without rebuilding the entire view tree. The existing mechanisms each fall short:

| Mechanism | Scope | Hit testing? | Needs rebuild? |
|---|---|---|---|
| `Style::left/top` (inset) | per-node | Yes (Taffy layout) | **Yes** — layout property |
| `Style::translation` | per-node | **No** | **Yes** — baked into Style |
| `Style::subtree_scale` | per-node children | Yes | **Yes** — baked into Style |
| Scroll offsets | per-node **children** | Yes | No |
| `RenderTransform` | **entire tree** | Yes | No |

There is no per-node mechanism that (a) applies to the node itself, (b) participates in hit testing, and (c) can be updated without a view tree rebuild.

---

## Use Cases

### Pannable/zoomable workspaces

Design tools, map viewers, diagram editors, image viewers, 2D game viewports. These have complex content subtrees where the render cost is dominated by view-tree construction (`render_node` and all its closure/style allocations), not layout. Panning and zooming should update at frame rate without rebuilding the widget tree.

Today, the only option is `Style::left/top` + `subtree_scale`, which are tracked signal reads in the build function. Every scroll event triggers a full `set_root` → `build_layout_tree` cycle, re-running the entire build closure including all widget rendering — even though the only thing that changed is a position offset.

### Drag-and-drop positioning

While dragging a widget, its visual position needs to track the cursor at frame rate. Currently this means either rebuilding the tree every `pointer_move`, or using `translation` which doesn't affect hit testing (so drop targets can't detect hover on the dragged item). A `NodeTransform` offset moves the item visually AND keeps hit testing aligned, with zero rebuilds until the drop commits.

### Gesture-driven transitions

Swipe-to-dismiss, pull-to-refresh, carousel swiping. Content follows the finger in real time. Only when the gesture completes does a layout-affecting change commit. The transform provides frame-rate visual updates during the gesture; the rebuild happens once at the end.

### Animated position transitions

When items reorder in a list, each item starts with a `NodeTransform` offset equal to (old position − new position), then animates toward zero. The layout is already correct (new positions); the transform provides the visual transition. No rebuilds during the animation.

### Parallax and layered scrolling

Multiple layers translating at different rates relative to a scroll position. Each layer gets its own `NodeTransform` offset updated per-frame from a shared scroll signal. No rebuilds — just offset arithmetic in `after_layout`.

---

## Design

### Data structure

```rust
/// Per-node render transform applied without rebuilding the view tree.
///
/// Affects the node itself and all its descendants in rendering, hit testing,
/// and bounds queries. Applied on top of the node's layout position — layout
/// (Taffy) is not affected.
///
/// Unlike scroll offsets, NodeTransform has no interpolation — whatever you
/// set is what renders. Apps that want smoothed transforms apply their own
/// spring/lerp before calling `set_node_transform_by_key`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeTransform {
    /// Offset in the parent's coordinate space (logical pixels).
    pub offset: (f32, f32),
    /// Scale factor for this node and all descendants (default 1.0).
    /// Composes multiplicatively with the node's `subtree_scale`.
    pub scale: f32,
}

impl Default for NodeTransform {
    fn default() -> Self {
        Self {
            offset: (0.0, 0.0),
            scale: 1.0,
        }
    }
}
```

### Storage

In `ViewTree`, alongside `scroll_offsets`:

```rust
node_transforms: HashMap<ViewId, NodeTransform>,
```

### API

```rust
impl ViewTree {
    /// Sets a render transform on a keyed node. No rebuild required.
    pub fn set_node_transform_by_key(&mut self, key: &str, transform: NodeTransform) -> bool;

    /// Clears the render transform on a keyed node.
    pub fn clear_node_transform_by_key(&mut self, key: &str) -> bool;

    /// Gets the current transform for a node (if any).
    pub fn get_node_transform(&self, id: ViewId) -> Option<&NodeTransform>;
}
```

---

## Implementation

### 1. Rendering (`view_tree_scene.rs`)

In `generate_clipped_scene_recursive`, after computing the base position from Taffy layout (lines ~114-118):

**Current code:**
```rust
let base_x = parent_x + layout.location.x * accumulated_scale;
let base_y = parent_y + layout.location.y * accumulated_scale;
let base_width = layout.size.width * accumulated_scale;
let base_height = layout.size.height * accumulated_scale;
```

**With NodeTransform:**
```rust
let base_x = parent_x + layout.location.x * accumulated_scale;
let base_y = parent_y + layout.location.y * accumulated_scale;

// Per-node render transform (offset + scale, no rebuild required)
let (base_x, base_y, accumulated_scale) =
    if let Some(nt) = tree.get_node_transform(view.id()) {
        (
            base_x + nt.offset.0 * accumulated_scale,
            base_y + nt.offset.1 * accumulated_scale,
            accumulated_scale * nt.scale,
        )
    } else {
        (base_x, base_y, accumulated_scale)
    };

let base_width = layout.size.width * accumulated_scale;
let base_height = layout.size.height * accumulated_scale;
```

The offset is in the parent's coordinate space (multiplied by the incoming `accumulated_scale`). The scale compounds into `accumulated_scale`, so all downstream effects — quad sizes, text sizing, corner radii, child positions — scale correctly. This is the same compounding that `subtree_scale` already does later in the function; NodeTransform simply applies its scale contribution earlier, before the node's own quads are generated.

### 2. Hit testing (`view_tree_hit_test.rs`)

In `node_at_recursive`, same adjustment (lines ~51-55):

**Current code:**
```rust
let x = parent_x + layout.location.x * accumulated_scale;
let y = parent_y + layout.location.y * accumulated_scale;
let w = layout.size.width * accumulated_scale;
let h = layout.size.height * accumulated_scale;
```

**With NodeTransform:**
```rust
let x = parent_x + layout.location.x * accumulated_scale;
let y = parent_y + layout.location.y * accumulated_scale;

let (x, y, accumulated_scale) =
    if let Some(nt) = tree.get_node_transform(view.id()) {
        (
            x + nt.offset.0 * accumulated_scale,
            y + nt.offset.1 * accumulated_scale,
            accumulated_scale * nt.scale,
        )
    } else {
        (x, y, accumulated_scale)
    };

let w = layout.size.width * accumulated_scale;
let h = layout.size.height * accumulated_scale;
```

This ensures clicks land on the visual position of the transformed node. The `child_scale` computation later (which multiplies by `subtree_scale`) chains correctly because `accumulated_scale` already includes the NodeTransform's contribution.

### 3. Bounds queries (`get_bounds_recursive`)

Same pattern — apply offset when computing screen-space bounds so that `get_bounds` returns the visually correct rectangle for transformed nodes.

### 4. Persistence across rebuilds

Identical to scroll offsets. In `set_root` (lines ~452-490):

```rust
// Before rebuild: save transforms by stable key
let old_transforms: Vec<_> = self
    .node_transforms
    .iter()
    .filter_map(|(id, nt)| {
        let key = Self::find_key_for_id(&old_key_to_id, *id)?;
        Some((key, *nt))
    })
    .collect();
self.node_transforms.clear();

// ... build_layout_tree() ...

// After rebuild: restore by key
for (key, nt) in old_transforms {
    if let Some(&new_id) = self.key_to_id.get(&key) {
        self.node_transforms.insert(new_id, nt);
    }
}
```

---

## Design Decisions

| Decision | Choice | Rationale |
|---|---|---|
| No interpolation | Instant (no prev/current) | Canvas panning must track the cursor 1:1. Interpolation adds perceived input lag. Apps that want smoothing apply their own spring before calling the API. |
| Offset in parent space | Logical pixels, scaled by `accumulated_scale` | Matches how `left`/`top` work conceptually. A 100px offset looks like 100px regardless of ancestor zoom. |
| Scale composes with `subtree_scale` | Multiplicative | If a view has `subtree_scale: 0.5` in its style and a `NodeTransform { scale: 2.0 }`, the effective scale is 1.0. Both contributions are independent. |
| Separate from scroll offsets | Distinct storage + API | Scroll offsets shift *children* (for scrolling content within a container). NodeTransform shifts *the node itself* (for repositioning the container). Different semantics, different use cases. |
| No opacity field | Offset + scale only | Keeps the struct small and focused. Opacity can be added later if use cases emerge. |

---

## Example: Canvas Pan/Zoom (Lumina Builder)

```rust
// === canvas.rs build() ===
// No pan_x/pan_y/zoom reads — just structure:
let surface = View::new()
    .key("canvas-surface")
    .style(Style::new().absolute())
    .child(artboard);

// === main.rs after_layout callback ===
// Runs every frame, no rebuild:
tree.set_node_transform_by_key(
    "canvas-surface",
    NodeTransform {
        offset: (pan_x.get_untracked(), pan_y.get_untracked()),
        scale: zoom.get_untracked(),
    },
);

// === canvas.rs on_scroll handler ===
// Pan: update signals quietly (no observers → no rebuild)
pan_x.set_quiet(pan_x.get_untracked() + event.delta_x);
pan_y.set_quiet(pan_y.get_untracked() + event.delta_y);

// Zoom: update zoom signal normally (triggers rebuild for status bar text only,
// but canvas content is NOT rebuilt — the transform handles the visual zoom)
```

The full widget tree rebuild only happens when the *project content* changes (adding/removing/editing widgets). Panning and zooming are pure transform updates — no allocation, no layout, no tree traversal.

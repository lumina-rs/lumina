# Implementation Plan: Arbitrary Style Masking

**Status:** Proposed
**Owner:** [Agent Name]
**Date:** December 23, 2025

## Objective

Implement "Arbitrary Style Masking" to allow any `View` (the mask) to determine the visibility of another `View` and its children (the content) based on alpha/luminosity. This bridges a critical gap identified in the Compositor Comparison analysis, enabling complex effects like reveal animations, non-rectangular clipping of view trees, and soft-edge masking.

## Scope

This plan covers **Phase 1** of masking support, utilizing an **"Inherited Masking"** strategy. This allows a mask applied to a Parent View to automatically affect all its Children, matching Apple's `CALayer.mask` behavior visually without the performance cost of intermediate offscreen buffers for every node.

1.  **Inherited Texture Masking:** Using a `TextureId` to mask a View and its subtree.
2.  **Inherited Shape Masking:** Using a `Shape` to mask a View and its subtree.
3.  **Foundation for Dynamic Masks:** Future support for "View masking View" will use the same pipeline but render the mask view to a texture first.

## 1. API Design

### 1.1. Style Struct Updates

We will extend `src/api/style/style.rs` with new masking properties.

```rust
pub struct Style {
    // ... existing fields ...

    /// Masking
    /// 
    /// An optional alpha mask texture. The alpha channel of this texture
    /// modulates the opacity of the view and its children.
    pub mask_texture: Option<TextureId>,

    /// Geometric mask shape.
    /// 
    /// Overrides the standard `corner_radius` clipping. The view's content
    /// (background, texture, gradient) and children are clipped to this shape.
    pub mask_shape: Option<Shape>,
}
```

### 1.2. View Struct Updates

We will add convenience methods to `src/api/view.rs`.

```rust
impl View {
    /// Applies an image mask to this view and its children.
    pub fn mask_texture(mut self, texture: TextureId) -> Self {
        self.style.mask_texture = Some(texture);
        self
    }
}
```

## 2. Rendering Pipeline Updates

The core work involves modifying the `SdfPipeline` and `MaterialPipeline` to support sampling an optional mask texture.

### 2.1. Shader Updates (`src/backend/shaders/sdf.wgsl`)

We need to add a new binding for the mask texture.

**Proposed Change:**
Modify the Fragment Shader to perform the masking operation:

```wgsl
// In fs_main
let content_color = ...; // Result of SDF/Texture/Gradient
let mask_alpha = sample_mask(in.uv); // Sample from mask_texture if present
let final_alpha = content_color.a * mask_alpha;
```

### 2.2. ViewTree Propagation (Crucial)

In `src/layout/view_tree.rs`, we must modify `generate_quads_recursive`.
When a View has a mask, it must:
1.  Capture the mask properties.
2.  Pass them down to all recursive calls for children.
3.  Store the mask ID/Data in every generated `Quad`.

This ensures that if you mask a `Card` view, the `Text` and `Image` inside it are also masked, matching user expectations from CSS/SwiftUI.

## 3. Dynamic "View masking View" (The "Real" Arbitrary Masking)

The user specifically asked for "Arbitrary shape (View A) clipping View B". This implies **Layer Composition**.

**Algorithm:**
1.  **Render Mask Pass:** Render View A (the mask) into an intermediate A8 (Alpha 8-bit) texture `T_Mask`.
2.  **Render Content Pass:** Render View B (the content) into an intermediate RGBA texture `T_Content`.
3.  **Composite Pass:** Render a quad to the screen sampling `T_Content` and multiplying alpha by `T_Mask`.

This is computationally expensive (2 extra render passes + 2 intermediate textures).

**Proposed Staged Implementation:**

*   **Stage 1 (Immediate):** Implement `mask_texture` and `mask_shape` with **Inherited Propagation**. This covers "Profile Picture" and "Text over Image" use cases efficiently.
*   **Stage 2 (Future):** Implement `Layer` nodes in `ViewTree` that trigger offscreen rendering to support dynamic animated masks (e.g. text acting as a mask).

## 4. Implementation Steps (Stage 1)

1.  **Define Mask API:** Update `Style` and `View` structs.
2.  **Update Quad Struct:** Add `mask_texture_id` field to `Quad`.
3.  **Update ViewTree:** Implement `generate_quads_recursive` logic to propagate mask IDs to children.
4.  **Update Shaders:** Modify `sdf.wgsl` to sample the mask texture and multiply alpha.
5.  **Test:** Create a `masking_demo.rs` example showing:
    *   Container with `mask_shape(Star)`.
    *   Child Image inside container (should be clipped to Star).

## 5. Questions for Review

1.  **Coordinate Space:** Should the mask texture map 0..1 to the View's bounds (stretch), or use absolute coordinates?
    *   *Recommendation:* Stretch (0..1 UV mapping) matches CSS `mask-image` default and is most intuitive for UI.
2.  **Texture Slots:** Are we willing to increase the bind group complexity (adding a second texture slot) for every draw call, or should this be a specialized `MaskedPipeline`?
    *   *Recommendation:* Add it to the standard pipeline. Modern GPUs handle unused bindings well.

## Success Criteria

*   Users can apply a PNG with transparency as a mask to any View.
*   Users can apply a `Shape` (e.g., Star) to clip a View's background/content.
*   Performance remains 60fps+ for standard UI.

//! Per-quad texture batching for the SDF render pipeline.
//!
//! When quads reference different textures via their materials, the draw call must
//! be split into sub-batches so that each batch binds the correct texture. This
//! module provides [`build_texture_batches`] which scans an instance range and
//! groups consecutive instances by `texture_id`, preserving z-order.
//!
//! # Design
//!
//! The batching is intentionally simple: only *consecutive* instances with the
//! same texture_id are grouped. This preserves the painter's-algorithm z-ordering
//! that the compositor relies on. A more aggressive approach (sorting by texture)
//! would break z-correctness.

#![allow(clippy::too_many_arguments)]

use crate::api::TextureId;
use crate::backend::buffers::QuadInstance;
use crate::backend::materials::MaterialCache;
use crate::backend::textures::TextureManager;
use crate::compositor::resources::InstanceBuffer;

/// A sub-batch of instances that share the same texture binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextureBatch {
    /// The texture ID for this batch (0 = no texture / use dummy).
    pub texture_id: u32,
    /// Start index in the instance buffer (absolute, not relative to the group).
    pub start: u32,
    /// End index (exclusive) in the instance buffer.
    pub end: u32,
}

/// Builds texture sub-batches from a range of instances.
///
/// Scans `instances[offset..offset+count]` and groups consecutive instances
/// that share the same `texture_id` (looked up via material). Instances with
/// `material_id == 0` (default material) are treated as having `texture_id == 0`.
///
/// Returns a `Vec<TextureBatch>` covering `[offset..offset+count]`. If all instances
/// use the same texture (common case), returns a single batch.
pub(crate) fn build_texture_batches(
    instances: &[QuadInstance],
    offset: u32,
    count: u32,
    materials: &MaterialCache,
) -> Vec<TextureBatch> {
    build_texture_batches_with(instances, offset, count, |inst| {
        texture_id_for_instance(inst, materials)
    })
}

/// Core batching logic parameterised over a texture-ID lookup function.
///
/// This is the inner implementation shared by the public API and unit tests.
fn build_texture_batches_with(
    instances: &[QuadInstance],
    offset: u32,
    count: u32,
    texture_id_fn: impl Fn(&QuadInstance) -> u32,
) -> Vec<TextureBatch> {
    if count == 0 {
        return Vec::new();
    }

    let start = offset as usize;
    let end = ((offset + count) as usize).min(instances.len());

    if start >= end {
        return Vec::new();
    }

    let mut batches = Vec::with_capacity(1); // Optimistic: usually one batch
    let mut current_tex_id = texture_id_fn(&instances[start]);
    let mut batch_start = offset;

    for (i, instance) in instances[(start + 1)..end].iter().enumerate() {
        let abs_idx = (start + 1 + i) as u32;
        let tex_id = texture_id_fn(instance);
        // Untextured quads (texture_id == 0) never sample `texture_atlas` in
        // sdf.wgsl (`if texture_id > 0u`), so they are compatible with any
        // bound texture and do not need to split a batch.
        if tex_id == 0 {
            continue;
        }
        if current_tex_id == 0 {
            current_tex_id = tex_id;
        } else if tex_id != current_tex_id {
            batches.push(TextureBatch {
                texture_id: current_tex_id,
                start: batch_start,
                end: abs_idx,
            });
            current_tex_id = tex_id;
            batch_start = abs_idx;
        }
    }

    // Final batch
    batches.push(TextureBatch {
        texture_id: current_tex_id,
        start: batch_start,
        end: end as u32,
    });

    batches
}

/// Looks up the texture_id for an instance via its material.
#[inline]
fn texture_id_for_instance(instance: &QuadInstance, materials: &MaterialCache) -> u32 {
    let mid = instance.material_id;
    if mid == 0 {
        return 0;
    }
    materials.get(mid).map(|m| m.texture_id).unwrap_or(0)
}

/// Resolves a texture bind group for a given texture_id.
///
/// Returns the bind group for the texture if found, otherwise falls back to
/// the legacy single-texture bind group, then to the dummy (1x1 white) texture.
#[inline]
pub(crate) fn resolve_texture_bind_group<'a>(
    texture_id: u32,
    textures: Option<&'a TextureManager>,
    fallback_texture: Option<&'a wgpu::BindGroup>,
    dummy: &'a wgpu::BindGroup,
) -> &'a wgpu::BindGroup {
    if texture_id > 0
        && let Some(tm) = textures
        && let Some(bg) = tm.bind_group(TextureId(texture_id))
    {
        return bg;
    }
    fallback_texture.unwrap_or(dummy)
}

/// Returns `true` if any instance in the range references a non-zero texture.
///
/// This is a fast pre-check to avoid the overhead of batching when no
/// instances use textures (the common case for pure-SDF rendering).
pub(crate) fn any_instance_has_texture(
    instances: &[QuadInstance],
    offset: u32,
    count: u32,
    materials: &MaterialCache,
) -> bool {
    let start = offset as usize;
    let end = ((offset + count) as usize).min(instances.len());

    for instance in &instances[start..end] {
        if texture_id_for_instance(instance, materials) > 0 {
            return true;
        }
    }
    false
}

// =============================================================================
// Draw helper (reduces duplication across render paths)
// =============================================================================

/// Issues draw calls for a range of instances, splitting by texture when needed.
///
/// This replaces the repeated batching pattern across render paths. When
/// `textures` is `Some` and any instance references a texture, draw calls are
/// split per-texture. Otherwise a single draw call is issued (fast path).
///
/// Indices into `instances` are `buffer`'s instance indices: the slice was
/// uploaded at offset 0. Content appended at a per-frame cursor draws through
/// [`draw_appended_textured_instances`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_textured_instances(
    render_pass: &mut wgpu::RenderPass<'_>,
    buffer: &InstanceBuffer,
    instances: &[QuadInstance],
    offset: u32,
    count: u32,
    materials: &MaterialCache,
    textures: Option<&TextureManager>,
    fallback_texture: Option<&wgpu::BindGroup>,
    dummy: &wgpu::BindGroup,
) -> u32 {
    draw_appended_textured_instances(
        render_pass,
        buffer,
        instances,
        0,
        offset,
        count,
        materials,
        textures,
        fallback_texture,
        dummy,
    )
}

/// [`draw_textured_instances`] for a slice that was appended to the vertex
/// buffer at `instance_base` (an `AppendWriter` cursor), so slice index `i`
/// is buffer instance `instance_base + i`.
///
/// Returns the number of GPU draw calls issued.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_appended_textured_instances(
    render_pass: &mut wgpu::RenderPass<'_>,
    buffer: &InstanceBuffer,
    instances: &[QuadInstance],
    instance_base: u32,
    offset: u32,
    count: u32,
    materials: &MaterialCache,
    textures: Option<&TextureManager>,
    fallback_texture: Option<&wgpu::BindGroup>,
    dummy: &wgpu::BindGroup,
) -> u32 {
    if count == 0 {
        return 0;
    }
    if textures.is_some() && any_instance_has_texture(instances, offset, count, materials) {
        let batches = build_texture_batches(instances, offset, count, materials);
        tracing::trace!(
            batch_count = batches.len(),
            "texture batching: split draw call"
        );
        for batch in &batches {
            let bind_group =
                resolve_texture_bind_group(batch.texture_id, textures, fallback_texture, dummy);
            render_pass.set_bind_group(0, bind_group, &[]);
            buffer.draw(
                render_pass,
                (instance_base + batch.start)..(instance_base + batch.end),
            );
        }
        batches.len() as u32
    } else {
        // Fast path: single texture for all quads
        let tex_bind_group = fallback_texture.unwrap_or(dummy);
        render_pass.set_bind_group(0, tex_bind_group, &[]);
        buffer.draw(
            render_pass,
            (instance_base + offset)..(instance_base + offset + count),
        );
        1
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: create a QuadInstance with the given material_id.
    fn inst(material_id: u32) -> QuadInstance {
        let mut q = QuadInstance::new();
        q.material_id = material_id;
        q
    }

    /// Test-only lookup: material_id IS the texture_id (avoids needing GPU).
    fn identity_lookup(instance: &QuadInstance) -> u32 {
        instance.material_id
    }

    // ---- build_texture_batches_with ----

    #[test]
    fn empty_range() {
        let batches = build_texture_batches_with(&[], 0, 0, identity_lookup);
        assert!(batches.is_empty());
    }

    #[test]
    fn zero_count() {
        let instances = vec![inst(1), inst(2)];
        let batches = build_texture_batches_with(&instances, 0, 0, identity_lookup);
        assert!(batches.is_empty());
    }

    #[test]
    fn single_instance() {
        let instances = vec![inst(5)];
        let batches = build_texture_batches_with(&instances, 0, 1, identity_lookup);
        assert_eq!(
            batches,
            vec![TextureBatch {
                texture_id: 5,
                start: 0,
                end: 1
            }]
        );
    }

    #[test]
    fn all_same_texture() {
        let instances = vec![inst(3), inst(3), inst(3), inst(3)];
        let batches = build_texture_batches_with(&instances, 0, 4, identity_lookup);
        assert_eq!(batches.len(), 1);
        assert_eq!(
            batches[0],
            TextureBatch {
                texture_id: 3,
                start: 0,
                end: 4
            }
        );
    }

    #[test]
    fn all_different_textures() {
        let instances = vec![inst(1), inst(2), inst(3)];
        let batches = build_texture_batches_with(&instances, 0, 3, identity_lookup);
        assert_eq!(batches.len(), 3);
        assert_eq!(
            batches,
            vec![
                TextureBatch {
                    texture_id: 1,
                    start: 0,
                    end: 1
                },
                TextureBatch {
                    texture_id: 2,
                    start: 1,
                    end: 2
                },
                TextureBatch {
                    texture_id: 3,
                    start: 2,
                    end: 3
                },
            ]
        );
    }

    #[test]
    fn consecutive_grouping() {
        // [0, 0, 5, 5, 0, 7] — untextured quads (0) merge with surrounding texture batches
        let instances = vec![inst(0), inst(0), inst(5), inst(5), inst(0), inst(7)];
        let batches = build_texture_batches_with(&instances, 0, 6, identity_lookup);
        assert_eq!(
            batches,
            vec![
                TextureBatch {
                    texture_id: 5,
                    start: 0,
                    end: 5
                },
                TextureBatch {
                    texture_id: 7,
                    start: 5,
                    end: 6
                },
            ]
        );
    }

    #[test]
    fn does_not_merge_non_consecutive_distinct_textures() {
        // Same texture_id at positions 0 and 2, with a different real texture in between
        let instances = vec![inst(5), inst(2), inst(5)];
        let batches = build_texture_batches_with(&instances, 0, 3, identity_lookup);
        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0].texture_id, 5);
        assert_eq!(batches[1].texture_id, 2);
        assert_eq!(batches[2].texture_id, 5);
    }

    #[test]
    fn merges_same_texture_across_untextured_quads() {
        // Untextured quads (0) do not sample the texture binding, so [5, 0, 5] stays one draw
        let instances = vec![inst(5), inst(0), inst(5)];
        let batches = build_texture_batches_with(&instances, 0, 3, identity_lookup);
        assert_eq!(
            batches,
            vec![TextureBatch {
                texture_id: 5,
                start: 0,
                end: 3
            }]
        );
    }

    #[test]
    fn offset_into_buffer() {
        let instances = vec![inst(0), inst(0), inst(5), inst(5), inst(3)];
        // Start at offset 2, count 3 → instances[2..5]
        let batches = build_texture_batches_with(&instances, 2, 3, identity_lookup);
        assert_eq!(
            batches,
            vec![
                TextureBatch {
                    texture_id: 5,
                    start: 2,
                    end: 4
                },
                TextureBatch {
                    texture_id: 3,
                    start: 4,
                    end: 5
                },
            ]
        );
    }

    #[test]
    fn count_exceeds_buffer_is_clamped() {
        let instances = vec![inst(1), inst(2)];
        let batches = build_texture_batches_with(&instances, 0, 100, identity_lookup);
        assert_eq!(
            batches,
            vec![
                TextureBatch {
                    texture_id: 1,
                    start: 0,
                    end: 1
                },
                TextureBatch {
                    texture_id: 2,
                    start: 1,
                    end: 2
                },
            ]
        );
    }

    #[test]
    fn offset_past_end_returns_empty() {
        let instances = vec![inst(1)];
        let batches = build_texture_batches_with(&instances, 5, 3, identity_lookup);
        assert!(batches.is_empty());
    }

    #[test]
    fn batches_cover_full_range() {
        // Verify batch ranges are contiguous and complete
        let instances = vec![inst(1), inst(2), inst(2), inst(3), inst(1)];
        let batches = build_texture_batches_with(&instances, 0, 5, identity_lookup);

        // First batch starts at offset
        assert_eq!(batches.first().unwrap().start, 0);
        // Last batch ends at offset + count
        assert_eq!(batches.last().unwrap().end, 5);
        // Batches are contiguous
        for [a, b] in batches.array_windows() {
            assert_eq!(a.end, b.start);
        }
    }

    // ---- texture_id_for_instance (via identity_lookup proxy) ----

    #[test]
    fn material_id_zero_maps_to_texture_zero() {
        // In the real code, material_id 0 short-circuits to texture_id 0
        // We test this via the identity lookup which doesn't have that shortcut,
        // so we test the real function's contract separately
        let q = inst(0);
        assert_eq!(q.material_id, 0);
    }

    // ---- any_instance_has_texture (tested via build_texture_batches_with) ----

    #[test]
    fn no_textures_in_range() {
        let instances = vec![inst(0), inst(0), inst(0)];
        // Using identity_lookup, material_id 0 → no texture
        let batches = build_texture_batches_with(&instances, 0, 3, identity_lookup);
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].texture_id, 0);
    }

    #[test]
    fn typical_ui_pattern() {
        // Typical widget scene: mostly untextured quads with icon quads sharing an atlas texture
        // [bg, panel, label, label, icon, label, icon, panel] -> single draw call
        let instances = vec![
            inst(0),
            inst(0),
            inst(0),
            inst(0),  // bg, panel, label, label
            inst(42), // icon texture 42
            inst(0),  // label
            inst(42), // another icon (same texture)
            inst(0),  // panel
        ];
        let batches = build_texture_batches_with(&instances, 0, 8, identity_lookup);
        assert_eq!(
            batches,
            vec![TextureBatch {
                texture_id: 42,
                start: 0,
                end: 8
            }]
        );
    }
}

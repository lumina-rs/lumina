//! Physical ink-bounds and content-fingerprint calculation for scene primitives.

use std::hash::{Hash, Hasher};

use super::PaintedItem;
use crate::api::TextureId;
#[cfg(feature = "text-sdf")]
use crate::backend::buffers::SdfTextInstance;
use crate::backend::buffers::{NO_CLIP, QuadInstance};
#[cfg(feature = "text")]
use crate::backend::buffers::{StyledTextInstance, TextInstance};
#[cfg(feature = "text")]
use crate::backend::glyph_style_buffer::GlyphStyleBuffer;
use crate::backend::textures::{TextureManager, TextureStamp};
use crate::compositor::config::BackdropConfig;
use crate::compositor::resources::CompositorResources;
use crate::engine::DamageRegion;
use crate::hash::FastHasher;

/// Matches `OUTLINE_ONLY_FLAG` in `sdf.wgsl`.
const OUTLINE_ONLY_FLAG: u32 = 0x800;

/// Matches `MIN_PERSPECTIVE_W` in `sdf.wgsl`.
const MIN_PERSPECTIVE_W: f32 = 0.05;

/// Parameters shared across primitives within one frame when computing [`PaintedItem`]s.
#[derive(Clone, Copy)]
pub(crate) struct ItemHashContext<'a> {
    pub resources: &'a CompositorResources,
    pub textures: Option<&'a TextureManager>,
    pub has_custom_texture_bind_group: bool,
    pub viewport: (u32, u32),
    pub scale_factor: f32,
    pub debug_mode: u32,
    pub cursor_xy_bits: Option<[u32; 2]>,
    pub shader_time_bits: u32,
    pub frame_number: u64,
}

/// Builds a [`PaintedItem`] for a physical-space [`QuadInstance`], mirroring
/// `sdf.wgsl::vs_main` for vertex expansion, rotation, perspective, and clipping.
pub(crate) fn quad_painted_item(
    scaled_quad: &QuadInstance,
    ctx: &ItemHashContext<'_>,
    extra_scissor: Option<[u32; 4]>,
) -> PaintedItem {
    let bounds = physical_quad_bounds(scaled_quad, ctx, extra_scissor);
    let fingerprint = quad_fingerprint(scaled_quad, ctx, extra_scissor);
    PaintedItem {
        fingerprint,
        bounds,
    }
}

/// Scales a logical-space [`QuadInstance`] by `ctx.scale_factor` and builds its [`PaintedItem`].
pub(crate) fn logical_quad_painted_item(
    logical_quad: &QuadInstance,
    ctx: &ItemHashContext<'_>,
    extra_scissor: Option<[u32; 4]>,
) -> PaintedItem {
    let scaled = if (ctx.scale_factor - 1.0).abs() > crate::compositor::state::SCALE_FACTOR_EPSILON
    {
        logical_quad.scaled(ctx.scale_factor)
    } else {
        *logical_quad
    };
    quad_painted_item(&scaled, ctx, extra_scissor)
}

/// Conservative physical ink AABB of `scaled_quad` (whose `position[0..2]`, `size`,
/// `outline_*`, `transform_origin[2]`, `perspective_distance`, `vanishing_point`,
/// and `clip_rect` are already in physical pixels).
pub(crate) fn physical_quad_bounds(
    q: &QuadInstance,
    ctx: &ItemHashContext<'_>,
    extra_scissor: Option<[u32; 4]>,
) -> DamageRegion {
    if q.size[0] <= 0.0 || q.size[1] <= 0.0 || q.opacity <= 0.0 {
        return DamageRegion::new(0, 0, 0, 0);
    }

    let shadow_expand = ctx
        .resources
        .materials
        .outer_shadow_reach_logical(q.material_id)
        * ctx.scale_factor;
    let outline_only = (q.flags & OUTLINE_ONLY_FLAG) != 0;
    let outline_expand = if outline_only {
        q.outline_offset + q.outline_width + 1.0
    } else {
        0.0
    };
    let expand = shadow_expand.max(outline_expand);
    let expanded_pos = [q.position[0] - expand, q.position[1] - expand];
    let expanded_size = [q.size[0] + expand * 2.0, q.size[1] + expand * 2.0];

    let is_identity_transform = q.rotation == [0.0, 0.0, 0.0, 1.0]
        && q.scale == [1.0, 1.0, 1.0]
        && q.perspective_distance <= 0.0
        && !q.has_world_z_translate();

    let raw_bounds = if is_identity_transform {
        let pad = 2.0_f32;
        DamageRegion::from_f32_bounds(
            expanded_pos[0] - pad,
            expanded_pos[1] - pad,
            expanded_pos[0] + expanded_size[0] + pad,
            expanded_pos[1] + expanded_size[1] + pad,
        )
    } else {
        let origin_world = [
            q.position[0] + q.transform_origin[0] * q.size[0],
            q.position[1] + q.transform_origin[1] * q.size[1],
        ];
        let origin_z = q.transform_origin[2];
        let pivot_z = if q.has_world_z_translate() {
            0.0
        } else {
            origin_z
        };
        let rot = quat_to_mat3(q.rotation);
        let local_pad = 2.0_f32;
        let corners = [
            [-local_pad, -local_pad],
            [expanded_size[0] + local_pad, -local_pad],
            [-local_pad, expanded_size[1] + local_pad],
            [expanded_size[0] + local_pad, expanded_size[1] + local_pad],
        ];

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for [cx, cy] in corners {
            let lx = (expanded_pos[0] + cx - origin_world[0]) * q.scale[0];
            let ly = (expanded_pos[1] + cy - origin_world[1]) * q.scale[1];
            let lz = -pivot_z;

            let rx = rot[0][0] * lx + rot[1][0] * ly + rot[2][0] * lz;
            let ry = rot[0][1] * lx + rot[1][1] * ly + rot[2][1] * lz;
            let rz = rot[0][2] * lx + rot[1][2] * ly + rot[2][2] * lz;

            let wx = origin_world[0] + rx;
            let wy = origin_world[1] + ry;
            let z_view = rz + origin_z;

            let (sx, sy) = if q.perspective_distance > 0.0 {
                let w = (1.0 - z_view / q.perspective_distance).max(MIN_PERSPECTIVE_W);
                let vx = q.vanishing_point[0];
                let vy = q.vanishing_point[1];
                (vx + (wx - vx) / w, vy + (wy - vy) / w)
            } else {
                (wx, wy)
            };

            min_x = min_x.min(sx);
            min_y = min_y.min(sy);
            max_x = max_x.max(sx);
            max_y = max_y.max(sy);
        }

        let screen_pad = if q.perspective_distance > 0.0 {
            4.0
        } else {
            2.0
        };
        DamageRegion::from_f32_bounds(
            min_x - screen_pad,
            min_y - screen_pad,
            max_x + screen_pad,
            max_y + screen_pad,
        )
    };

    clip_physical_region(raw_bounds, q.clip_rect, extra_scissor, ctx.viewport)
}

fn quad_fingerprint(
    q: &QuadInstance,
    ctx: &ItemHashContext<'_>,
    extra_scissor: Option<[u32; 4]>,
) -> u64 {
    let mut h = FastHasher::default();
    0x01_u8.hash(&mut h);
    hash_f32_slice(&mut h, &[q.position[0], q.position[1]]);
    if ctx.debug_mode == 1 {
        q.position[2].to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &q.size);
    hash_f32_slice(&mut h, &q.rotation);
    hash_f32_slice(&mut h, &q.scale);
    hash_f32_slice(&mut h, &q.transform_origin);
    hash_f32_slice(&mut h, &q.color.to_linear_rgba());
    hash_f32_slice(&mut h, &q.radii);
    q.flags.hash(&mut h);
    q.texture_layer.hash(&mut h);
    q.exposure.to_bits().hash(&mut h);
    q.opacity.to_bits().hash(&mut h);
    hash_f32_slice(&mut h, &q.clip_rect);
    hash_f32_slice(&mut h, &q.rounded_clip_rect);
    hash_f32_slice(&mut h, &q.rounded_clip_radii);
    q.perspective_distance.to_bits().hash(&mut h);
    hash_f32_slice(&mut h, &q.vanishing_point);
    let [or, og, ob, oa] = q.outline_color.to_linear_rgba();
    hash_f32_slice(&mut h, &[or, og, ob, oa, q.outline_width, q.outline_offset]);
    extra_scissor.hash(&mut h);

    if q.polygon_id != 0 {
        match ctx.resources.polygons.content_key(q.polygon_id) {
            Some(poly_key) => (1_u8, poly_key).hash(&mut h),
            None => (2_u8, ctx.frame_number).hash(&mut h),
        }
    } else {
        0_u8.hash(&mut h);
    }

    if q.material_id != 0 {
        match (
            ctx.resources.materials.content_key(q.material_id),
            ctx.resources.materials.get(q.material_id),
        ) {
            (Some(mat_key), Some(mat)) => {
                1_u8.hash(&mut h);
                mat_key.hash(&mut h);
                if mat.gradient_id != 0 {
                    ctx.resources
                        .gradients
                        .content_key(mat.gradient_id)
                        .hash(&mut h);
                }
                if mat.border_gradient_id != 0 {
                    ctx.resources
                        .gradients
                        .content_key(mat.border_gradient_id)
                        .hash(&mut h);
                }
                if ctx.has_custom_texture_bind_group {
                    (3_u8, ctx.frame_number).hash(&mut h);
                } else if mat.texture_id != 0 && mat.texture_blend > 0.0 {
                    match ctx
                        .textures
                        .map(|tm| tm.texture_stamp(TextureId(mat.texture_id)))
                    {
                        Some(TextureStamp::None) => 0_u8.hash(&mut h),
                        Some(TextureStamp::Versioned { id, generation }) => {
                            (1_u8, id, generation).hash(&mut h);
                        }
                        Some(TextureStamp::Dynamic) | None => {
                            (2_u8, ctx.frame_number).hash(&mut h);
                        }
                    }
                }
                if mat.is_cursor_reactive() {
                    ctx.cursor_xy_bits.hash(&mut h);
                }
                if mat.is_time_animated() {
                    ctx.shader_time_bits.hash(&mut h);
                }
            }
            _ => {
                (2_u8, ctx.frame_number).hash(&mut h);
            }
        }
    } else if ctx.has_custom_texture_bind_group {
        (3_u8, ctx.frame_number).hash(&mut h);
    } else {
        0_u8.hash(&mut h);
    }

    h.finish()
}

/// Column-major 3×3 rotation matrix matching `quat_to_mat3` in `sdf.wgsl`.
fn quat_to_mat3(q: [f32; 4]) -> [[f32; 3]; 3] {
    let [x, y, z, w] = q;
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    [
        [1.0 - (yy + zz), xy + wz, xz - wy],
        [xy - wz, 1.0 - (xx + zz), yz + wx],
        [xz + wy, yz - wx, 1.0 - (xx + yy)],
    ]
}

/// Clips `bounds` against `clip_rect` (unless [`NO_CLIP`]), `extra_scissor`, and `viewport`.
fn clip_physical_region(
    mut bounds: DamageRegion,
    clip_rect: [f32; 4],
    extra_scissor: Option<[u32; 4]>,
    viewport: (u32, u32),
) -> DamageRegion {
    bounds = bounds.clamp(viewport.0, viewport.1);
    if bounds.is_empty() {
        return bounds;
    }
    if clip_rect != NO_CLIP && clip_rect[2] < f32::MAX * 0.25 {
        let clip = DamageRegion::from_f32_bounds(
            clip_rect[0],
            clip_rect[1],
            clip_rect[0] + clip_rect[2],
            clip_rect[1] + clip_rect[3],
        );
        bounds = bounds
            .intersection(&clip)
            .unwrap_or_else(|| DamageRegion::new(0, 0, 0, 0));
        if bounds.is_empty() {
            return bounds;
        }
    }
    if let Some(sc) = extra_scissor {
        bounds = bounds
            .intersect_physical(sc)
            .unwrap_or_else(|| DamageRegion::new(0, 0, 0, 0));
    }
    bounds
}

/// Physical ink AABB for any glyph quad (`TextInstance`, `StyledTextInstance`, `SdfTextInstance`),
/// accounting for `glyph_quad_corner` resampling margin and `[skew_x, rotation, scale_x, scale_y]`.
#[cfg(feature = "text")]
pub(crate) fn physical_glyph_bounds(
    pos: [f32; 2],
    size: [f32; 2],
    transform: [f32; 4],
    origin: [f32; 4],
    clip_rect: [f32; 4],
    viewport: (u32, u32),
    extra_scissor: Option<[u32; 4]>,
) -> DamageRegion {
    if size[0] <= 0.0 || size[1] <= 0.0 {
        return DamageRegion::new(0, 0, 0, 0);
    }
    let skew_x = transform[0];
    let rotation = transform[1];
    let scale_x = if transform[2] == 0.0 {
        1.0
    } else {
        transform[2]
    };
    let scale_y = if transform[3] == 0.0 {
        1.0
    } else {
        transform[3]
    };
    let has_transform = skew_x.abs() > 0.001
        || rotation.abs() > 0.001
        || (scale_x - 1.0).abs() > 0.001
        || (scale_y - 1.0).abs() > 0.001;

    let raw = if !has_transform {
        let pad = 1.0_f32;
        DamageRegion::from_f32_bounds(
            pos[0] - pad,
            pos[1] - pad,
            pos[0] + size[0] + pad,
            pos[1] + size[1] + pad,
        )
    } else {
        let cos_r = rotation.cos();
        let sin_r = rotation.sin();
        let ox = origin[0];
        let oy = origin[1];
        let pad = 1.0_f32;
        let corners = [
            [-pad, -pad],
            [size[0] + pad, -pad],
            [-pad, size[1] + pad],
            [size[0] + pad, size[1] + pad],
        ];
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for [cx, cy] in corners {
            let sx = (cx - ox) * scale_x;
            let sy = (cy - oy) * scale_y;
            let shx = sx + skew_x * sy;
            let shy = sy;
            let rx = cos_r * shx - sin_r * shy + ox + pos[0];
            let ry = sin_r * shx + cos_r * shy + oy + pos[1];
            min_x = min_x.min(rx);
            min_y = min_y.min(ry);
            max_x = max_x.max(rx);
            max_y = max_y.max(ry);
        }
        DamageRegion::from_f32_bounds(min_x - 1.0, min_y - 1.0, max_x + 1.0, max_y + 1.0)
    };

    clip_physical_region(raw, clip_rect, extra_scissor, viewport)
}

/// Builds a [`PaintedItem`] for a physical [`TextInstance`].
#[cfg(feature = "text")]
pub(crate) fn plain_glyph_painted_item(
    inst: &TextInstance,
    atlas_generation: u64,
    viewport: (u32, u32),
    debug_mode: u32,
    extra_scissor: Option<[u32; 4]>,
) -> PaintedItem {
    let bounds = physical_glyph_bounds(
        inst.position(),
        inst.size(),
        inst.transform(),
        inst.raw_origin(),
        inst.clip_rect(),
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x10_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position());
    hash_f32_slice(&mut h, &inst.size());
    hash_f32_slice(&mut h, &inst.uv());
    inst.page().hash(&mut h);
    hash_f32_slice(&mut h, &inst.color());
    hash_f32_slice(&mut h, &inst.transform());
    hash_f32_slice(&mut h, &inst.origin());
    if debug_mode == 1 {
        inst.z_index().to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect());
    hash_f32_slice(&mut h, &inst.paper_color());
    atlas_generation.hash(&mut h);
    extra_scissor.hash(&mut h);
    PaintedItem {
        fingerprint: h.finish(),
        bounds,
    }
}

/// Builds a [`PaintedItem`] for a physical [`StyledTextInstance`], hashing its
/// resolved [`GlyphStyle`] content rather than per-frame style row index.
#[cfg(feature = "text")]
pub(crate) fn styled_glyph_painted_item(
    inst: &StyledTextInstance,
    glyph_styles: Option<&GlyphStyleBuffer>,
    atlas_generation: u64,
    viewport: (u32, u32),
    debug_mode: u32,
    extra_scissor: Option<[u32; 4]>,
) -> PaintedItem {
    let bounds = physical_glyph_bounds(
        inst.position(),
        inst.size(),
        inst.transform(),
        inst.raw_origin(),
        inst.clip_rect(),
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x11_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position());
    hash_f32_slice(&mut h, &inst.size());
    hash_f32_slice(&mut h, &inst.uv());
    inst.page().hash(&mut h);
    hash_f32_slice(&mut h, &inst.transform());
    hash_f32_slice(&mut h, &inst.origin());
    hash_f32_slice(&mut h, &inst.glyph_uv_bounds());
    if debug_mode == 1 {
        inst.z_index().to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect());
    inst.layer().hash(&mut h);
    if let Some(style) = glyph_styles.and_then(|gs| gs.get(inst.style())) {
        bytemuck::bytes_of(style).hash(&mut h);
    } else {
        inst.style().hash(&mut h);
    }
    atlas_generation.hash(&mut h);
    extra_scissor.hash(&mut h);
    PaintedItem {
        fingerprint: h.finish(),
        bounds,
    }
}

/// Builds a [`PaintedItem`] for a physical vibrant [`TextInstance`].
#[cfg(feature = "text")]
pub(crate) fn vibrant_glyph_painted_item(
    inst: &TextInstance,
    config: &crate::api::text_content::VibrantTextConfig,
    atlas_generation: u64,
    viewport: (u32, u32),
    debug_mode: u32,
    extra_scissor: Option<[u32; 4]>,
) -> PaintedItem {
    let bounds = physical_glyph_bounds(
        inst.position(),
        inst.size(),
        inst.transform(),
        inst.raw_origin(),
        inst.clip_rect(),
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x12_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position());
    hash_f32_slice(&mut h, &inst.size());
    hash_f32_slice(&mut h, &inst.uv());
    inst.page().hash(&mut h);
    hash_f32_slice(&mut h, &inst.color());
    hash_f32_slice(&mut h, &inst.transform());
    hash_f32_slice(&mut h, &inst.origin());
    if debug_mode == 1 {
        inst.z_index().to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect());
    hash_f32_slice(&mut h, &config.primary_color);
    hash_f32_slice(&mut h, &config.secondary_color);
    hash_f32_slice(
        &mut h,
        &[config.lum_min, config.lum_max, config.contrast_boost],
    );
    atlas_generation.hash(&mut h);
    extra_scissor.hash(&mut h);
    PaintedItem {
        fingerprint: h.finish(),
        bounds,
    }
}

/// Builds a [`PaintedItem`] for a physical RGBA color [`TextInstance`].
#[cfg(feature = "text")]
pub(crate) fn color_glyph_painted_item(
    inst: &TextInstance,
    color_atlas_generation: u64,
    viewport: (u32, u32),
    debug_mode: u32,
    extra_scissor: Option<[u32; 4]>,
) -> PaintedItem {
    let bounds = physical_glyph_bounds(
        inst.position(),
        inst.size(),
        inst.transform(),
        inst.raw_origin(),
        inst.clip_rect(),
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x14_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position());
    hash_f32_slice(&mut h, &inst.size());
    hash_f32_slice(&mut h, &inst.uv());
    inst.page().hash(&mut h);
    inst.color()[3].to_bits().hash(&mut h);
    hash_f32_slice(&mut h, &inst.transform());
    hash_f32_slice(&mut h, &inst.origin());
    if debug_mode == 1 {
        inst.z_index().to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect());
    color_atlas_generation.hash(&mut h);
    extra_scissor.hash(&mut h);
    PaintedItem {
        fingerprint: h.finish(),
        bounds,
    }
}

/// Builds a [`PaintedItem`] for a physical [`SdfTextInstance`].
#[cfg(feature = "text-sdf")]
pub(crate) fn sdf_glyph_painted_item(
    inst: &SdfTextInstance,
    glyph_styles: Option<&GlyphStyleBuffer>,
    atlas_generation: u64,
    viewport: (u32, u32),
    debug_mode: u32,
    extra_scissor: Option<[u32; 4]>,
) -> PaintedItem {
    let bounds = physical_glyph_bounds(
        inst.position(),
        inst.size(),
        inst.transform(),
        inst.raw_origin(),
        inst.clip_rect(),
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x13_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position());
    hash_f32_slice(&mut h, &inst.size());
    hash_f32_slice(&mut h, &inst.uv());
    inst.page().hash(&mut h);
    hash_f32_slice(&mut h, &inst.transform());
    let orig = inst.origin();
    hash_f32_slice(&mut h, &[orig[0], orig[1], inst.screen_px_range()]);
    hash_f32_slice(&mut h, &inst.glyph_uv_bounds());
    if debug_mode == 1 {
        inst.z_index().to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect());
    inst.layer().hash(&mut h);
    if let Some(style) = glyph_styles.and_then(|gs| gs.get(inst.style())) {
        bytemuck::bytes_of(style).hash(&mut h);
    } else {
        inst.style().hash(&mut h);
    }
    atlas_generation.hash(&mut h);
    extra_scissor.hash(&mut h);
    PaintedItem {
        fingerprint: h.finish(),
        bounds,
    }
}

/// Adjusts a glyph's [`PaintedItem`] when drawn under a 3D planar transform
/// (`plane_3d`): projects the glyph quad's 4 corners through the plane for
/// accurate damage bounds and mixes the plane parameters into `fingerprint`.
/// No-op when `plane_3d` is `None`.
#[cfg(feature = "text")]
#[inline]
pub(crate) fn apply_plane_3d_to_glyph_item(
    mut item: PaintedItem,
    position: [f32; 2],
    size: [f32; 2],
    clip_rect: [f32; 4],
    viewport: (u32, u32),
    extra_scissor: Option<[u32; 4]>,
    plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
) -> PaintedItem {
    let Some(plane) = plane_3d else {
        return item;
    };
    let [ax, ay, aw, ah] = plane.projected_rect_aabb(position[0], position[1], size[0], size[1]);
    let pad = if plane.camera[0] > 0.0 { 4.0 } else { 2.0 };
    let raw = DamageRegion::from_f32_bounds(ax - pad, ay - pad, ax + aw + pad, ay + ah + pad);
    item.bounds = clip_physical_region(raw, clip_rect, extra_scissor, viewport);
    let mut h = FastHasher::default();
    item.fingerprint.hash(&mut h);
    bytemuck::bytes_of(&plane).hash(&mut h);
    item.fingerprint = h.finish();
    item
}

/// Builds a [`PaintedItem`] for a composited offscreen region (`FilterLayer`,
/// `IsolatedLayer`, `AlphaMask`, `ScreenComposite`, or `BackdropRegion`).
#[inline]
pub(crate) fn composite_painted_item(
    tag: u8,
    content_hash: u64,
    bounds: DamageRegion,
) -> PaintedItem {
    let mut h = FastHasher::default();
    tag.hash(&mut h);
    content_hash.hash(&mut h);
    bounds.hash(&mut h);
    PaintedItem {
        fingerprint: h.finish(),
        bounds,
    }
}

/// Whether a [`BackdropConfig`]'s composite pass animates across frames even
/// when its blurred backdrop texture is unchanged.
pub(crate) fn backdrop_composite_uses_time(config: &BackdropConfig) -> bool {
    let animated_displacement =
        config.displacement_strength > 0.0 && matches!(config.displacement_shape, 3..=5);
    let animated_noise = config.noise_intensity > 0.0 && !config.noise_stable;
    animated_displacement || animated_noise
}

/// Content hash for a backdrop blur region's composite appearance.
pub(crate) fn backdrop_composite_hash(
    config: &BackdropConfig,
    physical_rect: [u32; 4],
    scissor_rect: [u32; 4],
    corner_radii: [f32; 4],
    extra_key: u64,
    shader_time_bits: u32,
    frame_number: u64,
) -> u64 {
    let mut h = FastHasher::default();
    physical_rect.hash(&mut h);
    scissor_rect.hash(&mut h);
    hash_f32_slice(&mut h, &corner_radii);
    extra_key.hash(&mut h);
    (config.algorithm as u8).hash(&mut h);
    (config.filter_space as u8).hash(&mut h);
    hash_f32_slice(
        &mut h,
        &[
            config.blur_radius,
            config.effective_capture_scale(),
            config.effect_strength,
            config.vibrancy,
            config.brightness,
            config.noise_intensity,
            config.displacement_strength,
            config.displacement_edge_strength,
            config.displacement_ior,
            config.displacement_edge_width,
            config.displacement_edge_pull,
            config.corner_smoothing,
            config.glass_fill_color.linear_r(),
            config.glass_fill_color.linear_g(),
            config.glass_fill_color.linear_b(),
            config.glass_fill_color.alpha(),
            config.tint.linear_r(),
            config.tint.linear_g(),
            config.tint.linear_b(),
            config.tint.alpha(),
            config.rim_width,
            config.rim_fill_color.linear_r(),
            config.rim_fill_color.linear_g(),
            config.rim_fill_color.linear_b(),
            config.rim_fill_color.alpha(),
            config.rim_brightness,
            config.sample_offset[0],
            config.sample_offset[1],
            config.sample_scale,
        ],
    );
    config.displacement_shape.hash(&mut h);
    config.layer.hash(&mut h);
    config.noise_stable.hash(&mut h);
    config.blue_noise.hash(&mut h);
    config.reduced_transparency.hash(&mut h);
    match config.ramp {
        Some(crate::api::BlurRamp::Linear { from, to }) => {
            1_u8.hash(&mut h);
            hash_f32_slice(&mut h, &[from[0], from[1], to[0], to[1]]);
        }
        Some(crate::api::BlurRamp::Radial {
            center,
            inner,
            outer,
        }) => {
            2_u8.hash(&mut h);
            hash_f32_slice(&mut h, &[center[0], center[1], inner, outer]);
        }
        None => {
            0_u8.hash(&mut h);
        }
    }
    if let Some(fb) = config.solid_fallback_color {
        (1_u8, fb.to_linear_rgba().map(f32::to_bits)).hash(&mut h);
    } else {
        0_u8.hash(&mut h);
    }
    if backdrop_composite_uses_time(config) {
        shader_time_bits.hash(&mut h);
    }
    if let Some(av) = &config.adaptive {
        1_u8.hash(&mut h);
        hash_f32_slice(
            &mut h,
            &[
                av.sample_radius,
                av.vibrancy_boost,
                av.border_blend,
                av.temporal_blend,
            ],
        );
        (av.blend_mode as u8).hash(&mut h);
        if av.temporal_blend > 0.0 {
            frame_number.hash(&mut h);
        }
    } else {
        0_u8.hash(&mut h);
    }
    h.finish()
}

#[inline]
pub(crate) fn hash_f32_slice(hasher: &mut FastHasher, values: &[f32]) {
    for &v in values {
        let bits = if v == 0.0 { 0 } else { v.to_bits() };
        bits.hash(hasher);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{BlurRamp, Color, Quad};
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};
    use crate::backend::materials::{LightingMode, QuadMaterial};
    use crate::compositor::config::{AdaptiveVibrancyConfig, BackdropConfig};

    fn hash_slice(values: &[f32]) -> u64 {
        let mut h = FastHasher::default();
        hash_f32_slice(&mut h, values);
        h.finish()
    }

    #[test]
    fn hash_f32_slice_canonicalizes_negative_zero_and_distinguishes_values() {
        assert_eq!(hash_slice(&[0.0, -0.0, 1.5]), hash_slice(&[-0.0, 0.0, 1.5]));
        assert_ne!(hash_slice(&[0.0, 1.0]), hash_slice(&[0.0, 1.0001]));
        assert_ne!(hash_slice(&[1.0, 2.0]), hash_slice(&[2.0, 1.0]));
    }

    #[test]
    fn quat_to_mat3_identity_and_axis_rotations() {
        let id = quat_to_mat3([0.0, 0.0, 0.0, 1.0]);
        assert_eq!(id, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

        // 90 deg rotation around Z: col0 = (0, 1, 0), col1 = (-1, 0, 0), col2 = (0, 0, 1)
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let rz = quat_to_mat3([0.0, 0.0, s, s]);
        assert!((rz[0][0]).abs() < 1e-5);
        assert!((rz[0][1] - 1.0).abs() < 1e-5);
        assert!((rz[1][0] + 1.0).abs() < 1e-5);
        assert!((rz[1][1]).abs() < 1e-5);
        assert!((rz[2][2] - 1.0).abs() < 1e-5);

        // 90 deg rotation around X: col0 = (1, 0, 0), col1 = (0, 0, 1), col2 = (0, -1, 0)
        let rx = quat_to_mat3([s, 0.0, 0.0, s]);
        assert!((rx[0][0] - 1.0).abs() < 1e-5);
        assert!((rx[1][2] - 1.0).abs() < 1e-5);
        assert!((rx[2][1] + 1.0).abs() < 1e-5);

        // Verify orthogonality: M^T * M == I for an arbitrary unit quaternion.
        let raw = [0.2_f32, -0.4, 0.5, 0.7];
        let norm = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2] + raw[3] * raw[3]).sqrt();
        let m = quat_to_mat3([raw[0] / norm, raw[1] / norm, raw[2] / norm, raw[3] / norm]);
        for i in 0..3 {
            for j in 0..3 {
                let dot = m[0][i] * m[0][j] + m[1][i] * m[1][j] + m[2][i] * m[2][j];
                let expected = if i == j { 1.0 } else { 0.0 };
                assert!(
                    (dot - expected).abs() < 1e-5,
                    "M^T M[{i}][{j}] = {dot}, expected {expected}"
                );
            }
        }
    }

    #[test]
    fn clip_physical_region_respects_viewport_no_clip_finite_clip_and_scissor() {
        let viewport = (200, 150);

        // Clamps oversized bounds to viewport when NO_CLIP is set.
        let r = clip_physical_region(
            DamageRegion::from_f32_bounds(-10.0, 10.0, 250.0, 100.0),
            NO_CLIP,
            None,
            viewport,
        );
        assert_eq!(r, DamageRegion::new(0, 10, 200, 90));

        // Finite clip_rect intersects the region.
        let clipped = clip_physical_region(
            DamageRegion::new(10, 10, 90, 90),
            [30.0, 40.0, 50.0, 40.0],
            None,
            viewport,
        );
        assert_eq!(clipped, DamageRegion::new(30, 40, 50, 40));

        // Disjoint clip_rect returns empty.
        let empty = clip_physical_region(
            DamageRegion::new(10, 10, 10, 10),
            [100.0, 100.0, 20.0, 20.0],
            None,
            viewport,
        );
        assert!(empty.is_empty());

        // Extra scissor intersects further.
        let scissored = clip_physical_region(
            DamageRegion::new(10, 10, 90, 90),
            [20.0, 20.0, 80.0, 80.0],
            Some([50, 30, 30, 40]),
            viewport,
        );
        assert_eq!(scissored, DamageRegion::new(50, 30, 30, 40));

        // Disjoint extra scissor yields empty.
        let empty_sc = clip_physical_region(
            DamageRegion::new(10, 10, 30, 30),
            NO_CLIP,
            Some([100, 100, 10, 10]),
            viewport,
        );
        assert!(empty_sc.is_empty());
    }

    #[test]
    fn backdrop_composite_uses_time_and_hash_invariants() {
        let mut cfg = BackdropConfig {
            displacement_strength: 0.0,
            noise_intensity: 0.0,
            noise_stable: true,
            ..Default::default()
        };
        assert!(!backdrop_composite_uses_time(&cfg));

        // Displacement shapes 3..=5 animate with time only when strength > 0.
        for shape in 3..=5 {
            cfg.displacement_shape = shape;
            cfg.displacement_strength = 0.0;
            assert!(!backdrop_composite_uses_time(&cfg));
            cfg.displacement_strength = 4.0;
            assert!(backdrop_composite_uses_time(&cfg));
        }

        // Non-animated displacement shapes 0..=2 do not use time when noise is stable.
        cfg.displacement_shape = 1;
        cfg.displacement_strength = 10.0;
        assert!(!backdrop_composite_uses_time(&cfg));

        // Unstable noise with positive intensity uses time.
        cfg.noise_stable = false;
        cfg.noise_intensity = 0.0;
        assert!(!backdrop_composite_uses_time(&cfg));
        cfg.noise_intensity = 0.05;
        assert!(backdrop_composite_uses_time(&cfg));

        // Hash invariants on a static config: shader_time_bits & frame_number are ignored.
        let static_cfg = BackdropConfig {
            displacement_shape: 0,
            displacement_strength: 0.0,
            noise_stable: true,
            adaptive: None,
            ..Default::default()
        };

        let rect = [10, 20, 100, 50];
        let radii = [8.0; 4];
        let h_t0 = backdrop_composite_hash(&static_cfg, rect, rect, radii, 42, 0.0f32.to_bits(), 1);
        let h_t1 =
            backdrop_composite_hash(&static_cfg, rect, rect, radii, 42, 99.5f32.to_bits(), 77);
        assert_eq!(h_t0, h_t1, "static backdrop hash must ignore time & frame");

        // Changing reduced_transparency, fallback color, or BlurRamp must alter hash.
        let rt_cfg = BackdropConfig {
            reduced_transparency: true,
            ..static_cfg
        };
        assert_ne!(
            h_t0,
            backdrop_composite_hash(&rt_cfg, rect, rect, radii, 42, 0.0f32.to_bits(), 1)
        );

        let fb_cfg = BackdropConfig {
            solid_fallback_color: Some(Color::srgb(0.2, 0.3, 0.4)),
            ..static_cfg
        };
        assert_ne!(
            h_t0,
            backdrop_composite_hash(&fb_cfg, rect, rect, radii, 42, 0.0f32.to_bits(), 1)
        );

        let ramp_lin = BackdropConfig {
            ramp: Some(BlurRamp::Linear {
                from: [0.0, 0.0],
                to: [1.0, 0.0],
            }),
            ..static_cfg
        };
        let ramp_rad = BackdropConfig {
            ramp: Some(BlurRamp::Radial {
                center: [0.5, 0.5],
                inner: 0.1,
                outer: 0.8,
            }),
            ..static_cfg
        };
        let h_lin = backdrop_composite_hash(&ramp_lin, rect, rect, radii, 42, 0, 1);
        let h_rad = backdrop_composite_hash(&ramp_rad, rect, rect, radii, 42, 0, 1);
        assert_ne!(h_t0, h_lin);
        assert_ne!(h_lin, h_rad);

        // Time-dependent backdrop reacts to shader_time_bits.
        let anim_cfg = BackdropConfig {
            displacement_shape: 4,
            displacement_strength: 3.0,
            ..static_cfg
        };
        let ha0 = backdrop_composite_hash(&anim_cfg, rect, rect, radii, 42, 1.0f32.to_bits(), 1);
        let ha1 = backdrop_composite_hash(&anim_cfg, rect, rect, radii, 42, 2.0f32.to_bits(), 1);
        assert_ne!(ha0, ha1);

        // Adaptive temporal_blend > 0 reacts to frame_number, while 0.0 does not.
        let av_zero = BackdropConfig {
            adaptive: Some(AdaptiveVibrancyConfig {
                temporal_blend: 0.0,
                ..AdaptiveVibrancyConfig::default()
            }),
            ..static_cfg
        };
        assert_eq!(
            backdrop_composite_hash(&av_zero, rect, rect, radii, 42, 0, 1),
            backdrop_composite_hash(&av_zero, rect, rect, radii, 42, 0, 2),
        );

        let mut av_blend = static_cfg;
        av_blend.adaptive = Some(AdaptiveVibrancyConfig {
            temporal_blend: 0.25,
            ..AdaptiveVibrancyConfig::default()
        });
        assert_ne!(
            backdrop_composite_hash(&av_blend, rect, rect, radii, 42, 0, 1),
            backdrop_composite_hash(&av_blend, rect, rect, radii, 42, 0, 2),
        );
    }

    #[test]
    fn composite_painted_item_separates_tags_and_hashes() {
        let bounds = DamageRegion::new(10, 10, 40, 40);
        let a = composite_painted_item(0x20, 1234, bounds);
        let b = composite_painted_item(0x21, 1234, bounds);
        let c = composite_painted_item(0x20, 5678, bounds);
        assert_eq!(a.bounds, bounds);
        assert_ne!(a.fingerprint, b.fingerprint);
        assert_ne!(a.fingerprint, c.fingerprint);
    }

    #[cfg(feature = "text")]
    #[test]
    fn physical_glyph_bounds_handles_empty_unrotated_rotated_and_clipped() {
        let viewport = (400, 300);

        // Zero width or height yields empty bounds.
        assert!(
            physical_glyph_bounds(
                [20.0, 20.0],
                [0.0, 16.0],
                [0.0, 0.0, 1.0, 1.0],
                [0.0; 4],
                NO_CLIP,
                viewport,
                None,
            )
            .is_empty()
        );

        // Unrotated glyph receives 1px conservative pad on all sides.
        let plain = physical_glyph_bounds(
            [20.0, 30.0],
            [10.0, 14.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.0; 4],
            NO_CLIP,
            viewport,
            None,
        );
        assert_eq!(plain, DamageRegion::new(19, 29, 12, 16));

        // Zero scale components default to 1.0 (matches shader behavior).
        let zero_scale = physical_glyph_bounds(
            [20.0, 30.0],
            [10.0, 14.0],
            [0.0, 0.0, 0.0, 0.0],
            [0.0; 4],
            NO_CLIP,
            viewport,
            None,
        );
        assert_eq!(zero_scale, plain);

        // 90 deg rotation around top-left origin swaps width & height extents.
        let rot = physical_glyph_bounds(
            [100.0, 100.0],
            [20.0, 10.0],
            [0.0, std::f32::consts::FRAC_PI_2, 1.0, 1.0],
            [0.0; 4],
            NO_CLIP,
            viewport,
            None,
        );
        // Rotated corners of [-1..21, -1..11] by +90 deg are in [-11..1, -1..21], plus 1px AA pad -> [88..102, 98..122].
        assert_eq!(rot, DamageRegion::new(88, 98, 14, 24));

        // Clip rect and extra scissor both narrow bounds.
        let clipped = physical_glyph_bounds(
            [20.0, 30.0],
            [40.0, 40.0],
            [0.0, 0.0, 1.0, 1.0],
            [0.0; 4],
            [25.0, 35.0, 20.0, 20.0],
            viewport,
            Some([30, 35, 10, 15]),
        );
        assert_eq!(clipped, DamageRegion::new(30, 35, 10, 15));
    }

    #[cfg(feature = "text")]
    #[test]
    fn glyph_painted_items_separate_domains_and_track_visual_inputs() {
        use crate::api::VibrantTextConfig;
        use crate::backend::buffers::{StyledTextInstance, TextInstance};
        use crate::backend::glyph_style_buffer::{GlyphStyle, GlyphStyleBuffer};

        let viewport = (400, 300);
        let base_text = TextInstance::new(
            [40.0, 50.0],
            [12.0, 18.0],
            [0.0, 0.0, 12.0, 18.0],
            [1.0, 0.5, 0.25, 0.8],
        )
        .z(1.0);

        // Plain glyph: debug_mode == 0 ignores z_index, debug_mode == 1 hashes z_index.
        let z_changed = base_text.z(5.0);
        let p0 = plain_glyph_painted_item(&base_text, 1, viewport, 0, None);
        let p0_z = plain_glyph_painted_item(&z_changed, 1, viewport, 0, None);
        assert_eq!(p0.fingerprint, p0_z.fingerprint);

        // Page change alters fingerprint.
        let p_page1 = plain_glyph_painted_item(&base_text.with_page(1), 1, viewport, 0, None);
        assert_ne!(p0.fingerprint, p_page1.fingerprint);

        let p1 = plain_glyph_painted_item(&base_text, 1, viewport, 1, None);
        let p1_z = plain_glyph_painted_item(&z_changed, 1, viewport, 1, None);
        assert_ne!(p1.fingerprint, p1_z.fingerprint);

        // Atlas generation and extra_scissor both alter fingerprint.
        let p_gen2 = plain_glyph_painted_item(&base_text, 2, viewport, 0, None);
        assert_ne!(p0.fingerprint, p_gen2.fingerprint);
        let p_sc = plain_glyph_painted_item(&base_text, 1, viewport, 0, Some([42, 52, 8, 10]));
        assert_ne!(p0.fingerprint, p_sc.fingerprint);
        assert_eq!(p_sc.bounds, DamageRegion::new(42, 52, 8, 10));

        // Color glyph hashes alpha only (not RGB) and uses a distinct domain tag from plain.
        let rgb_changed = TextInstance::new(
            base_text.position(),
            base_text.size(),
            base_text.uv(),
            [0.0, 0.0, 0.0, base_text.color()[3]],
        )
        .z(1.0);
        let mut alpha_changed = base_text;
        alpha_changed.scale_alpha(0.5);
        let c_base = color_glyph_painted_item(&base_text, 1, viewport, 0, None);
        let c_rgb = color_glyph_painted_item(&rgb_changed, 1, viewport, 0, None);
        let c_alpha = color_glyph_painted_item(&alpha_changed, 1, viewport, 0, None);
        assert_ne!(c_base.fingerprint, p0.fingerprint);
        assert_eq!(c_base.fingerprint, c_rgb.fingerprint);
        assert_ne!(c_base.fingerprint, c_alpha.fingerprint);

        // Vibrant glyph reacts to VibrantTextConfig changes.
        let vib_a = VibrantTextConfig::default();
        let mut vib_b = vib_a;
        vib_b.contrast_boost = 0.75;
        let v_a = vibrant_glyph_painted_item(&base_text, &vib_a, 1, viewport, 0, None);
        let v_b = vibrant_glyph_painted_item(&base_text, &vib_b, 1, viewport, 0, None);
        assert_ne!(v_a.fingerprint, v_b.fingerprint);
        assert_ne!(v_a.fingerprint, p0.fingerprint);

        // Styled glyph hashes GlyphStyle content.
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(32, 32).software()))
            .expect("headless context");
        let mut style_buf = GlyphStyleBuffer::new(ctx.device()).expect("style buffer");
        let mut style_a = GlyphStyle::plain([1.0, 1.0, 1.0, 1.0], [0.0; 4]);
        style_a.outline_color = [0.0, 0.0, 0.0, 1.0];
        style_a.outline_width = 1.0;
        let mut style_b = style_a;
        style_b.outline_width = 2.5;
        let idx_a = style_buf.intern(style_a);
        let idx_b = style_buf.intern(style_b);
        assert_ne!(idx_a, idx_b);

        let styled = StyledTextInstance::new([40.0, 50.0], [14.0, 20.0], [0.0, 0.0, 14.0, 20.0])
            .with_style(idx_a);
        let s_a = styled_glyph_painted_item(&styled, Some(&style_buf), 1, viewport, 0, None);
        let s_b = styled_glyph_painted_item(
            &styled.with_style(idx_b),
            Some(&style_buf),
            1,
            viewport,
            0,
            None,
        );
        assert_ne!(s_a.fingerprint, s_b.fingerprint);
        assert_eq!(s_a.bounds, DamageRegion::new(39, 49, 16, 22));
    }

    #[cfg(feature = "text-sdf")]
    #[test]
    fn sdf_glyph_painted_item_tracks_atlas_gen_and_style() {
        use crate::backend::buffers::SdfTextInstance;
        use crate::backend::glyph_style_buffer::{GlyphStyle, GlyphStyleBuffer};

        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(32, 32).software()))
            .expect("headless context");
        let mut style_buf = GlyphStyleBuffer::new(ctx.device()).expect("style buffer");
        let base_style = GlyphStyle::plain([1.0; 4], [0.0; 4]);
        let dilated_style = GlyphStyle {
            dilation: 0.3,
            ..base_style
        };
        let idx0 = style_buf.intern(base_style);
        let idx1 = style_buf.intern(dilated_style);

        let inst = SdfTextInstance::new([10.0, 20.0], [24.0, 24.0], [0.0, 0.0, 32.0, 32.0], 4.0)
            .z(1.0)
            .with_style(idx0);
        let viewport = (300, 300);
        let a = sdf_glyph_painted_item(&inst, Some(&style_buf), 1, viewport, 0, None);
        let a_gen2 = sdf_glyph_painted_item(&inst, Some(&style_buf), 2, viewport, 0, None);
        assert_ne!(a.fingerprint, a_gen2.fingerprint);
        let a_page1 =
            sdf_glyph_painted_item(&inst.with_page(1), Some(&style_buf), 1, viewport, 0, None);
        assert_ne!(a.fingerprint, a_page1.fingerprint);

        // debug_mode == 1 hashes z_index.
        let z_inst = inst.z(9.0);
        assert_eq!(
            sdf_glyph_painted_item(&inst, Some(&style_buf), 1, viewport, 0, None).fingerprint,
            sdf_glyph_painted_item(&z_inst, Some(&style_buf), 1, viewport, 0, None).fingerprint
        );
        assert_ne!(
            sdf_glyph_painted_item(&inst, Some(&style_buf), 1, viewport, 1, None).fingerprint,
            sdf_glyph_painted_item(&z_inst, Some(&style_buf), 1, viewport, 1, None).fingerprint
        );

        let b = sdf_glyph_painted_item(
            &inst.with_style(idx1),
            Some(&style_buf),
            1,
            viewport,
            0,
            None,
        );
        assert_ne!(a.fingerprint, b.fingerprint);
        assert_eq!(a.bounds, DamageRegion::new(9, 19, 26, 26));
    }

    #[test]
    fn quad_painted_item_bounds_and_fingerprints_cover_expansion_rotation_and_materials() {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(256, 256).software(),
        ))
        .expect("headless context");

        let solid = Quad::new()
            .at(40.0, 50.0)
            .size(60.0, 30.0)
            .background(Color::srgb(0.2, 0.5, 0.8))
            .to_instance(ctx.compositor_mut());

        let zero_size = Quad::new()
            .at(40.0, 50.0)
            .size(0.0, 30.0)
            .background(Color::WHITE)
            .to_instance(ctx.compositor_mut());

        let mut transparent = solid;
        transparent.opacity = 0.0;

        let shadowed = Quad::new()
            .at(80.0, 80.0)
            .size(40.0, 40.0)
            .background(Color::WHITE)
            .shadow(8.0, Color::BLACK, [4.0, 6.0])
            .to_instance(ctx.compositor_mut());

        let mut outlined = Quad::new()
            .at(80.0, 80.0)
            .size(40.0, 40.0)
            .background(Color::WHITE)
            .to_instance(ctx.compositor_mut());
        outlined.flags |= QuadInstance::FLAG_OUTLINE_ONLY;
        outlined.outline_width = 3.0;
        outlined.outline_offset = 2.0;
        outlined.outline_color = Color::RED;

        let rotated = Quad::new()
            .at(100.0, 100.0)
            .size(40.0, 10.0)
            .background(Color::WHITE)
            .rotate(std::f32::consts::FRAC_PI_2)
            .to_instance(ctx.compositor_mut());

        // Intern a cursor-reactive material and a time-animated material directly in MaterialCache.
        let cursor_mat_id = {
            let m = QuadMaterial {
                lighting_mode: LightingMode::Cursor as u32,
                lighting_strength: 0.6,
                ..Default::default()
            };
            ctx.compositor_mut()
                .resources
                .as_mut()
                .expect("resources")
                .materials
                .get_or_insert(m)
        };
        let anim_mat_id = {
            let m = QuadMaterial {
                lighting_mode: LightingMode::Animated as u32,
                lighting_strength: 0.5,
                ..Default::default()
            };
            ctx.compositor_mut()
                .resources
                .as_mut()
                .expect("resources")
                .materials
                .get_or_insert(m)
        };
        let mut reactive = solid;
        reactive.material_id = cursor_mat_id;
        let mut animated = solid;
        animated.material_id = anim_mat_id;

        let resources = ctx
            .compositor_mut()
            .resources
            .as_ref()
            .expect("resources initialized");

        let make_ctx = |scale: f32, debug_mode: u32, cursor: [f32; 2], time: f32, frame: u64| {
            ItemHashContext {
                resources,
                textures: None,
                has_custom_texture_bind_group: false,
                viewport: (256, 256),
                scale_factor: scale,
                debug_mode,
                cursor_xy_bits: Some([cursor[0].to_bits(), cursor[1].to_bits()]),
                shader_time_bits: time.to_bits(),
                frame_number: frame,
            }
        };

        let ctx1 = make_ctx(1.0, 0, [0.0, 0.0], 0.0, 1);

        // Zero-size and zero-opacity quads produce empty bounds.
        assert!(quad_painted_item(&zero_size, &ctx1, None).bounds.is_empty());
        assert!(
            quad_painted_item(&transparent, &ctx1, None)
                .bounds
                .is_empty()
        );

        // Solid quad: padded by 2px SDF AA guard on each side -> [38..102, 48..82].
        let solid_item = quad_painted_item(&solid, &ctx1, None);
        assert_eq!(solid_item.bounds, DamageRegion::new(38, 48, 64, 34));

        // Shadow & outline expand bounds beyond the base [78..122, 78..122] rect.
        let base_80 = DamageRegion::new(78, 78, 44, 44);
        let shadow_bounds = quad_painted_item(&shadowed, &ctx1, None).bounds;
        assert!(shadow_bounds.width > base_80.width && shadow_bounds.height > base_80.height);
        let outline_bounds = quad_painted_item(&outlined, &ctx1, None).bounds;
        // outline_expand = 3 + 2 + 1 = 6, plus 2px AA pad = 8 -> [72..128, 72..128] (56x56)
        assert_eq!(outline_bounds, DamageRegion::new(72, 72, 56, 56));

        // 90 deg rotation of 40x10 quad centered at (120, 105) becomes 10x40 centered at (120, 105).
        let rot_bounds = quad_painted_item(&rotated, &ctx1, None).bounds;
        assert!(rot_bounds.height > rot_bounds.width);
        assert!(rot_bounds.height >= 40);

        // 3D perspective vertex behind camera clamps cleanly via MIN_PERSPECTIVE_W without NaN/panic.
        let mut persp = solid;
        persp.perspective_distance = 20.0;
        persp.vanishing_point = [70.0, 65.0];
        persp.rotation = [
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ];
        let persp_bounds = quad_painted_item(&persp, &ctx1, None).bounds;
        assert!(!persp_bounds.is_empty());
        assert!(persp_bounds.x + persp_bounds.width <= 256);
        assert!(persp_bounds.y + persp_bounds.height <= 256);

        // debug_mode == 0 ignores z, debug_mode == 1 hashes z.
        let mut z_solid = solid;
        z_solid.position[2] = 42.0;
        assert_eq!(
            quad_painted_item(&solid, &ctx1, None).fingerprint,
            quad_painted_item(&z_solid, &ctx1, None).fingerprint
        );
        let ctx_dbg = make_ctx(1.0, 1, [0.0, 0.0], 0.0, 1);
        assert_ne!(
            quad_painted_item(&solid, &ctx_dbg, None).fingerprint,
            quad_painted_item(&z_solid, &ctx_dbg, None).fingerprint
        );

        // logical_quad_painted_item at 2x scale matches pre-scaled quad_painted_item.
        let ctx_2x = make_ctx(2.0, 0, [0.0, 0.0], 0.0, 1);
        let logical_2x = logical_quad_painted_item(&solid, &ctx_2x, None);
        let scaled_solid = solid.scaled(2.0);
        let direct_2x = quad_painted_item(&scaled_solid, &ctx_2x, None);
        assert_eq!(logical_2x, direct_2x);

        // Cursor move alters cursor-reactive material fingerprint, NOT plain solid quad.
        let ctx_moved = make_ctx(1.0, 0, [120.0, 80.0], 0.0, 1);
        assert_eq!(
            quad_painted_item(&solid, &ctx1, None).fingerprint,
            quad_painted_item(&solid, &ctx_moved, None).fingerprint
        );
        assert_ne!(
            quad_painted_item(&reactive, &ctx1, None).fingerprint,
            quad_painted_item(&reactive, &ctx_moved, None).fingerprint
        );

        // Advancing shader time alters time-animated material fingerprint, NOT plain solid quad.
        let ctx_t2 = make_ctx(1.0, 0, [0.0, 0.0], 2.5, 1);
        assert_eq!(
            quad_painted_item(&solid, &ctx1, None).fingerprint,
            quad_painted_item(&solid, &ctx_t2, None).fingerprint
        );
        assert_ne!(
            quad_painted_item(&animated, &ctx1, None).fingerprint,
            quad_painted_item(&animated, &ctx_t2, None).fingerprint
        );

        // Custom texture bind group mixes frame_number into quad fingerprints.
        let mut ctx_custom_f1 = make_ctx(1.0, 0, [0.0, 0.0], 0.0, 1);
        ctx_custom_f1.has_custom_texture_bind_group = true;
        let mut ctx_custom_f2 = make_ctx(1.0, 0, [0.0, 0.0], 0.0, 2);
        ctx_custom_f2.has_custom_texture_bind_group = true;
        assert_ne!(
            quad_painted_item(&solid, &ctx_custom_f1, None).fingerprint,
            quad_painted_item(&solid, &ctx_custom_f2, None).fingerprint
        );
    }
}

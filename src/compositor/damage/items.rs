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
        && q.perspective_distance <= 0.0;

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
            let lz = -origin_z;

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
    hash_f32_slice(&mut h, &[q.color.r, q.color.g, q.color.b, q.color.a]);
    hash_f32_slice(&mut h, &q.radii);
    q.flags.hash(&mut h);
    q.texture_layer.hash(&mut h);
    q.exposure.to_bits().hash(&mut h);
    q.opacity.to_bits().hash(&mut h);
    hash_f32_slice(&mut h, &q.clip_rect);
    q.perspective_distance.to_bits().hash(&mut h);
    hash_f32_slice(&mut h, &q.vanishing_point);
    hash_f32_slice(
        &mut h,
        &[
            q.outline_color.r,
            q.outline_color.g,
            q.outline_color.b,
            q.outline_color.a,
            q.outline_width,
            q.outline_offset,
        ],
    );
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
                if mat.lighting_mode == 1 && mat.lighting_strength > 0.0 {
                    ctx.cursor_xy_bits.hash(&mut h);
                }
                let time_animated = (mat.lighting_mode == 2 && mat.lighting_strength > 0.0)
                    || (mat.surface_effect_intensity > 0.0
                        && mat.surface_effect != 0
                        && mat.surface_effect_speed != 0.0);
                if time_animated {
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
        inst.position,
        inst.size,
        inst.transform,
        inst.origin,
        inst.clip_rect,
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x10_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position);
    hash_f32_slice(&mut h, &inst.size);
    hash_f32_slice(&mut h, &inst.uv);
    hash_f32_slice(&mut h, &inst.color);
    hash_f32_slice(&mut h, &inst.transform);
    hash_f32_slice(&mut h, &[inst.origin[0], inst.origin[1]]);
    if debug_mode == 1 {
        inst.z_index[0].to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect);
    hash_f32_slice(&mut h, &inst.paper);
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
        inst.position,
        inst.size,
        inst.transform,
        inst.origin,
        inst.clip_rect,
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x11_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position);
    hash_f32_slice(&mut h, &inst.size);
    hash_f32_slice(&mut h, &inst.uv);
    hash_f32_slice(&mut h, &inst.transform);
    hash_f32_slice(&mut h, &[inst.origin[0], inst.origin[1]]);
    hash_f32_slice(&mut h, &inst.glyph_uv_bounds);
    if debug_mode == 1 {
        inst.z_index[0].to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect);
    inst.layer.hash(&mut h);
    if let Some(style) = glyph_styles.and_then(|gs| gs.get(inst.style)) {
        bytemuck::bytes_of(style).hash(&mut h);
    } else {
        inst.style.hash(&mut h);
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
        inst.position,
        inst.size,
        inst.transform,
        inst.origin,
        inst.clip_rect,
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x12_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position);
    hash_f32_slice(&mut h, &inst.size);
    hash_f32_slice(&mut h, &inst.uv);
    hash_f32_slice(&mut h, &inst.color);
    hash_f32_slice(&mut h, &inst.transform);
    hash_f32_slice(&mut h, &[inst.origin[0], inst.origin[1]]);
    if debug_mode == 1 {
        inst.z_index[0].to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect);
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
        inst.position,
        inst.size,
        inst.transform,
        inst.origin,
        inst.clip_rect,
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x14_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position);
    hash_f32_slice(&mut h, &inst.size);
    hash_f32_slice(&mut h, &inst.uv);
    inst.color[3].to_bits().hash(&mut h);
    hash_f32_slice(&mut h, &inst.transform);
    hash_f32_slice(&mut h, &[inst.origin[0], inst.origin[1]]);
    if debug_mode == 1 {
        inst.z_index[0].to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect);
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
        inst.position,
        inst.size,
        inst.transform,
        inst.origin,
        inst.clip_rect,
        viewport,
        extra_scissor,
    );
    let mut h = FastHasher::default();
    0x13_u8.hash(&mut h);
    hash_f32_slice(&mut h, &inst.position);
    hash_f32_slice(&mut h, &inst.size);
    hash_f32_slice(&mut h, &inst.uv);
    hash_f32_slice(&mut h, &inst.transform);
    hash_f32_slice(&mut h, &[inst.origin[0], inst.origin[1], inst.origin[2]]);
    hash_f32_slice(&mut h, &inst.glyph_uv_bounds);
    if debug_mode == 1 {
        inst.z_index[0].to_bits().hash(&mut h);
    }
    hash_f32_slice(&mut h, &inst.clip_rect);
    inst.layer.hash(&mut h);
    if let Some(style) = glyph_styles.and_then(|gs| gs.get(inst.style)) {
        bytemuck::bytes_of(style).hash(&mut h);
    } else {
        inst.style.hash(&mut h);
    }
    atlas_generation.hash(&mut h);
    extra_scissor.hash(&mut h);
    PaintedItem {
        fingerprint: h.finish(),
        bounds,
    }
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
            config.capture_scale,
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
            config.glass_fill_color.r,
            config.glass_fill_color.g,
            config.glass_fill_color.b,
            config.glass_fill_color.a,
            config.tint.r,
            config.tint.g,
            config.tint.b,
            config.tint.a,
            config.rim_width,
            config.rim_fill_color.r,
            config.rim_fill_color.g,
            config.rim_fill_color.b,
            config.rim_fill_color.a,
            config.rim_brightness,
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
        (
            1_u8,
            fb.r.to_bits(),
            fb.g.to_bits(),
            fb.b.to_bits(),
            fb.a.to_bits(),
        )
            .hash(&mut h);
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

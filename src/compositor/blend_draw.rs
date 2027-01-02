//! Blend-mode-aware SDF quad batching and backdrop-copy pass execution.
//!
//! Hardware-blendable modes (`Normal`, `Additive`, `Screen`, and `Multiply` on
//! opaque render targets) stay inside a single render pass and only switch
//! pipelines when consecutive instances change blend mode.
//!
//! Shader-composited W3C CSS blend modes (and `Multiply` over transparent or
//! partially-transparent targets where `(1 - α_b) · c_s` must be preserved)
//! snapshot the affected region of the current render target into a reusable
//! [`BlendBackdropScratch`] texture and draw via `sdf.wgsl::fs_main_blend`
//! with `BlendState::REPLACE`. Consecutive non-overlapping shader-blended
//! quads share one backdrop copy and one render pass; overlapping quads split
//! automatically so each element sees the exact pixels painted before it.

use crate::api::BlendMode;
use crate::backend::allocate::{self, OverDeviceLimit};
use crate::backend::buffers::{NO_CLIP, QuadInstance};
use crate::backend::materials::MaterialCache;
use crate::backend::pipelines::SdfFrameUniforms;
use crate::backend::render_targets::DepthStencilBuffer;
use crate::backend::textures::TextureManager;
use crate::compositor::error::CompositorError;
use crate::compositor::gpu_timestamps::{GpuTimestamps, with_timestamped_pass};
use crate::compositor::resources::{CompositorResources, InstanceBuffer};
use crate::compositor::texture_batching;

/// Matches `MIN_PERSPECTIVE_W` in `sdf.wgsl`.
const MIN_PERSPECTIVE_W: f32 = 0.05;

/// Which per-frame instance buffer on [`CompositorResources`] holds the quads
/// being drawn. Passing the slot rather than `&InstanceBuffer` lets
/// [`draw_blended_quad_ranges`] borrow `resources.blend_backdrop` mutably
/// alongside the instance buffer without aliasing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuadBufferSlot {
    Background,
    Rtt,
}

impl QuadBufferSlot {
    #[inline]
    fn buffer(self, resources: &CompositorResources) -> &InstanceBuffer {
        match self {
            Self::Background => &resources.background_buffer,
            Self::Rtt => &resources.rtt_buffer,
        }
    }
}

/// Optional stencil attachment and reference depth for stencil-clipped SDF draws.
#[derive(Clone, Copy)]
pub(crate) enum BlendStencilTarget<'a> {
    /// Use `resources.clip_stencil_buffer` (window-sized main scene stencil)
    /// testing `stencil == reference`.
    ClipBuffer { reference: u32 },
    /// Use a caller-owned transient stencil buffer (scroll/filter/mask RTTs)
    /// testing `stencil == reference`.
    Override {
        buffer: &'a DepthStencilBuffer,
        reference: u32,
    },
}

/// Reusable backdrop-snapshot texture for shader-composited CSS blend modes.
///
/// Lazily allocated on the first frame that draws a shader-blended quad,
/// grows to cover the largest target that requests it, and is released after
/// [`IDLE_AUX_TARGET_FRAMES`](crate::compositor::compositor::IDLE_AUX_TARGET_FRAMES)
/// unused frames or on compositor resize.
pub(crate) struct BlendBackdropScratch {
    texture: Option<BlendBackdropTexture>,
    used_this_frame: bool,
    idle_frames: u64,
}

pub(crate) struct BlendBackdropTexture {
    pub(crate) texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: wgpu::TextureFormat,
}

impl BlendBackdropScratch {
    pub(crate) const fn new() -> Self {
        Self {
            texture: None,
            used_this_frame: false,
            idle_frames: 0,
        }
    }

    /// Ensures a reusable snapshot texture exists with `format` and dimensions
    /// at least `(width, height)`.
    pub(crate) fn ensure(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Result<&BlendBackdropTexture, OverDeviceLimit> {
        self.used_this_frame = true;
        self.idle_frames = 0;

        let reuse = self
            .texture
            .as_ref()
            .is_some_and(|t| t.format == format && t.width >= width && t.height >= height);
        if reuse && let Some(ref existing) = self.texture {
            return Ok(existing);
        }

        let (alloc_w, alloc_h) = match self.texture.as_ref() {
            Some(t) if t.format == format => (width.max(t.width), height.max(t.height)),
            _ => (width, height),
        };
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("CSS Blend Backdrop Snapshot"),
                size: wgpu::Extent3d {
                    width: alloc_w,
                    height: alloc_h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
        )?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(self.texture.insert(BlendBackdropTexture {
            texture,
            view,
            width: alloc_w,
            height: alloc_h,
            format,
        }))
    }

    /// Releases the snapshot texture after `max_idle_frames` consecutive frames
    /// without a shader-blended draw.
    pub(crate) fn tick_idle(&mut self, max_idle_frames: u64) {
        if !std::mem::take(&mut self.used_this_frame) {
            if self.texture.is_some() {
                self.idle_frames += 1;
                if self.idle_frames > max_idle_frames {
                    self.texture = None;
                    self.idle_frames = 0;
                }
            } else {
                self.idle_frames = 0;
            }
        }
    }

    /// Drops the snapshot texture immediately (called on compositor resize).
    pub(crate) fn clear(&mut self) {
        self.texture = None;
        self.used_this_frame = false;
        self.idle_frames = 0;
    }
}

/// A contiguous sub-run of instances that share one fixed-function hardware
/// blend pipeline inside a single render pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HardwareBlendRun {
    pub(crate) mode: BlendMode,
    pub(crate) start: u32,
    pub(crate) count: u32,
}

/// Execution segment in exact painter's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QuadBlendSegment {
    /// One render pass executing hardware-blendable runs in order.
    Hardware { runs: Vec<HardwareBlendRun> },
    /// One backdrop snapshot copy of `copy_bounds` (`[x, y, w, h]` in physical
    /// target pixels) followed by one `fs_main_blend` render pass drawing
    /// pairwise-disjoint shader-blended quads.
    ShaderBlend {
        ranges: Vec<(u32, u32)>,
        copy_bounds: [u32; 4],
    },
}

/// Returns `true` if any quad in `ranges` uses a non-`Normal` [`BlendMode`].
#[inline]
pub(crate) fn any_non_normal_blend(instances: &[QuadInstance], ranges: &[(u32, u32)]) -> bool {
    for &(start, count) in ranges {
        let s = start as usize;
        let e = s.saturating_add(count as usize).min(instances.len());
        for inst in &instances[s..e] {
            if inst.get_blend_mode() != BlendMode::Normal {
                return true;
            }
        }
    }
    false
}

/// Whether `mode` must execute on the shader backdrop-copy path for a target
/// with opacity guarantee `target_opaque`.
#[inline]
pub(crate) const fn uses_shader_blend(mode: BlendMode, target_opaque: bool) -> bool {
    match mode {
        BlendMode::Normal | BlendMode::Additive | BlendMode::Screen => false,
        BlendMode::Multiply => !target_opaque,
        _ => true,
    }
}

/// Half-open pixel rectangle `[x0, y0, x1, y1]` inside the render target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PixelBox {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl PixelBox {
    #[inline]
    fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    #[inline]
    fn intersects(self, other: Self) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }

    #[inline]
    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    #[inline]
    fn to_xywh(self) -> [u32; 4] {
        [
            self.x0,
            self.y0,
            self.x1.saturating_sub(self.x0),
            self.y1.saturating_sub(self.y0),
        ]
    }
}

/// Conservative physical pixel bounds of `quad` in target-local coordinates
/// (after subtracting `viewport_offset` and intersecting with `clip_rect`,
/// `scissor`, and `[0..target_w] × [0..target_h]`).
fn quad_target_aabb(
    quad: &QuadInstance,
    shadow_reach: &impl Fn(u32) -> f32,
    scale: f32,
    viewport_offset: [f32; 2],
    target_size: (u32, u32),
    scissor: Option<(u32, u32, u32, u32)>,
    instances_are_physical: bool,
) -> PixelBox {
    let empty = PixelBox {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    };
    let (tw, th) = target_size;
    if tw == 0 || th == 0 || quad.size[0] <= 0.0 || quad.size[1] <= 0.0 || quad.opacity <= 0.0 {
        return empty;
    }

    let q = if instances_are_physical || (scale - 1.0).abs() < 1e-4 {
        *quad
    } else {
        quad.scaled(scale)
    };

    let shadow_expand = shadow_reach(q.material_id) * scale;
    let outline_expand = if q.is_outline_only() {
        q.outline_offset + q.outline_width + 1.0
    } else {
        0.0
    };
    let expand = shadow_expand.max(outline_expand);
    let expanded_pos = [q.position[0] - expand, q.position[1] - expand];
    let expanded_size = [q.size[0] + expand * 2.0, q.size[1] + expand * 2.0];

    let is_identity = q.rotation == [0.0, 0.0, 0.0, 1.0]
        && q.scale == [1.0, 1.0, 1.0]
        && q.perspective_distance <= 0.0;

    let (mut fx0, mut fy0, mut fx1, mut fy1) = if is_identity {
        let pad = 2.0_f32;
        (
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
        (
            min_x - screen_pad,
            min_y - screen_pad,
            max_x + screen_pad,
            max_y + screen_pad,
        )
    };

    // Translate from world physical px into target-local physical px.
    fx0 -= viewport_offset[0];
    fy0 -= viewport_offset[1];
    fx1 -= viewport_offset[0];
    fy1 -= viewport_offset[1];

    // Intersect with per-instance physical clip_rect when active.
    if q.clip_rect != NO_CLIP {
        let cx0 = q.clip_rect[0] - viewport_offset[0];
        let cy0 = q.clip_rect[1] - viewport_offset[1];
        let cx1 = cx0 + q.clip_rect[2];
        let cy1 = cy0 + q.clip_rect[3];
        fx0 = fx0.max(cx0);
        fy0 = fy0.max(cy0);
        fx1 = fx1.min(cx1);
        fy1 = fy1.min(cy1);
    }

    if !fx0.is_finite() || !fy0.is_finite() || !fx1.is_finite() || !fy1.is_finite() {
        return PixelBox {
            x0: 0,
            y0: 0,
            x1: tw,
            y1: th,
        };
    }

    let mut x0 = fx0.floor().max(0.0).min(tw as f32) as u32;
    let mut y0 = fy0.floor().max(0.0).min(th as f32) as u32;
    let mut x1 = fx1.ceil().max(0.0).min(tw as f32) as u32;
    let mut y1 = fy1.ceil().max(0.0).min(th as f32) as u32;

    if let Some((sx, sy, sw, sh)) = scissor {
        x0 = x0.max(sx);
        y0 = y0.max(sy);
        x1 = x1.min(sx.saturating_add(sw));
        y1 = y1.min(sy.saturating_add(sh));
    }

    if x0 >= x1 || y0 >= y1 {
        empty
    } else {
        PixelBox { x0, y0, x1, y1 }
    }
}

#[inline]
fn quat_to_mat3(q: [f32; 4]) -> [[f32; 3]; 3] {
    let [x, y, z, w] = q;
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + w * z),
            2.0 * (x * z - w * y),
        ],
        [
            2.0 * (x * y - w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + w * x),
        ],
        [
            2.0 * (x * z + w * y),
            2.0 * (y * z - w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// Partitions `ranges` into painter-order [`QuadBlendSegment`]s.
///
/// Consecutive hardware-blendable quads stay in one `Hardware` segment (sub-run
/// by `BlendMode`). Consecutive shader-blended quads are grouped into one
/// `ShaderBlend` segment while pairwise disjoint, splitting whenever a quad's
/// conservative AABB overlaps any earlier quad in the open shader batch.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_blend_segments(
    instances: &[QuadInstance],
    ranges: &[(u32, u32)],
    target_opaque: bool,
    target_size: (u32, u32),
    scissor: Option<(u32, u32, u32, u32)>,
    materials: &MaterialCache,
    scale: f32,
    viewport_offset: [f32; 2],
    instances_are_physical: bool,
) -> Vec<QuadBlendSegment> {
    plan_blend_segments_with(
        instances,
        ranges,
        target_opaque,
        target_size,
        scissor,
        |mid| materials.outer_shadow_reach_logical(mid),
        scale,
        viewport_offset,
        instances_are_physical,
    )
}

#[allow(clippy::too_many_arguments)]
fn plan_blend_segments_with(
    instances: &[QuadInstance],
    ranges: &[(u32, u32)],
    target_opaque: bool,
    target_size: (u32, u32),
    scissor: Option<(u32, u32, u32, u32)>,
    shadow_reach: impl Fn(u32) -> f32,
    scale: f32,
    viewport_offset: [f32; 2],
    instances_are_physical: bool,
) -> Vec<QuadBlendSegment> {
    let mut segments: Vec<QuadBlendSegment> = Vec::new();
    let mut open_shader_boxes: Vec<PixelBox> = Vec::new();
    let mut open_shader_union: Option<PixelBox> = None;

    for &(range_start, range_count) in ranges {
        let s = range_start as usize;
        let e = s.saturating_add(range_count as usize).min(instances.len());
        for (offset, inst) in instances[s..e].iter().enumerate() {
            let idx = (s + offset) as u32;
            let mode = inst.get_blend_mode();
            if !uses_shader_blend(mode, target_opaque) {
                open_shader_boxes.clear();
                open_shader_union = None;
                match segments.last_mut() {
                    Some(QuadBlendSegment::Hardware { runs }) => match runs.last_mut() {
                        Some(last) if last.mode == mode && last.start + last.count == idx => {
                            last.count += 1;
                        }
                        _ => runs.push(HardwareBlendRun {
                            mode,
                            start: idx,
                            count: 1,
                        }),
                    },
                    _ => segments.push(QuadBlendSegment::Hardware {
                        runs: vec![HardwareBlendRun {
                            mode,
                            start: idx,
                            count: 1,
                        }],
                    }),
                }
            } else {
                let aabb = quad_target_aabb(
                    inst,
                    &shadow_reach,
                    scale,
                    viewport_offset,
                    target_size,
                    scissor,
                    instances_are_physical,
                );
                if aabb.is_empty() {
                    continue;
                }
                let overlaps_open = open_shader_union.is_some_and(|u| {
                    u.intersects(aabb) && open_shader_boxes.iter().any(|b| b.intersects(aabb))
                });
                if !overlaps_open
                    && let Some(QuadBlendSegment::ShaderBlend {
                        ranges: sb_ranges,
                        copy_bounds,
                    }) = segments.last_mut()
                {
                    match sb_ranges.last_mut() {
                        Some((r_start, r_count)) if *r_start + *r_count == idx => {
                            *r_count += 1;
                        }
                        _ => sb_ranges.push((idx, 1)),
                    }
                    let merged = open_shader_union.map_or(aabb, |u| u.union(aabb));
                    open_shader_union = Some(merged);
                    open_shader_boxes.push(aabb);
                    *copy_bounds = merged.to_xywh();
                } else {
                    open_shader_boxes.clear();
                    open_shader_boxes.push(aabb);
                    open_shader_union = Some(aabb);
                    segments.push(QuadBlendSegment::ShaderBlend {
                        ranges: vec![(idx, 1)],
                        copy_bounds: aabb.to_xywh(),
                    });
                }
            }
        }
    }

    segments
}

/// Parameters for [`draw_blended_quad_ranges`].
pub(crate) struct BlendDrawParams<'a> {
    pub(crate) target: &'a wgpu::TextureView,
    pub(crate) target_size: (u32, u32),
    pub(crate) target_opaque: bool,
    pub(crate) load_op: wgpu::LoadOp<wgpu::Color>,
    pub(crate) scissor: Option<(u32, u32, u32, u32)>,
    pub(crate) explicit_viewport: Option<[f32; 2]>,
    pub(crate) stencil: Option<BlendStencilTarget<'a>>,
    pub(crate) frame_uniforms: &'a SdfFrameUniforms,
    pub(crate) frame_bind_group: &'a wgpu::BindGroup,
    pub(crate) buffer_slot: QuadBufferSlot,
    pub(crate) instance_base: u32,
    pub(crate) instances: &'a [QuadInstance],
    pub(crate) ranges: &'a [(u32, u32)],
    pub(crate) scale: f32,
    pub(crate) instances_are_physical: bool,
    pub(crate) textures: Option<&'a TextureManager>,
    pub(crate) fallback_texture: Option<&'a wgpu::BindGroup>,
    pub(crate) pass_label: &'a str,
    pub(crate) profiler_label: &'a str,
    pub(crate) gpu_timestamps: Option<&'a GpuTimestamps>,
}

/// Draws `params.ranges` into `params.target`, preserving exact painter's
/// order across hardware blend modes (`Normal`, `Additive`, `Multiply`,
/// `Screen`) and shader-composited CSS blend modes.
///
/// Returns the total number of GPU draw calls issued.
pub(crate) fn draw_blended_quad_ranges(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    params: BlendDrawParams<'_>,
) -> Result<u32, CompositorError> {
    let total_instances: u32 = params.ranges.iter().map(|&(_, c)| c).sum();
    if total_instances == 0 {
        if let wgpu::LoadOp::Clear(color) = params.load_op {
            encode_clear_pass(encoder, params.target, color, params.pass_label);
        }
        return Ok(0);
    }

    // Fast path: every quad in `ranges` is `BlendMode::Normal`.
    if !any_non_normal_blend(params.instances, params.ranges) {
        let draws = draw_normal_fast_path(resources, encoder, &params)?;
        return Ok(draws);
    }

    let segments = plan_blend_segments(
        params.instances,
        params.ranges,
        params.target_opaque,
        params.target_size,
        params.scissor,
        &resources.materials,
        params.scale,
        params.frame_uniforms.viewport_offset,
        params.instances_are_physical,
    );

    if segments.is_empty() {
        if let wgpu::LoadOp::Clear(color) = params.load_op {
            encode_clear_pass(encoder, params.target, color, params.pass_label);
        }
        return Ok(0);
    }

    let mut pending_load = params.load_op;
    let mut total_draws = 0u32;

    for segment in &segments {
        match segment {
            QuadBlendSegment::Hardware { runs } => {
                let draws =
                    draw_hardware_segment(resources, device, encoder, &params, runs, pending_load)?;
                pending_load = wgpu::LoadOp::Load;
                total_draws += draws;
            }
            QuadBlendSegment::ShaderBlend {
                ranges,
                copy_bounds,
            } => {
                if let wgpu::LoadOp::Clear(color) = pending_load {
                    encode_clear_pass(encoder, params.target, color, params.pass_label);
                    pending_load = wgpu::LoadOp::Load;
                }
                let draws = draw_shader_blend_segment(
                    resources,
                    device,
                    encoder,
                    &params,
                    ranges,
                    *copy_bounds,
                )?;
                total_draws += draws;
            }
        }
    }

    Ok(total_draws)
}

fn encode_clear_pass(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    color: wgpu::Color,
    label: &str,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn resolve_stencil<'a>(
    resources: &'a CompositorResources,
    stencil: Option<&'a BlendStencilTarget<'a>>,
) -> Result<
    Option<(
        &'a DepthStencilBuffer,
        &'a crate::backend::pipelines::SdfStencilPipeline,
        u32,
    )>,
    CompositorError,
> {
    let Some(target) = stencil else {
        return Ok(None);
    };
    let stencil_test = resources.sdf_stencil_test.as_ref().ok_or_else(|| {
        CompositorError::RenderFailed("stencil test pipeline not initialized".into())
    })?;
    let (ds, reference) = match *target {
        BlendStencilTarget::ClipBuffer { reference } => {
            let buf = resources.clip_stencil_buffer.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("clip stencil buffer not initialized".into())
            })?;
            (buf, reference)
        }
        BlendStencilTarget::Override { buffer, reference } => (buffer, reference),
    };
    Ok(Some((ds, stencil_test, reference)))
}

fn draw_normal_fast_path(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    params: &BlendDrawParams<'_>,
) -> Result<u32, CompositorError> {
    let stencil = resolve_stencil(resources, params.stencil.as_ref())?;
    let instance_buffer = params.buffer_slot.buffer(resources);

    let draws = with_timestamped_pass(
        params.gpu_timestamps,
        params.profiler_label,
        encoder,
        |encoder, timestamp_writes| {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(params.pass_label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: params.target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: params.load_op,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: stencil.map(|(ds, _, _)| ds.as_stencil_attachment(false)),
                timestamp_writes,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some((cx, cy, cw, ch)) = params.scissor {
                render_pass.set_scissor_rect(cx, cy, cw, ch);
            }
            if let Some([vw, vh]) = params.explicit_viewport {
                render_pass.set_viewport(0.0, 0.0, vw, vh, 0.0, 1.0);
            }
            if let Some((_, stencil_pipe, reference)) = stencil {
                render_pass.set_pipeline(stencil_pipe.pipeline());
                render_pass.set_stencil_reference(reference);
            } else {
                render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
            }
            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            render_pass.set_bind_group(2, params.frame_bind_group, &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

            let mut draws = 0u32;
            for &(start, count) in params.ranges {
                draws += texture_batching::draw_appended_textured_instances(
                    &mut render_pass,
                    instance_buffer,
                    params.instances,
                    params.instance_base,
                    start,
                    count,
                    &resources.materials,
                    params.textures,
                    params.fallback_texture,
                    resources.sdf_pipeline.dummy_texture_bind_group(),
                );
            }
            draws
        },
    );

    Ok(draws)
}

fn draw_hardware_segment(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    params: &BlendDrawParams<'_>,
    runs: &[HardwareBlendRun],
    load_op: wgpu::LoadOp<wgpu::Color>,
) -> Result<u32, CompositorError> {
    let stencil = resolve_stencil(resources, params.stencil.as_ref())?;
    let instance_buffer = params.buffer_slot.buffer(resources);

    let draws = with_timestamped_pass(
        params.gpu_timestamps,
        params.profiler_label,
        encoder,
        |encoder, timestamp_writes| {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(params.pass_label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: params.target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: load_op,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: stencil.map(|(ds, _, _)| ds.as_stencil_attachment(false)),
                timestamp_writes,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some((cx, cy, cw, ch)) = params.scissor {
                render_pass.set_scissor_rect(cx, cy, cw, ch);
            }
            if let Some([vw, vh]) = params.explicit_viewport {
                render_pass.set_viewport(0.0, 0.0, vw, vh, 0.0, 1.0);
            }
            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            render_pass.set_bind_group(2, params.frame_bind_group, &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

            let mut current_mode: Option<BlendMode> = None;
            let mut draws = 0u32;
            for run in runs {
                if current_mode != Some(run.mode) {
                    if let Some((_, stencil_pipe, reference)) = stencil {
                        render_pass
                            .set_pipeline(stencil_pipe.hardware_blend_pipeline(device, run.mode));
                        render_pass.set_stencil_reference(reference);
                    } else {
                        render_pass.set_pipeline(
                            resources
                                .sdf_pipeline
                                .hardware_blend_pipeline(device, run.mode),
                        );
                    }
                    current_mode = Some(run.mode);
                }
                draws += texture_batching::draw_appended_textured_instances(
                    &mut render_pass,
                    instance_buffer,
                    params.instances,
                    params.instance_base,
                    run.start,
                    run.count,
                    &resources.materials,
                    params.textures,
                    params.fallback_texture,
                    resources.sdf_pipeline.dummy_texture_bind_group(),
                );
            }
            draws
        },
    );

    Ok(draws)
}

fn draw_shader_blend_segment(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    params: &BlendDrawParams<'_>,
    ranges: &[(u32, u32)],
    copy_bounds: [u32; 4],
) -> Result<u32, CompositorError> {
    let [bx, by, bw, bh] = copy_bounds;
    if bw == 0 || bh == 0 {
        return Ok(0);
    }

    let target_tex = params.target.texture();
    let target_format = target_tex.format();
    let (target_w, target_h) = (target_tex.width(), target_tex.height());
    let usage = target_tex.usage();

    let can_dma_copy = usage.contains(wgpu::TextureUsages::COPY_SRC)
        && target_tex.mip_level_count() == 1
        && target_tex.depth_or_array_layers() == 1
        && target_tex.sample_count() == 1;
    let can_blit_copy = !can_dma_copy && usage.contains(wgpu::TextureUsages::TEXTURE_BINDING);

    if !can_dma_copy && !can_blit_copy {
        // Unreadable external target (neither COPY_SRC nor TEXTURE_BINDING):
        // degrade safely to Normal blending rather than failing the frame.
        return draw_normal_fast_path(
            resources,
            encoder,
            &BlendDrawParams {
                load_op: wgpu::LoadOp::Load,
                ranges,
                ..*params
            },
        );
    }

    let backdrop = resources
        .blend_backdrop
        .ensure(device, target_w, target_h, target_format)
        .map_err(|e| CompositorError::RenderFailed(format!("blend backdrop snapshot: {e}")))?;

    if can_dma_copy {
        let clamped_w = bw.min(target_w.saturating_sub(bx));
        let clamped_h = bh.min(target_h.saturating_sub(by));
        if clamped_w == 0 || clamped_h == 0 {
            return Ok(0);
        }
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: target_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: bx, y: by, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &backdrop.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: bx, y: by, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: clamped_w,
                height: clamped_h,
                depth_or_array_layers: 1,
            },
        );
    } else {
        let copy_params = crate::backend::pipelines::BlitCopyParams {
            source: params.target,
            target: &backdrop.view,
            viewport_width: backdrop.width,
            viewport_height: backdrop.height,
            tint: [1.0, 1.0, 1.0, 1.0],
            clear: false,
            scissor_rect: None,
            source_rect: None,
            corner_radii: [0.0; 4],
            sdf_clip_rect: None,
            dest_rect: Some([0.0, 0.0, target_w as f32, target_h as f32]),
        };
        resources.blit_pipeline.encode_copy_opaque_isolated(
            encoder,
            resources.sdf_pipeline.queue(),
            device,
            &copy_params,
        );
    }

    let blend_frame_bind_group = resources.sdf_pipeline.create_frame_bind_group(
        device,
        params.frame_uniforms,
        Some(&backdrop.view),
    );

    let stencil = resolve_stencil(resources, params.stencil.as_ref())?;
    let instance_buffer = params.buffer_slot.buffer(resources);

    let draws = with_timestamped_pass(
        params.gpu_timestamps,
        "css_blend_pass",
        encoder,
        |encoder, timestamp_writes| {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Lumina CSS Blend Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: params.target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: stencil.map(|(ds, _, _)| ds.as_stencil_attachment(false)),
                timestamp_writes,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some((cx, cy, cw, ch)) = params.scissor {
                render_pass.set_scissor_rect(cx, cy, cw, ch);
            }
            if let Some([vw, vh]) = params.explicit_viewport {
                render_pass.set_viewport(0.0, 0.0, vw, vh, 0.0, 1.0);
            }
            if let Some((_, stencil_pipe, reference)) = stencil {
                render_pass.set_pipeline(stencil_pipe.shader_blend_pipeline(device));
                render_pass.set_stencil_reference(reference);
            } else {
                render_pass.set_pipeline(resources.sdf_pipeline.shader_blend_pipeline(device));
            }
            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            render_pass.set_bind_group(2, &blend_frame_bind_group, &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

            let mut draws = 0u32;
            for &(start, count) in ranges {
                draws += texture_batching::draw_appended_textured_instances(
                    &mut render_pass,
                    instance_buffer,
                    params.instances,
                    params.instance_base,
                    start,
                    count,
                    &resources.materials,
                    params.textures,
                    params.fallback_texture,
                    resources.sdf_pipeline.dummy_texture_bind_group(),
                );
            }
            draws
        },
    );

    Ok(draws)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad_at(x: f32, y: f32, w: f32, h: f32, mode: BlendMode) -> QuadInstance {
        QuadInstance::new().at(x, y).size(w, h).blend_mode(mode)
    }

    #[test]
    fn uses_shader_blend_routes_multiply_by_target_opacity() {
        assert!(!uses_shader_blend(BlendMode::Normal, true));
        assert!(!uses_shader_blend(BlendMode::Normal, false));
        assert!(!uses_shader_blend(BlendMode::Additive, true));
        assert!(!uses_shader_blend(BlendMode::Additive, false));
        assert!(!uses_shader_blend(BlendMode::Screen, true));
        assert!(!uses_shader_blend(BlendMode::Screen, false));

        // Multiply uses hardware on opaque targets, shader on transparent targets.
        assert!(!uses_shader_blend(BlendMode::Multiply, true));
        assert!(uses_shader_blend(BlendMode::Multiply, false));

        // All 13 CSS non-hardware modes always use shader blend.
        for &mode in BlendMode::ALL {
            if mode.requires_backdrop_read() {
                assert!(uses_shader_blend(mode, true), "{mode:?} opaque");
                assert!(uses_shader_blend(mode, false), "{mode:?} transparent");
            }
        }
    }

    #[test]
    fn plan_batches_disjoint_shader_blends_and_splits_overlapping() {
        let quads = vec![
            quad_at(0.0, 0.0, 200.0, 200.0, BlendMode::Normal),
            // Two disjoint Difference quads -> single ShaderBlend segment
            quad_at(10.0, 10.0, 40.0, 40.0, BlendMode::Difference),
            quad_at(100.0, 10.0, 40.0, 40.0, BlendMode::Overlay),
            // Overlaps the second quad -> splits into a second ShaderBlend segment
            quad_at(120.0, 20.0, 40.0, 40.0, BlendMode::HardLight),
            // Hardware modes stay in one Hardware segment with sub-runs
            quad_at(0.0, 100.0, 50.0, 50.0, BlendMode::Additive),
            quad_at(60.0, 100.0, 50.0, 50.0, BlendMode::Screen),
        ];

        let segments = plan_blend_segments_with(
            &quads,
            &[(0, quads.len() as u32)],
            true,
            (256, 256),
            None,
            |_| 0.0,
            1.0,
            [0.0, 0.0],
            true,
        );

        assert_eq!(segments.len(), 4);
        assert!(matches!(
            &segments[0],
            QuadBlendSegment::Hardware { runs }
                if runs == &[HardwareBlendRun { mode: BlendMode::Normal, start: 0, count: 1 }]
        ));
        assert!(matches!(
            &segments[1],
            QuadBlendSegment::ShaderBlend { ranges, .. } if ranges == &[(1, 2)]
        ));
        assert!(matches!(
            &segments[2],
            QuadBlendSegment::ShaderBlend { ranges, .. } if ranges == &[(3, 1)]
        ));
        assert!(matches!(
            &segments[3],
            QuadBlendSegment::Hardware { runs }
                if runs == &[
                    HardwareBlendRun { mode: BlendMode::Additive, start: 4, count: 1 },
                    HardwareBlendRun { mode: BlendMode::Screen, start: 5, count: 1 },
                ]
        ));
    }

    #[test]
    fn multiply_stays_hardware_on_opaque_target_and_switches_to_shader_on_transparent() {
        let quads = vec![
            quad_at(0.0, 0.0, 100.0, 100.0, BlendMode::Normal),
            quad_at(10.0, 10.0, 50.0, 50.0, BlendMode::Multiply),
        ];

        let opaque_segs = plan_blend_segments_with(
            &quads,
            &[(0, 2)],
            true,
            (128, 128),
            None,
            |_| 0.0,
            1.0,
            [0.0, 0.0],
            true,
        );
        assert_eq!(opaque_segs.len(), 1);
        assert!(matches!(&opaque_segs[0], QuadBlendSegment::Hardware { runs } if runs.len() == 2));

        let transparent_segs = plan_blend_segments_with(
            &quads,
            &[(0, 2)],
            false,
            (128, 128),
            None,
            |_| 0.0,
            1.0,
            [0.0, 0.0],
            true,
        );
        assert_eq!(transparent_segs.len(), 2);
        assert!(matches!(
            &transparent_segs[0],
            QuadBlendSegment::Hardware { .. }
        ));
        assert!(matches!(
            &transparent_segs[1],
            QuadBlendSegment::ShaderBlend { ranges, .. } if ranges == &[(1, 1)]
        ));
    }
}

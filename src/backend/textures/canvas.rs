//! Layout-managed [`GpuCanvas`](crate::api::GpuCanvas) backing textures.
//!
//! Each live [`GpuCanvasId`] owns one single-sampled 2D texture created through
//! [`allocate::texture`](super::super::allocate::texture) with
//! `RENDER_ATTACHMENT | TEXTURE_BINDING`, bound in `TextureManager`'s shared
//! `bind_groups` table so quads sample it like any other image.
//!
//! Preparation (`prepare_canvas`, during `resolve_images`) allocates or resizes
//! the texture to match the view's laid-out physical box and queues a pending
//! paint entry deduplicated by [`GpuCanvasId`]. Painting
//! (`paint_pending_canvases`, at the top of `FrameScene::draw`) invokes each
//! queued painter once into the frame's command encoder and sweeps canvases
//! that were not seen during the resolve pass.

use crate::api::{CanvasContext, GpuCanvas, GpuCanvasId, TextureId};
use crate::backend::allocate;
use crate::layout::GpuCanvasRequest;

use super::TextureManager;

/// Backing GPU texture and binding for one [`GpuCanvas`].
pub(super) struct ManagedCanvas {
    pub(super) texture_id: TextureId,
    /// Owns the GPU allocation backing `view`.
    #[allow(dead_code)]
    pub(super) texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: wgpu::TextureFormat,
    pub(super) last_used: u64,
}

/// A canvas prepared during `resolve_images` and waiting to record its GPU
/// commands into the upcoming frame's encoder.
pub(super) struct PendingCanvasPaint {
    pub(super) canvas: GpuCanvas,
    pub(super) logical_size: [f32; 2],
    pub(super) scale_factor: f32,
    pub(super) resized: bool,
}

impl TextureManager {
    /// Ensures a backing texture exists for `request.canvas` at its laid-out
    /// physical size (fitted to the device's `max_texture_dimension_2d`) and
    /// queues the canvas to paint before the next frame composites.
    ///
    /// Reuses the existing texture and [`TextureId`] when `(width, height, format)`
    /// are unchanged; recreates the texture under the same [`TextureId`] when
    /// any of them changes. Multiple calls for the same [`GpuCanvasId`] before
    /// the frame paints deduplicate into one paint invocation while preserving
    /// `resized = true`.
    pub(crate) fn prepare_canvas(
        &mut self,
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        request: &GpuCanvasRequest,
    ) -> Option<TextureId> {
        let max_side = allocate::max_texture_side(device);
        let fit = allocate::fit_frame(request.width, request.height, max_side);
        if fit.width < request.width || fit.height < request.height {
            self.shrunk_images += 1;
        }
        let width = fit.width.max(1);
        let height = fit.height.max(1);
        let format = request.canvas.format().to_wgpu();
        let canvas_id = request.canvas.id();
        let pass = self.canvas_pass;

        let (texture_id, resized) = match self.canvases.get_mut(&canvas_id) {
            Some(existing)
                if existing.width == width
                    && existing.height == height
                    && existing.format == format =>
            {
                existing.last_used = pass;
                (existing.texture_id, false)
            }
            Some(existing) => {
                let (texture, view, bind_group) = match create_canvas_target(
                    device,
                    bind_group_layout,
                    &self.sampler,
                    width,
                    height,
                    format,
                ) {
                    Ok(target) => target,
                    Err(err) => {
                        tracing::warn!(
                            canvas = canvas_id.raw(),
                            "GPU canvas resize allocation failed: {err}"
                        );
                        self.failed_images += 1;
                        return None;
                    }
                };
                let texture_id = existing.texture_id;
                existing.texture = texture;
                existing.view = view;
                existing.width = width;
                existing.height = height;
                existing.format = format;
                existing.last_used = pass;
                self.bind_groups.insert(texture_id.0, bind_group);
                (texture_id, true)
            }
            None => {
                let (texture, view, bind_group) = match create_canvas_target(
                    device,
                    bind_group_layout,
                    &self.sampler,
                    width,
                    height,
                    format,
                ) {
                    Ok(target) => target,
                    Err(err) => {
                        tracing::warn!(
                            canvas = canvas_id.raw(),
                            "GPU canvas allocation failed: {err}"
                        );
                        self.failed_images += 1;
                        return None;
                    }
                };
                let raw_id = self.next_id;
                self.next_id += 1;
                let texture_id = TextureId(raw_id);
                self.bind_groups.insert(raw_id, bind_group);
                self.canvas_by_texture.insert(raw_id, canvas_id);
                self.canvases.insert(
                    canvas_id,
                    ManagedCanvas {
                        texture_id,
                        texture,
                        view,
                        width,
                        height,
                        format,
                        last_used: pass,
                    },
                );
                (texture_id, true)
            }
        };

        let effective_scale = request.scale_factor * fit.factor;
        if let Some(pending) = self.pending_canvases.get_mut(&canvas_id) {
            pending.canvas = request.canvas.clone();
            pending.logical_size = request.logical_size;
            pending.scale_factor = effective_scale;
            pending.resized |= resized;
        } else {
            self.pending_canvas_order.push(canvas_id);
            self.pending_canvases.insert(
                canvas_id,
                PendingCanvasPaint {
                    canvas: request.canvas.clone(),
                    logical_size: request.logical_size,
                    scale_factor: effective_scale,
                    resized,
                },
            );
        }

        Some(texture_id)
    }

    /// Marks that a resolve pass inspected the active view tree(s) so the next
    /// [`paint_pending_canvases`](Self::paint_pending_canvases) call sweeps
    /// canvases that are no longer mounted.
    pub(crate) fn mark_canvas_resolve_ran(&mut self) {
        self.canvas_resolve_ran = true;
    }

    /// Records every pending [`GpuCanvas`] paint pass into `encoder` and sweeps
    /// backing textures for canvases absent from the last resolve pass.
    pub(crate) fn paint_pending_canvases(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        time: f64,
    ) {
        let order = std::mem::take(&mut self.pending_canvas_order);
        let mut pending = std::mem::take(&mut self.pending_canvases);

        for canvas_id in order {
            let Some(item) = pending.remove(&canvas_id) else {
                continue;
            };
            let Some(managed) = self.canvases.get(&canvas_id) else {
                continue;
            };
            let mut cx = CanvasContext {
                device,
                queue,
                encoder,
                target: &managed.view,
                width: managed.width,
                height: managed.height,
                logical_size: item.logical_size,
                scale_factor: item.scale_factor,
                format: managed.format,
                resized: item.resized,
                time,
            };
            item.canvas.paint(&mut cx);
        }

        if self.canvas_resolve_ran {
            let current_pass = self.canvas_pass;
            let stale: Vec<(GpuCanvasId, TextureId)> = self
                .canvases
                .iter()
                .filter_map(|(&id, managed)| {
                    (managed.last_used < current_pass).then_some((id, managed.texture_id))
                })
                .collect();
            for (canvas_id, texture_id) in stale {
                self.canvases.remove(&canvas_id);
                self.canvas_by_texture.remove(&texture_id.0);
                self.bind_groups.remove(&texture_id.0);
            }
            self.canvas_resolve_ran = false;
            self.canvas_pass += 1;
        }
    }

    /// Whether `id` names a layout-managed [`GpuCanvas`] backing texture.
    pub(crate) fn is_canvas(&self, id: TextureId) -> bool {
        self.canvas_by_texture.contains_key(&id.0)
    }

    /// The `(width, height)` of a layout-managed [`GpuCanvas`] backing texture.
    pub(super) fn canvas_dimensions(&self, id: TextureId) -> Option<(u32, u32)> {
        let canvas_id = self.canvas_by_texture.get(&id.0)?;
        self.canvases.get(canvas_id).map(|c| (c.width, c.height))
    }

    /// The GPU [`wgpu::TextureView`] of a layout-managed [`GpuCanvas`] texture.
    pub(super) fn canvas_texture_view(&self, id: TextureId) -> Option<&wgpu::TextureView> {
        let canvas_id = self.canvas_by_texture.get(&id.0)?;
        self.canvases.get(canvas_id).map(|c| &c.view)
    }
}

fn create_canvas_target(
    device: &wgpu::Device,
    bind_group_layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> Result<(wgpu::Texture, wgpu::TextureView, wgpu::BindGroup), allocate::OverDeviceLimit> {
    let texture = allocate::texture(
        device,
        &wgpu::TextureDescriptor {
            label: Some("Lumina GPU Canvas"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
    )?;
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Lumina GPU Canvas Bind Group"),
        layout: bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    Ok((texture, view, bind_group))
}

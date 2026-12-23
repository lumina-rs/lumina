//! The post-layout image resolve pass shared by `Renderer` and
//! `HeadlessContext`.
//!
//! A view can carry an image as bytes (`View::raster_image`, `View::svg_image`)
//! instead of a renderer-minted texture. After layout, this pass turns every
//! such source in a tree into a texture — decoding or rasterizing on first
//! sight, hitting the texture manager's caches after — and writes the
//! textures into the views' styles so the ordinary image quad path renders
//! them. Both hosts run the same pass, so headless goldens see exactly what
//! the windowed renderer draws.

use super::textures::TextureManager;
use crate::layout::ViewTree;
use std::collections::HashMap;

/// Resolves every image source in `tree` to a texture and applies it.
///
/// `scale` is the DPI factor both source kinds size against: SVG sources
/// rasterize at it, raster sources pick their decode ladder step from the
/// physical size of their box. `layout` is the texture bind-group layout, or
/// `None` when the compositor has no pipeline yet, in which case the pass
/// only advances the caches' recency clock. Sources that fail to decode are
/// logged and skipped, and their views render without a texture — once,
/// not once per frame.
pub(crate) fn resolve_images(
    textures: &mut TextureManager,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: Option<&wgpu::BindGroupLayout>,
    tree: &mut ViewTree,
    scale: f32,
    auto_advance_animations: bool,
) {
    let reduce_motion = tree.motion_preference().prefers_reduced();
    if let Some(layout) = layout {
        let mut resolved = HashMap::new();
        // Pixels that landed while the last frame was in flight belong on the
        // GPU before this frame's views go looking for them.
        #[cfg(feature = "raster-images")]
        textures.apply_finished_decodes(device, queue, layout);

        textures.begin_cached_animated_pass();

        let requests = tree.collect_all_image_requests(scale);
        #[cfg(feature = "raster-images")]
        for request in requests.raster {
            if let Some(id) = textures.request_raster(
                device,
                queue,
                layout,
                &request.source.data,
                request.source.hash,
                (request.width, request.height),
                request.fit,
            ) {
                let id = textures.resolve_cached_animated_view(
                    device,
                    queue,
                    layout,
                    id,
                    request.playing,
                    request.loop_mode,
                );
                resolved.insert(request.view_id, (id, [0.0, 0.0, 1.0, 1.0]));
            }
        }
        #[cfg(feature = "raster-images")]
        let mut resolved_masks = HashMap::new();
        #[cfg(feature = "raster-images")]
        for request in requests.raster_masks {
            if let Some(id) = textures.request_raster(
                device,
                queue,
                layout,
                &request.source.data,
                request.source.hash,
                (request.width, request.height),
                request.fit,
            ) {
                let id = textures.resolve_cached_animated_view(
                    device,
                    queue,
                    layout,
                    id,
                    request.playing,
                    request.loop_mode,
                );
                resolved_masks.insert(request.view_id, id);
            }
        }
        #[cfg(feature = "svg")]
        for request in requests.svg {
            match textures.load_svg_cached_atlas(
                device,
                queue,
                layout,
                &request.source.data,
                request.source.hash,
                request.width,
                request.height,
            ) {
                Ok(entry) => {
                    resolved.insert(request.view_id, entry);
                }
                Err(e) => {
                    tracing::warn!(
                        view = ?request.view_id,
                        "SVG image rasterization failed, view renders without it: {e}"
                    );
                    textures.note_failed_image();
                }
            }
        }
        for request in requests.canvases {
            if let Some(id) = textures.prepare_canvas(device, layout, &request) {
                resolved.insert(request.view_id, (id, [0.0, 0.0, 1.0, 1.0]));
            }
        }
        textures.mark_canvas_resolve_ran();
        tree.apply_resolved_image_textures(&resolved);
        #[cfg(feature = "raster-images")]
        tree.apply_resolved_texture_masks(&resolved_masks);
        if auto_advance_animations {
            textures.tick_animated_textures(queue, reduce_motion);
        } else {
            textures.sync_reduced_motion_animated(queue, reduce_motion);
        }
    }
    textures.finish_image_resolve();
}

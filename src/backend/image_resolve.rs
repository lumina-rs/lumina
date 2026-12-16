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
    #[cfg_attr(
        not(any(feature = "svg", feature = "raster-images")),
        allow(unused_variables)
    )]
    queue: &wgpu::Queue,
    layout: Option<&wgpu::BindGroupLayout>,
    tree: &mut ViewTree,
    scale: f32,
) {
    if let Some(layout) = layout {
        let mut resolved = HashMap::new();
        // Pixels that landed while the last frame was in flight belong on the
        // GPU before this frame's views go looking for them.
        #[cfg(feature = "raster-images")]
        {
            textures.apply_finished_decodes(device, queue, layout);
            for request in tree.collect_raster_image_requests(scale) {
                if let Some(id) = textures.request_raster(
                    device,
                    queue,
                    layout,
                    &request.source.data,
                    request.source.hash,
                    (request.width, request.height),
                    request.fit,
                ) {
                    resolved.insert(request.view_id, id);
                }
            }
        }
        #[cfg(not(feature = "raster-images"))]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !tree.collect_raster_image_requests(scale).is_empty()
                && !WARNED.swap(true, Ordering::Relaxed)
            {
                tracing::warn!(
                    "View::raster_image present but lumina's `raster-images` feature is disabled; enable `raster-images` to decode raster images"
                );
            }
        }
        #[cfg(feature = "svg")]
        for request in tree.collect_svg_image_requests(scale) {
            match textures.load_svg_cached(
                device,
                queue,
                layout,
                &request.source.data,
                request.source.hash,
                request.width,
                request.height,
            ) {
                Ok(id) => {
                    resolved.insert(request.view_id, id);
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
        for request in tree.collect_gpu_canvas_requests(scale) {
            if let Some(id) = textures.prepare_canvas(device, layout, &request) {
                resolved.insert(request.view_id, id);
            }
        }
        textures.mark_canvas_resolve_ran();
        tree.apply_image_textures(&resolved);
    }
    textures.finish_image_resolve();
}

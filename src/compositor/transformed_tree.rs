//! A view tree with a scale or opacity transform, drawn as one image.
//!
//! A tree's [`RenderTransform`] scales and fades the tree as a whole. Its
//! content renders once, untransformed, into an offscreen target at the
//! display's resolution, and one quad shows that target where the transform
//! puts it. Fading the image rather than each primitive keeps overlapping
//! content from showing through itself; scaling the image rather than the
//! text keeps the glyph atlas from filling with every size an animation
//! passes through.
//!
//! The quad is an ordinary quad, so it composites by the rules every quad
//! does: z-sorted among the flat path's quads, or drawn in a clipped frame's
//! unclipped group. That is why a frame's images are all alive at once: each
//! is sampled by the main pass, after every tree has rendered. They share a
//! budget of [`TRANSFORMED_TREE_SCREENS`], and a tree past it draws primitive
//! by primitive instead.

use crate::api::{ImageFit, Quad, Style, TextureId};
use crate::backend::textures::TextureManager;
use crate::compositor::{Compositor, CompositorError};
use crate::layout::{InteractionContext, PositionedText, Rect, RenderTransform, ViewTree};

/// Screens of texels (physical window width × height) the images of one
/// frame's transformed trees take together.
///
/// Any value draws every tree: past it a tree draws primitive by primitive,
/// which applies its opacity to each primitive, so translucent content shows
/// through itself, and rasterizes its text at the scaled size. Four holds a
/// cross-fade between two window-sized trees with a window-sized sheet fading
/// over each, at no more memory than the layer cache's budget.
pub(crate) const TRANSFORMED_TREE_SCREENS: u64 = 4;

/// A tree's content captured untransformed, and the transform to draw it by.
#[derive(Debug)]
pub(crate) struct TransformedTree {
    quads: Vec<Quad>,
    text: Vec<PositionedText>,
    bounds: Rect,
    transform: RenderTransform,
}

impl TransformedTree {
    /// Captures `tree`, whose transform calls for an image
    /// ([`ViewTree::needs_rtt`]), to draw as one. With `interaction`, the
    /// content carries the tree's hover, press and focus styles.
    pub(crate) fn capture(tree: &ViewTree, interaction: Option<&InteractionContext>) -> Self {
        let (quads, text) = tree.generate_render_data_untransformed(interaction);
        Self {
            quads,
            text,
            bounds: tree.cached_bounds().unwrap_or_default(),
            transform: tree.transform().copied().unwrap_or_default(),
        }
    }
}

/// The physical pixels a tree of logical `bounds` renders into at `scale`.
pub(crate) fn physical_extent(bounds: Rect, scale: f32) -> (u32, u32) {
    let pixels = |logical: f32| (logical * scale).ceil().max(1.0) as u32;
    (pixels(bounds.width), pixels(bounds.height))
}

impl Compositor {
    /// Texels the images of one frame's transformed trees may take together.
    pub(crate) fn transformed_tree_budget(&self) -> u64 {
        TRANSFORMED_TREE_SCREENS * self.screen_texels()
    }

    /// Renders `tree` into a pooled target and returns the quad that shows
    /// it. The target stays bound in `textures` until
    /// [`TextureManager::release_frame_targets`], which the caller runs once
    /// the frame is submitted, beside
    /// [`reset_view_tree_targets`](Self::reset_view_tree_targets).
    ///
    /// # Errors
    ///
    /// [`CompositorError::NotInitialized`] without GPU resources.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn transformed_tree_quad(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        textures: &mut TextureManager,
        tree: &TransformedTree,
        time: f64,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<Quad, CompositorError> {
        let target_index = self.render_quads_and_text_to_texture(
            device,
            queue,
            encoder,
            &tree.quads,
            &tree.text,
            tree.bounds,
            Some(textures),
            time,
            cursor,
        )?;
        let layout = self
            .texture_bind_group_layout()
            .ok_or(CompositorError::NotInitialized)?;
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let target = resources.view_tree_targets.get(target_index);
        let texture = textures.bind_frame_target(device, layout, &target.view);
        Ok(composite_quad(
            texture,
            (target.width, target.height),
            tree,
            self.state.scale_factor,
        ))
    }
}

/// The quad showing `tree` rendered at `scale` into a `target`-sized texture.
///
/// The target's sides are the content's rounded up to whole pixels, so the
/// texture scale picks out the content's exact extent, not the whole pixels
/// around it, or a fractional width would shrink the image by up to a pixel. The quad takes the tree's lowest z, where its root would
/// draw: the image orders among other content as the tree's own quads would.
fn composite_quad(
    texture: TextureId,
    target: (u32, u32),
    tree: &TransformedTree,
    scale: f32,
) -> Quad {
    let dest = tree.transform.apply_to_bounds(tree.bounds);
    let z = tree
        .quads
        .iter()
        .map(|q| q.position[2])
        .reduce(f32::min)
        .unwrap_or(0.0);
    let mut style = Style::new()
        .texture(texture, 1.0)
        .image_fit(ImageFit::Fill)
        .texture_scale(
            tree.bounds.width * scale / target.0 as f32,
            tree.bounds.height * scale / target.1 as f32,
        )
        .opacity(tree.transform.opacity);
    style.effects_mut().texture_is_render_target = true;
    Quad::new()
        .at(dest.x, dest.y)
        .z(z)
        .size(dest.width, dest.height)
        .with_style(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(bounds: Rect, transform: RenderTransform, z: &[f32]) -> TransformedTree {
        TransformedTree {
            quads: z.iter().map(|&z| Quad::new().z(z)).collect(),
            text: Vec::new(),
            bounds,
            transform,
        }
    }

    #[test]
    fn the_extent_covers_the_bounds_in_whole_device_pixels() {
        let bounds = Rect::new(10.0, 20.0, 200.5, 100.0);
        assert_eq!(physical_extent(bounds, 1.0), (201, 100));
        assert_eq!(physical_extent(bounds, 2.0), (401, 200));
        assert_eq!(physical_extent(bounds, 1.5), (301, 150));
        assert_eq!(physical_extent(Rect::new(0.0, 0.0, 0.0, 0.0), 2.0), (1, 1));
    }

    #[test]
    fn the_quad_lands_where_the_transform_puts_the_tree() {
        let bounds = Rect::new(50.0, 100.0, 200.0, 150.0);
        let transform = RenderTransform::new().scale(0.5).offset(10.0, -5.0);
        let quad = composite_quad(
            TextureId(7),
            (512, 256),
            &tree(bounds, transform, &[3.0]),
            1.0,
        );

        let dest = transform.apply_to_bounds(bounds);
        assert_eq!(quad.position[..2], [dest.x, dest.y]);
        assert_eq!(quad.size, [dest.width, dest.height]);
    }

    #[test]
    fn the_quad_samples_exactly_the_contents_corner_of_the_target() {
        let bounds = Rect::new(0.0, 0.0, 200.5, 100.0);
        let transform = RenderTransform::new().opacity(0.5);

        let at_1x = composite_quad(TextureId(7), (256, 128), &tree(bounds, transform, &[]), 1.0);
        assert_eq!(
            at_1x.style.texture_scale_val(),
            [200.5 / 256.0, 100.0 / 128.0]
        );

        let at_2x = composite_quad(TextureId(7), (512, 256), &tree(bounds, transform, &[]), 2.0);
        assert_eq!(
            at_2x.style.texture_scale_val(),
            [401.0 / 512.0, 200.0 / 256.0]
        );
    }

    #[test]
    fn the_quad_shows_the_target_as_a_render_target_at_the_transforms_opacity() {
        let bounds = Rect::new(0.0, 0.0, 64.0, 64.0);
        let faded = RenderTransform::new().opacity(0.25);
        let quad = composite_quad(TextureId(7), (64, 64), &tree(bounds, faded, &[]), 1.0);

        assert_eq!(quad.style.texture_id(), TextureId(7));
        assert_eq!(quad.style.texture_mix_val(), 1.0);
        assert!(
            quad.style
                .effects()
                .is_some_and(|e| e.texture_is_render_target)
        );
        assert_eq!(quad.style.image_fit_val(), ImageFit::Fill);
        assert_eq!(quad.style.opacity, 0.25);
    }

    #[test]
    fn occlusion_culling_sees_through_an_unfaded_image() {
        let forced = RenderTransform {
            force_rtt: true,
            ..RenderTransform::new()
        };
        let quad = composite_quad(
            TextureId(7),
            (64, 64),
            &tree(Rect::new(0.0, 0.0, 64.0, 64.0), forced, &[]),
            1.0,
        );
        assert!(
            !quad.is_opaque(),
            "the image's transparent pixels show what is behind the quad"
        );
    }

    #[test]
    fn the_quad_takes_the_trees_lowest_z() {
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let transform = RenderTransform::new().scale(0.9);
        let quad = composite_quad(
            TextureId(1),
            (64, 64),
            &tree(bounds, transform, &[4.0, 2.0, 9.0]),
            1.0,
        );
        assert_eq!(quad.position[2], 2.0);

        let empty = composite_quad(TextureId(1), (64, 64), &tree(bounds, transform, &[]), 1.0);
        assert_eq!(empty.position[2], 0.0);
    }
}

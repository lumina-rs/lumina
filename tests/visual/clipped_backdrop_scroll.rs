//! Backdrop blur inside scroll-container groups (`scroll_container_key`
//! set). Backdrop-bearing scroll containers bypass the scroll RTT and render
//! directly into the scene at their paint slot (clipped to their visible
//! window), so glass inside a scroll container frosts everything behind it —
//! the main scene, outer scroll containers, and earlier content inside the
//! same container.

use crate::clipped_backdrop::{H, PANEL, Rounded, W, checkerboard, glass, group, render};
use crate::common::frame::Frame;
use lumina::api::{Color, Quad, Shape};
use lumina::backend::materials::Material;
use lumina::layout::{AlphaMaskRegion, ClippedQuadGroup, ScrollContainerInfo};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{ColorScheme, GlassVariant};

fn scroll_info(key: String, bounds: [f32; 4], overscan: [f32; 4], z: f32) -> ScrollContainerInfo {
    let mut info = ScrollContainerInfo::default();
    info.key = key;
    info.bounds = bounds;
    info.clip = bounds;
    info.overscan = overscan;
    info.z = z;
    info
}

/// A glass panel in a scroll container over a main-tree checkerboard frosts
/// the checkerboard behind it identically to the same panel in a plain group:
/// in CSS a scroll container is no backdrop root.
pub(crate) fn check_scroll_panel(harness: &mut CompositorTestHarness) {
    let key = "scroll".to_string();
    let viewport = [0.0, 0.0, W as f32, H as f32];
    let mut panel_group = group(vec![glass(PANEL)]);
    panel_group.scroll_container_key = Some(std::sync::Arc::from(key.as_str()));
    let scrolled = harness
        .render_clipped_groups_cached(
            &[group(checkerboard()), panel_group],
            wgpu::Color::BLACK,
            1,
            &[scroll_info(key, viewport, [0.0; 4], 0.0)],
            true,
        )
        .expect("render");
    let scrolled = Frame::new(scrolled, W, H);
    scrolled.capture("clipped_backdrop_scroll/single_panel");
    let plain = render(harness, &[group(checkerboard()), group(vec![glass(PANEL)])]);

    compare_renders(
        "clipped_backdrop_scroll/single_panel",
        &plain.pixels,
        &scrolled.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("glass in a scroll container must match a direct render byte-for-byte");
}

/// Viewport clipping, nested scroll containers (outer RTT-cached + inner
/// backdrop-bearing), and a partially scrolled rounded alpha-masked glass card
/// all match their plain-group reference renders.
pub(crate) fn check_scroll_clipped_and_nested(harness: &mut CompositorTestHarness) {
    // 1. Glass panel partially extending past `ScrollContainerInfo::clip` plus
    // an overscanned quad outside the clip must be clipped to `clip`, matching
    // a plain group clipped to the same rect.
    {
        let key = "clipped_scroll".to_string();
        let clip = [100.0, 60.0, 140.0, 120.0];
        let overscan_quad = Quad::new()
            .at(20.0, 20.0)
            .z(0.5)
            .size(60.0, 60.0)
            .color(Color::rgb(255, 0, 255));
        // Panel spans [80..280, 80..220], extending outside `clip` on all four
        // sides except top, where it starts inside.
        let panel = glass(Rounded {
            x: 80.0,
            y: 80.0,
            width: 200.0,
            height: 140.0,
            radius: 16.0,
        });
        let mut scrolled_group = ClippedQuadGroup::default();
        // Overscan-expanded clip (what ViewTree emits for a
        // cached container); the compositor must tighten it to
        // `ScrollContainerInfo::clip`.
        scrolled_group.clip_rect = Some([0.0, 0.0, W as f32, H as f32]);
        scrolled_group.scroll_container_key = Some(std::sync::Arc::from(key.as_str()));
        scrolled_group.quads = vec![overscan_quad.clone(), panel.clone()];
        let scrolled = harness
            .render_clipped_groups_cached(
                &[group(checkerboard()), scrolled_group],
                wgpu::Color::BLACK,
                1,
                &[scroll_info(key, clip, [100.0, 60.0, 160.0, 120.0], 0.0)],
                true,
            )
            .expect("render clipped scroll");
        let mut plain_group = ClippedQuadGroup::default();
        plain_group.clip_rect = Some(clip);
        plain_group.quads = vec![overscan_quad, panel];
        let plain = render(harness, &[group(checkerboard()), plain_group]);
        compare_renders(
            "clipped_backdrop_scroll/viewport_clip",
            &plain.pixels,
            &scrolled,
            W,
            H,
            Fuzz::EXACT,
        )
        .expect("direct-to-scene scroll container must clip quads and glass to its viewport");
    }

    // 2. Nested scroll containers: outer RTT-cached container paints a bright
    // bar, inner backdrop-bearing container sits over both the outer bar and
    // the main checkerboard — inner glass must blur both.
    {
        let outer_key = "outer_scroll".to_string();
        let inner_key = "inner_scroll".to_string();
        let outer_bounds = [20.0, 20.0, 360.0, 260.0];
        let inner_bounds = [80.0, 60.0, 240.0, 180.0];
        let outer_bar = Quad::new()
            .at(20.0, 120.0)
            .z(0.5)
            .size(360.0, 60.0)
            .color(Color::rgb(255, 80, 20));
        let inner_glass = glass(Rounded {
            x: 110.0,
            y: 80.0,
            width: 180.0,
            height: 140.0,
            radius: 16.0,
        });

        let mut outer_group = ClippedQuadGroup::default();
        outer_group.clip_rect = Some(outer_bounds);
        outer_group.scroll_container_key = Some(std::sync::Arc::from(outer_key.as_str()));
        outer_group.quads = vec![outer_bar.clone()];
        let mut inner_group = ClippedQuadGroup::default();
        inner_group.clip_rect = Some(inner_bounds);
        inner_group.scroll_container_key = Some(std::sync::Arc::from(inner_key.as_str()));
        inner_group.quads = vec![inner_glass.clone()];
        let nested = harness
            .render_clipped_groups_cached(
                &[group(checkerboard()), outer_group, inner_group],
                wgpu::Color::BLACK,
                1,
                &[
                    scroll_info(outer_key, outer_bounds, [0.0; 4], 0.0),
                    scroll_info(inner_key, inner_bounds, [0.0; 4], 0.5),
                ],
                true,
            )
            .expect("render nested scroll");
        let nested_frame = Frame::new(nested, W, H);
        nested_frame.capture("clipped_backdrop_scroll/nested");

        let mut plain_outer = ClippedQuadGroup::default();
        plain_outer.clip_rect = Some(outer_bounds);
        plain_outer.quads = vec![outer_bar];
        let mut plain_inner = ClippedQuadGroup::default();
        plain_inner.clip_rect = Some(inner_bounds);
        plain_inner.quads = vec![inner_glass];
        let plain = render(harness, &[group(checkerboard()), plain_outer, plain_inner]);
        compare_renders(
            "clipped_backdrop_scroll/nested",
            &plain.pixels,
            &nested_frame.pixels,
            W,
            H,
            Fuzz::EXACT,
        )
        .expect("inner scroll container glass must blur both outer scroll RTT and main scene");
    }

    // 3. Rounded alpha-masked glass card extending past `ScrollContainerInfo::clip`
    // must clip both its content and its backdrop composite to `clip`.
    {
        let key = "masked_scroll".to_string();
        let clip = [100.0, 70.0, 200.0, 100.0];
        let mask_bounds = [120.0, 90.0, 160.0, 120.0];
        let mask = AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: mask_bounds,
            corner_radii: [20.0; 4],
            feather: 0.0,
        };
        let card_glass = glass(Rounded {
            x: mask_bounds[0],
            y: mask_bounds[1],
            width: mask_bounds[2],
            height: mask_bounds[3],
            radius: 20.0,
        });
        let mut masked_group = ClippedQuadGroup::default();
        masked_group.clip_rect = Some([0.0, 0.0, W as f32, H as f32]);
        masked_group.alpha_mask = Some(mask.clone());
        masked_group.scroll_container_key = Some(std::sync::Arc::from(key.as_str()));
        masked_group.quads = vec![card_glass.clone()];
        let scrolled = harness
            .render_clipped_groups_cached(
                &[group(checkerboard()), masked_group],
                wgpu::Color::BLACK,
                1,
                &[scroll_info(key, clip, [100.0, 70.0, 100.0, 130.0], 0.0)],
                true,
            )
            .expect("render masked clipped scroll");
        let mut plain_group = ClippedQuadGroup::default();
        plain_group.clip_rect = Some(clip);
        plain_group.alpha_mask = Some(mask);
        plain_group.quads = vec![card_glass];
        let plain = render(harness, &[group(checkerboard()), plain_group]);
        compare_renders(
            "clipped_backdrop_scroll/alpha_mask_clip",
            &plain.pixels,
            &scrolled,
            W,
            H,
            Fuzz::EXACT,
        )
        .expect("alpha-masked glass in a scroll container must clip to the scroll viewport");
    }
}

/// Text inside a scroll container that also composites a backdrop panel.
///
/// The container sits at (260, 160) with size 120x100 — its window-space
/// coordinates lie entirely past its own texture-local range on both axes,
/// the geometry that exposed the builder bug where text shaders clipped
/// texture-local fragments against window-space rects and every glyph in
/// offset RTTs was discarded. The glyphs carry a real window-space
/// `clip_bounds` for the same reason.
///
/// The text's z (1.5) deliberately sits above every quad in the frame: the
/// clipped path once normalized depth against a quad-only max_z, pushing
/// such glyphs past the far plane and silently dropping them (the auto
/// path folds text into max_z and never had the bug).
pub(crate) fn check_scroll_text(harness: &mut CompositorTestHarness) {
    use lumina::api::View;
    use lumina::layout::PositionedText;

    let scroll_key = "text_scroll".to_string();
    let bounds = [260.0, 160.0, 120.0, 100.0];

    // Inside the container: an opaque dark card plus a glass panel, so
    // the text renders into an RTT that also runs the backdrop sub-pass.
    let mut container_group = ClippedQuadGroup::default();
    container_group.clip_rect = Some(bounds);
    container_group.quads = vec![
        Quad::new()
            .at(260.0, 160.0)
            .z(0.5)
            .size(120.0, 100.0)
            .color(Color::srgb(0.08, 0.08, 0.14)),
        Quad::new()
            .at(270.0, 170.0)
            .z(1.0)
            .size(100.0, 40.0)
            .corner_radius(12.0)
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
    ];
    container_group.scroll_container_key = Some(std::sync::Arc::from(scroll_key.as_str()));
    let groups = vec![
        // Checkerboard scene content the backdrop panel samples.
        group(checkerboard()),
        container_group,
    ];
    let scroll_containers = vec![scroll_info(scroll_key.clone(), bounds, [0.0; 4], 0.0)];

    let mut text = PositionedText::default();
    text.view_id = View::new().id();
    text.text = "Panel".to_string();
    text.x = 268.0;
    text.y = 222.0;
    text.z_index = 1.5;
    text.width = 104.0;
    text.height = 30.0;
    text.font_size = 22.0;
    text.line_height = 1.2;
    text.clip_bounds = Some(bounds);
    text.scroll_container_key = Some(std::sync::Arc::from(scroll_key));
    harness.compositor_mut().queue_positioned_text(vec![text]);

    let pixels = harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &scroll_containers, true)
        .expect("Render failed");

    // The glyphs sit on the dark card below the glass: bright pixels there
    // mean the text survived the RTT bake and the blit.
    let mut bright = 0usize;
    for y in 215..255usize {
        for x in 262..378usize {
            let o = y * 400 * 4 + x * 4;
            if pixels[o] > 180 && pixels[o + 1] > 180 && pixels[o + 2] > 180 {
                bright += 1;
            }
        }
    }
    assert!(
        bright > 20,
        "text inside an offset scroll container with a backdrop panel must \
         render into the RTT and survive the blit; found {bright} bright pixels"
    );
}

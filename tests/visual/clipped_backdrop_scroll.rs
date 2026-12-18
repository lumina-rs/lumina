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

/// A glass panel in a scroll container over a main-tree checkerboard frosts
/// the checkerboard behind it identically to the same panel in a plain group:
/// in CSS a scroll container is no backdrop root.
pub(crate) fn check_scroll_panel(harness: &mut CompositorTestHarness) {
    let key = "scroll".to_string();
    let viewport = [0.0, 0.0, W as f32, H as f32];
    let scrolled = harness
        .render_clipped_groups_cached(
            &[
                group(checkerboard()),
                ClippedQuadGroup {
                    scroll_container_key: Some(std::sync::Arc::from(key.as_str())),
                    ..group(vec![glass(PANEL)])
                },
            ],
            wgpu::Color::BLACK,
            1,
            &[ScrollContainerInfo {
                key,
                bounds: viewport,
                clip: viewport,
                offset: (0.0, 0.0),
                overscan: [0.0; 4],
                z: 0.0,
                clip_rounded_rect: None,
            }],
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
        let scrolled = harness
            .render_clipped_groups_cached(
                &[
                    group(checkerboard()),
                    ClippedQuadGroup {
                        // Overscan-expanded clip (what ViewTree emits for a
                        // cached container); the compositor must tighten it to
                        // `ScrollContainerInfo::clip`.
                        clip_rect: Some([0.0, 0.0, W as f32, H as f32]),
                        scroll_container_key: Some(std::sync::Arc::from(key.as_str())),
                        quads: vec![overscan_quad.clone(), panel.clone()],
                        ..Default::default()
                    },
                ],
                wgpu::Color::BLACK,
                1,
                &[ScrollContainerInfo {
                    key,
                    bounds: clip,
                    clip,
                    offset: (0.0, 0.0),
                    overscan: [100.0, 60.0, 160.0, 120.0],
                    z: 0.0,
                    clip_rounded_rect: None,
                }],
                true,
            )
            .expect("render clipped scroll");
        let plain = render(
            harness,
            &[
                group(checkerboard()),
                ClippedQuadGroup {
                    clip_rect: Some(clip),
                    quads: vec![overscan_quad, panel],
                    ..Default::default()
                },
            ],
        );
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

        let nested = harness
            .render_clipped_groups_cached(
                &[
                    group(checkerboard()),
                    ClippedQuadGroup {
                        clip_rect: Some(outer_bounds),
                        scroll_container_key: Some(std::sync::Arc::from(outer_key.as_str())),
                        quads: vec![outer_bar.clone()],
                        ..Default::default()
                    },
                    ClippedQuadGroup {
                        clip_rect: Some(inner_bounds),
                        scroll_container_key: Some(std::sync::Arc::from(inner_key.as_str())),
                        quads: vec![inner_glass.clone()],
                        ..Default::default()
                    },
                ],
                wgpu::Color::BLACK,
                1,
                &[
                    ScrollContainerInfo {
                        key: outer_key,
                        bounds: outer_bounds,
                        clip: outer_bounds,
                        offset: (0.0, 0.0),
                        overscan: [0.0; 4],
                        z: 0.0,
                        clip_rounded_rect: None,
                    },
                    ScrollContainerInfo {
                        key: inner_key,
                        bounds: inner_bounds,
                        clip: inner_bounds,
                        offset: (0.0, 0.0),
                        overscan: [0.0; 4],
                        z: 0.5,
                        clip_rounded_rect: None,
                    },
                ],
                true,
            )
            .expect("render nested scroll");
        let nested_frame = Frame::new(nested, W, H);
        nested_frame.capture("clipped_backdrop_scroll/nested");

        let plain = render(
            harness,
            &[
                group(checkerboard()),
                ClippedQuadGroup {
                    clip_rect: Some(outer_bounds),
                    quads: vec![outer_bar],
                    ..Default::default()
                },
                ClippedQuadGroup {
                    clip_rect: Some(inner_bounds),
                    quads: vec![inner_glass],
                    ..Default::default()
                },
            ],
        );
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
        let scrolled = harness
            .render_clipped_groups_cached(
                &[
                    group(checkerboard()),
                    ClippedQuadGroup {
                        clip_rect: Some([0.0, 0.0, W as f32, H as f32]),
                        alpha_mask: Some(mask.clone()),
                        scroll_container_key: Some(std::sync::Arc::from(key.as_str())),
                        quads: vec![card_glass.clone()],
                        ..Default::default()
                    },
                ],
                wgpu::Color::BLACK,
                1,
                &[ScrollContainerInfo {
                    key,
                    bounds: clip,
                    clip,
                    offset: (0.0, 0.0),
                    overscan: [100.0, 70.0, 100.0, 130.0],
                    z: 0.0,
                    clip_rounded_rect: None,
                }],
                true,
            )
            .expect("render masked clipped scroll");
        let plain = render(
            harness,
            &[
                group(checkerboard()),
                ClippedQuadGroup {
                    clip_rect: Some(clip),
                    alpha_mask: Some(mask),
                    quads: vec![card_glass],
                    ..Default::default()
                },
            ],
        );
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
    use lumina::TextOverflow;
    use lumina::api::View;
    use lumina::layout::PositionedText;

    let scroll_key = "text_scroll".to_string();
    let bounds = [260.0, 160.0, 120.0, 100.0];

    let groups = vec![
        // Checkerboard scene content the backdrop panel samples.
        ClippedQuadGroup {
            quads: checkerboard(),
            ..Default::default()
        },
        // Inside the container: an opaque dark card plus a glass panel, so
        // the text renders into an RTT that also runs the backdrop sub-pass.
        ClippedQuadGroup {
            clip_rect: Some(bounds),
            quads: vec![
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
            ],
            scroll_container_key: Some(std::sync::Arc::from(scroll_key.as_str())),
            ..Default::default()
        },
    ];
    let scroll_containers = vec![ScrollContainerInfo {
        key: scroll_key.clone(),
        bounds,
        clip: bounds,
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
        z: 0.0,
        clip_rounded_rect: None,
    }];

    let text = PositionedText {
        view_id: View::new().id(),
        text: "Panel".to_string(),
        spans: Vec::new(),
        x: 268.0,
        y: 222.0,
        z_index: 1.5,
        width: 104.0,
        height: 30.0,
        font_size: 22.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        paper: None,
        overflow: TextOverflow::Clip,
        clip_bounds: Some(bounds),
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        rotation: 0.0,
        scroll_container_key: Some(std::sync::Arc::from(scroll_key)),
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    };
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

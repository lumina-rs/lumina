//! Backdrop blur inside scroll-container groups (`scroll_container_key`
//! set). A scroll container renders into its own RTT, which the content
//! layer cache can serve on later frames, and the RTT is blitted onto the
//! scene at the container's position after the main tree.

use crate::clipped_backdrop::{H, PANEL, W, checkerboard, glass, group, harness, render};
use crate::common::frame::Frame;
use lumina::api::{Color, Quad};
use lumina::backend::materials::Material;
use lumina::layout::{ClippedQuadGroup, ScrollContainerInfo};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{ColorScheme, GlassVariant};

/// A glass panel in a scroll container over a main-tree checkerboard should
/// frost the checkerboard behind it, as the same panel does in a plain group:
/// in CSS a scroll container is no backdrop root.
///
/// It does not, and this test expects the mismatch until it does. A scroll
/// container renders into its own RTT, and a backdrop inside it samples that
/// RTT (`render_groups_to_layer_target`), which holds the container's own
/// content drawn so far and never the scene behind the container; over an
/// empty container the panel frosts transparent black, a flat grey. Sampling
/// the scene as well makes the container's cached texture depend on what lies
/// behind it, which the content-layer cache does not track, so the fix is a
/// decision about that cache.
#[test]
#[ignore = "requires GPU backend"]
#[should_panic(expected = "a panel in a scroll container frosts what lies behind the container")]
fn a_glass_panel_in_a_scroll_container_frosts_the_scene_behind_it() {
    let mut harness = harness();
    let key = "scroll".to_string();
    let viewport = [0.0, 0.0, W as f32, H as f32];
    let scrolled = harness
        .render_clipped_groups_cached(
            &[
                group(checkerboard()),
                ClippedQuadGroup {
                    scroll_container_key: Some(key.clone()),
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
            }],
            true,
        )
        .expect("render");
    let scrolled = Frame::new(scrolled, W, H);
    scrolled.capture("clipped_backdrop_scroll/single_panel");
    let plain = render(
        &mut harness,
        &[group(checkerboard()), group(vec![glass(PANEL)])],
    );

    compare_renders(
        "clipped_backdrop_scroll/single_panel",
        &plain.pixels,
        &scrolled.pixels,
        W,
        H,
        // The container's RTT holds the panel premultiplied at 8 bits and its
        // blit puts it back, so a partly covered pixel on the panel's rim
        // rounds once more: a level, on at most the rim's 970-odd pixels.
        Fuzz {
            max_difference: 1,
            max_pixels: 1000,
        },
    )
    .expect("a panel in a scroll container frosts what lies behind the container");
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
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_scroll_container_renders_text() {
    use lumina::TextOverflow;
    use lumina::api::View;
    use lumina::layout::PositionedText;

    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(400, 300))
        .expect("Failed to create harness");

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
            scroll_container_key: Some(scroll_key.clone()),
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
    }];

    let text = PositionedText {
        view_id: View::new().id(),
        text: "Panel".to_string(),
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
        scroll_container_key: Some(scroll_key),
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

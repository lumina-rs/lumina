//! Quad parity between text and no-text builds.
//!
//! The `text` feature gates glyph rasterization, not the ViewTree pipeline:
//! a scene with zero text needs nothing from the glyph pipeline, and a scene
//! *with* text must produce identical quads either way — only the glyphs are
//! skipped. These tests run in both feature configurations and assert the
//! same literal expectations, so a divergence in either configuration fails
//! its run. Alongside them, the layout test pins the embedded-minimal
//! pattern: measure `Text` views with your pre-rendered metrics
//! ([`TextMeasurer`]), render your own quads.

use crate::api::design::Space;
use crate::api::{Color, Overflow, Style, View};
use crate::layout::{FadeLayer, InteractionContext, TextMeasurer, ViewTree};
use crate::testing::CompositorTestHarness;

/// Deterministic stand-in for pre-rendered text metrics: half an em per
/// character on a single line, the embedded pattern's measurer shape.
struct FixedMeasurer;

impl TextMeasurer for FixedMeasurer {
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        _max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        (text.chars().count() as f32 * font_size * 0.5, line_height)
    }
}

/// A 400×300 scene exercising the clipped path: a scroll viewport
/// (`Overflow::Hidden`) whose 300-tall content column overflows it, and an
/// auto-sized `Text` view beneath.
fn fixture_tree() -> ViewTree {
    let content = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(300.0)
                .column()
                .gap(Space::Px(0.0)),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .background(Color::RED),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .background(Color::GREEN),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .background(Color::BLUE),
            ),
        );

    let viewport = View::new()
        .key("scroll")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .overflow(Overflow::Hidden),
        )
        .child(content);

    let label = View::new()
        .text("Hello")
        .text_overflow(crate::api::TextOverflow::Clip)
        .font_size(16.0);

    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .column()
                .gap(Space::Px(0.0)),
        )
        .child(viewport)
        .child(label);

    ViewTree::new(root).expect("fixture tree builds")
}

/// The clipped scene generates identically with or without the `text`
/// feature: same groups, same clip rects, same quads — and the positioned
/// text is *generated* in both configurations (it is dropped later, at the
/// rasterization boundary, only when no glyph pipeline exists).
#[test]
fn clipped_scene_quads_are_feature_independent() {
    let mut tree = fixture_tree();
    tree.compute_layout_with_text(400.0, 300.0, &mut FixedMeasurer)
        .expect("layout succeeds");
    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);

    // The scroll viewport produced a clipped group hugging its bounds.
    let clipped = scene
        .quad_groups
        .iter()
        .find(|g| g.clip_rect.is_some())
        .expect("scroll viewport produces a clipped group");
    let clip = clipped.clip_rect.expect("clip rect");
    assert_eq!(
        clip,
        [0.0, 0.0, 200.0, 100.0],
        "clip rect must match the viewport bounds"
    );

    // Only the visible first row survives scene generation — rows fully
    // outside the viewport are culled during the tree walk. Both feature
    // configurations must cull identically.
    let rows: Vec<_> = clipped
        .quads
        .iter()
        .map(|q| (q.position[0], q.position[1], q.size[0], q.size[1]))
        .collect();
    assert_eq!(
        rows,
        vec![(0.0, 0.0, 200.0, 100.0)],
        "expected exactly the visible red row"
    );

    // Text is generated in every configuration — the no-text build drops it
    // at the rasterization boundary, not during scene generation.
    let label = scene
        .text
        .iter()
        .find(|t| t.text == "Hello")
        .expect("scene text generated regardless of features");
    // Measured through the user-provided measurer: 5 chars × 16px × 0.5.
    assert_eq!(label.width, 40.0, "user measurer metrics drive text width");
}

/// `Text` views lay out at the size the user-provided measurer reports —
/// the embedded-minimal pattern for pre-rendered text assets.
#[test]
fn text_views_lay_out_with_user_measurer() {
    let mut tree = fixture_tree();
    tree.compute_layout_with_text(400.0, 300.0, &mut FixedMeasurer)
        .expect("layout succeeds");
    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);

    let label = scene
        .text
        .iter()
        .find(|t| t.text == "Hello")
        .expect("label");
    assert_eq!((label.width, label.x), (40.0, 0.0));
    // The label sits below the 100-tall scroll viewport (modulo the scene
    // walk's sub-pixel text nudge).
    assert!(
        (label.y - 100.0).abs() < 0.5,
        "label should sit below the viewport, got y = {}",
        label.y
    );
}

/// Cacheable scroll containers (`Overflow::Scroll` + `cache_scroll_content`)
/// are detected during scene generation in every configuration — the
/// compositor's content-layer cache bookkeeping starts here.
#[test]
fn scroll_containers_are_detected_without_text_feature() {
    let content = View::new()
        .style(
            Style::new()
                .width(200.0)
                .height(300.0)
                .column()
                .gap(Space::Px(0.0)),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(200.0)
                    .height(300.0)
                    .background(Color::RED),
            ),
        );
    let viewport = View::new()
        .key("scroll")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .overflow(Overflow::Scroll)
                .cache_scroll_content(true),
        )
        .child(content);
    let root = View::new()
        .style(
            Style::new()
                .width(400.0)
                .height(300.0)
                .column()
                .gap(Space::Px(0.0)),
        )
        .child(viewport);

    let mut tree = ViewTree::new(root).expect("tree builds");
    tree.compute_layout_with_text(400.0, 300.0, &mut FixedMeasurer)
        .expect("layout succeeds");
    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);

    let container = scene
        .scroll_containers
        .iter()
        .find(|s| s.key == "scroll")
        .expect("scroll container detected");
    assert_eq!(container.bounds, [0.0, 0.0, 200.0, 100.0]);
}

/// Overlay trees lay out and generate scenes in every configuration.
#[test]
fn overlay_scene_generates_without_text_feature() {
    use crate::layout::OverlayLayer;

    let mut tree = fixture_tree();
    let panel = ViewTree::new(
        View::new().style(
            Style::new()
                .width(100.0)
                .height(60.0)
                .background(Color::WHITE),
        ),
    )
    .expect("overlay tree builds");
    tree.set_overlay(OverlayLayer::new("modal", panel));

    tree.compute_layout_with_text(400.0, 300.0, &mut FixedMeasurer)
        .expect("layout succeeds");

    let overlay = tree.overlay("modal").expect("overlay registered");
    let state = InteractionContext::new();
    let scene = overlay.tree.generate_clipped_scene_uncached(&state, 1.0);
    let quads: Vec<_> = scene.quad_groups.iter().flat_map(|g| &g.quads).collect();
    assert!(
        quads
            .iter()
            .any(|q| (q.size[0], q.size[1]) == (100.0, 60.0)),
        "overlay panel quad missing: {quads:?}"
    );
}

/// End-to-end through the GPU: the fixture's clipped groups render with
/// scissor clipping, and a fade layer flattens to a pooled texture and blits
/// back at its group opacity — in both feature configurations. In the text
/// configuration the scene's text is queued too, so this fixture also
/// carries text through the render path (quad-only fixtures have shipped
/// regressions before).
#[test]
fn clipped_scene_renders_with_fade_composites() {
    #[cfg(feature = "text")]
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(400, 300))
        .expect("headless GPU harness");
    #[cfg(not(feature = "text"))]
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("headless GPU harness");

    let mut tree = fixture_tree();
    tree.compute_layout_with_text(400.0, 300.0, &mut FixedMeasurer)
        .expect("layout succeeds");
    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let mut groups = scene.quad_groups;

    #[cfg(feature = "text")]
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());

    // A fading subtree: a 50×50 white quad at (300, 200), half faded out.
    let fade_quad = crate::api::Quad::new()
        .at(300.0, 200.0)
        .size(50.0, 50.0)
        .background(Color::WHITE);
    let layer = FadeLayer::from_content("toast".into(), 0.5, vec![fade_quad], Vec::new())
        .expect("fade layer has content");

    let device = harness.context().device_arc();
    let queue = harness.context().queue_arc();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("no-text parity fixture"),
    });
    let composites = harness.compositor_mut().prepare_fade_composites(
        &device,
        &queue,
        &mut encoder,
        vec![(layer, None)],
        &mut groups,
        None,
    );
    assert_eq!(composites.len(), 1, "fade layer got a pooled target");

    let target_view = {
        // Borrow the render target view for the pass; the harness owns it.
        harness.context().render_target().view.clone()
    };
    harness
        .compositor_mut()
        .render_clipped_quads(
            &mut encoder,
            &target_view,
            &groups,
            Some(Color::BLACK),
            0.0,
            None,
            0,
            &[],
            &composites,
            &[],
            false,
        )
        .expect("clipped render succeeds");
    queue.submit(std::iter::once(encoder.finish()));

    let pixels = harness.read_pixels();
    let px = |x: u32, y: u32| {
        let i = ((y * 400 + x) * 4) as usize;
        (pixels[i], pixels[i + 1], pixels[i + 2])
    };

    // Inside the scroll viewport: the red first row.
    let (r, g, b) = px(100, 50);
    assert!(
        r > 200 && g < 40 && b < 40,
        "expected red row, got {:?}",
        (r, g, b)
    );

    // Below the viewport the green second row is scissored away; at
    // (100, 160) nothing else draws, so the black clear shows through.
    let (r, g, b) = px(100, 160);
    assert!(
        r < 20 && g < 20 && b < 20,
        "content leaked outside the clip: {:?}",
        (r, g, b)
    );

    // Center of the fade layer: white at 50% opacity over black. Linear 0.5
    // encodes to sRGB ≈ 188; allow slack for blend-space details.
    let (r, g, b) = px(325, 225);
    assert!(
        (150..=220).contains(&r) && (150..=220).contains(&g) && (150..=220).contains(&b),
        "fade blit missing or at wrong opacity: {:?}",
        (r, g, b)
    );
}

//! Integration tests for per-region blur functionality.
//!
//! These tests verify that the per-region blur pool and compositor
//! correctly render multiple backdrop regions without edge artifacts.

use lumina::compositor::{
    BackdropConfig, BackdropRegion, BlurAlgorithm, DEFAULT_MAX_REGIONS, MAX_REGIONS_LIMIT,
};
use lumina::{ColorScheme, Dropped, GlassVariant};

/// Test that DEFAULT_MAX_REGIONS and MAX_REGIONS_LIMIT are sensible values
#[test]
fn region_limits_are_sensible() {
    const {
        assert!(
            DEFAULT_MAX_REGIONS >= 4,
            "Should support at least 4 regions"
        )
    };
    const { assert!(DEFAULT_MAX_REGIONS <= 16, "Default shouldn't exceed 16") };
    const {
        assert!(
            MAX_REGIONS_LIMIT >= DEFAULT_MAX_REGIONS,
            "Limit should be >= default"
        )
    };
    const {
        assert!(
            MAX_REGIONS_LIMIT <= 32,
            "Limit shouldn't exceed 32 for memory reasons"
        )
    };
}

/// Test that BackdropRegion can be created with various configurations
#[test]
fn backdrop_region_creation() {
    let region = BackdropRegion::new(100.0, 100.0, 200.0, 150.0, BackdropConfig::default());
    assert_eq!(region.rect, [100.0, 100.0, 200.0, 150.0]);
    assert_eq!(region.bounds(), (100.0, 100.0, 200.0, 150.0));

    let frosted = BackdropRegion::frosted_glass(50.0, 50.0, 100.0, 100.0);
    assert!(
        frosted.config.vibrancy > 1.0,
        "Frosted glass should have increased vibrancy"
    );

    let dark = BackdropRegion::vibrant_dark(50.0, 50.0, 100.0, 100.0);
    assert!(
        dark.config.brightness < 0.0,
        "Vibrant dark should have negative brightness"
    );
}

/// Test that BackdropConfig presets are configured correctly
#[test]
fn backdrop_config_presets() {
    let default = BackdropConfig::default();
    assert!(default.blur_radius > 0.0);
    assert_eq!(default.algorithm, BlurAlgorithm::Kawase);

    let frosted = BackdropConfig::frosted_glass();
    assert!(frosted.vibrancy > default.vibrancy);

    let dark = BackdropConfig::vibrant_dark();
    assert!(dark.brightness < 0.0);

    let thin = BackdropConfig::ultra_thin();
    assert!(thin.blur_radius > default.blur_radius);

    let thick = BackdropConfig::thick();
    assert!(thick.blur_radius > default.blur_radius);
}

/// Test that algorithm selection works correctly
#[test]
fn blur_algorithm_selection() {
    let gaussian = BackdropConfig::default().algorithm(BlurAlgorithm::Gaussian);
    assert_eq!(gaussian.algorithm, BlurAlgorithm::Gaussian);

    let kawase = BackdropConfig::default().algorithm(BlurAlgorithm::Kawase);
    assert_eq!(kawase.algorithm, BlurAlgorithm::Kawase);

    let dual_filter = BackdropConfig::default().algorithm(BlurAlgorithm::DualFilter);
    assert_eq!(dual_filter.algorithm, BlurAlgorithm::DualFilter);
}

/// Test that corner radii are applied correctly
#[test]
fn backdrop_region_corner_radii() {
    // Single radius
    let region = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0).with_corner_radius(16.0);
    assert_eq!(region.corner_radii, [16.0, 16.0, 16.0, 16.0]);

    // Individual radii
    let region2 = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0)
        .with_corner_radii([8.0, 16.0, 24.0, 32.0]);
    assert_eq!(region2.corner_radii, [8.0, 16.0, 24.0, 32.0]);
}

/// Test reduced transparency fallback configuration
#[test]
fn backdrop_config_reduced_transparency() {
    use lumina::api::Color;

    let config = BackdropConfig::frosted_glass()
        .with_reduced_transparency(Some(Color::linear(0.9, 0.9, 0.9, 0.95)));

    assert!(config.reduced_transparency);
    assert!(config.uses_solid_fallback(lumina::TransparencyPreference::NoPreference));

    let frosted = BackdropConfig::frosted_glass();
    assert!(!frosted.uses_solid_fallback(lumina::TransparencyPreference::NoPreference));
    assert!(frosted.uses_solid_fallback(lumina::TransparencyPreference::Reduce));

    let fallback = config
        .solid_fallback_color
        .expect("the config names its fallback");
    assert!((fallback.linear_r() - 0.9).abs() < 0.01);
    assert!((fallback.alpha() - 0.95).abs() < 0.01);
}

// ============================================================================
// Region budget: over-budget scenes degrade, they don't lose the frame
// ============================================================================

/// A striped background — high-contrast detail so a blurred region is
/// unmistakably different from the same region left sharp.
fn striped_background(width: f32, height: f32) -> Vec<lumina::backend::buffers::QuadInstance> {
    use lumina::api::Color;
    use lumina::backend::buffers::QuadInstance;

    const STRIPE: f32 = 10.0;
    let count = (width / STRIPE).ceil() as usize;
    (0..count)
        .map(|i| {
            let dark = i % 2 == 0;
            QuadInstance::new()
                .at(i as f32 * STRIPE, 0.0)
                .size(STRIPE, height)
                .color(if dark {
                    Color::srgb(0.05, 0.05, 0.15)
                } else {
                    Color::srgb(0.95, 0.85, 0.2)
                })
        })
        .collect()
}

/// A 3x3 grid of frosted panels — the widget-gallery shape that first hit the
/// region cap.
fn nine_panels() -> Vec<BackdropRegion> {
    let mut regions = Vec::with_capacity(9);
    for row in 0..3 {
        for col in 0..3 {
            let x = 20.0 + col as f32 * 260.0;
            let y = 20.0 + row as f32 * 190.0;
            regions
                .push(BackdropRegion::frosted_glass(x, y, 240.0, 170.0).with_corner_radius(16.0));
        }
    }
    regions
}

/// Center pixel of the panel at grid slot `index`, as a byte offset into a
/// row-major RGBA readback.
fn panel_center_offset(index: usize, width: u32) -> usize {
    let (col, row) = (index % 3, index / 3);
    let x = (20.0 + col as f32 * 260.0 + 120.0) as u32;
    let y = (20.0 + row as f32 * 190.0 + 85.0) as u32;
    ((y * width + x) * 4) as usize
}

/// Nine glass panels against a four-region budget must still produce a frame.
/// Before backdrop budgeting this returned `TooManyBackdropRegions` before the
/// render pass was even set up, so the window came up black — no clear, no
/// content, one line on stderr per frame.
#[test]
#[ignore = "requires GPU backend"]
fn over_budget_backdrop_regions_still_render_a_frame() {
    use lumina::testing::CompositorTestHarness;

    let mut harness = pollster::block_on(CompositorTestHarness::with_backdrop_regions(800, 600, 4))
        .expect("create harness");

    let regions = nine_panels();
    assert!(
        regions.len() > harness.compositor().max_backdrop_regions().unwrap(),
        "test needs an over-budget scene"
    );

    harness.allow_dropped(
        Dropped::BackdropBlur,
        "nine panels against a four-region budget",
    );
    let pixels = harness
        .render_with_backdrop(
            &striped_background(800.0, 600.0),
            &regions,
            &[],
            wgpu::Color::BLACK,
        )
        .expect("an over-budget scene must still render");
    assert_eq!(
        harness
            .last_fidelity_report()
            .dropped(Dropped::BackdropBlur),
        5,
        "the five panels past the budget lose their blur, and the report says so"
    );

    // The striped background proves content drew: a frame that aborted before
    // its render pass leaves the target untouched (uniform), and one that
    // cleared but drew nothing leaves it uniformly black.
    let distinct: std::collections::HashSet<[u8; 4]> =
        pixels.as_chunks::<4>().0.iter().copied().collect();
    assert!(
        distinct.len() > 4,
        "frame has only {} distinct colors — content did not render",
        distinct.len()
    );
}

/// `set_max_backdrop_regions` must raise the *whole* capacity chain. It used to
/// recreate only the blur texture pool, leaving the material pipeline's uniform
/// allocator at its original size — so the next frame hit the identical
/// capacity error and the knob appeared to do nothing.
#[test]
#[ignore = "requires GPU backend"]
fn runtime_setter_raises_the_blur_budget_for_real() {
    use lumina::testing::CompositorTestHarness;

    let mut harness = pollster::block_on(CompositorTestHarness::with_backdrop_regions(800, 600, 4))
        .expect("create harness");

    let (width, _) = harness.dimensions();
    let background = striped_background(800.0, 600.0);
    let regions = nine_panels();
    let last = regions.len() - 1;

    harness.allow_dropped(
        Dropped::BackdropBlur,
        "nine panels against a four-region budget, before it is raised",
    );
    let before = harness
        .render_with_backdrop(&background, &regions, &[], wgpu::Color::BLACK)
        .expect("render at the narrow budget");
    assert_eq!(
        harness
            .last_fidelity_report()
            .dropped(Dropped::BackdropBlur),
        5
    );

    let device = harness.device().clone();
    harness
        .compositor_mut()
        .set_max_backdrop_regions(&device, regions.len())
        .expect("raise the budget");
    assert!(
        harness.compositor().max_backdrop_regions().unwrap() >= regions.len(),
        "reported capacity must cover the raised budget"
    );

    let after = harness
        .render_with_backdrop(&background, &regions, &[], wgpu::Color::BLACK)
        .expect("render at the raised budget");
    assert!(
        harness.last_fidelity_report().is_complete(),
        "every panel blurs at the raised budget: {}",
        harness.last_fidelity_report()
    );

    // The ninth panel was over budget before and blurred after, so its center
    // must change. The first four fit both budgets and must not.
    let over_budget = panel_center_offset(last, width);
    assert_ne!(
        before[over_budget..over_budget + 4],
        after[over_budget..over_budget + 4],
        "the ninth panel did not gain its blur — the runtime setter left the \
         material pipeline's region allocator behind"
    );

    let within_budget = panel_center_offset(0, width);
    assert_eq!(
        before[within_budget..within_budget + 4],
        after[within_budget..within_budget + 4],
        "panels that fit the original budget must render identically"
    );
}

/// Region capacity is clamped, not asserted: a caller asking for more than
/// `MAX_REGIONS_LIMIT` gets the limit rather than a panic out of the pool.
#[test]
#[ignore = "requires GPU backend"]
fn runtime_setter_clamps_instead_of_panicking() {
    use lumina::testing::CompositorTestHarness;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("create harness");
    let device = harness.device().clone();

    harness
        .compositor_mut()
        .set_max_backdrop_regions(&device, 10_000)
        .expect("clamped, not rejected");
    assert_eq!(
        harness.compositor().max_backdrop_regions(),
        Some(MAX_REGIONS_LIMIT)
    );

    harness
        .compositor_mut()
        .set_max_backdrop_regions(&device, 0)
        .expect("clamped, not rejected");
    assert_eq!(harness.compositor().max_backdrop_regions(), Some(1));
}

/// The clipped path — the one a view tree of glass cards renders through —
/// budgets its regions per stratum. Nine sibling cards at the same z merge into
/// a single stratum, so the trim happens inside it: the first four blur, the
/// rest keep their card and lose only the blur behind it.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_path_over_budget_trims_regions_not_the_frame() {
    use lumina::api::{Color, Quad};
    use lumina::backend::materials::Material;
    use lumina::layout::ClippedQuadGroup;
    use lumina::testing::CompositorTestHarness;

    fn group(quads: Vec<Quad>) -> ClippedQuadGroup {
        let mut g = ClippedQuadGroup::default();
        g.quads = quads;
        g
    }

    let mut harness = pollster::block_on(CompositorTestHarness::with_backdrop_regions(800, 600, 4))
        .expect("create harness");
    let (width, _) = harness.dimensions();

    // Stripes as z=0 content, then nine glass cards sharing z=1.
    let stripes: Vec<Quad> = (0..80)
        .map(|i| {
            Quad::new()
                .at(i as f32 * 10.0, 0.0)
                .z(0.0)
                .size(10.0, 600.0)
                .color(if i % 2 == 0 {
                    Color::srgb(0.05, 0.05, 0.15)
                } else {
                    Color::srgb(0.95, 0.85, 0.2)
                })
        })
        .collect();

    let cards: Vec<Quad> = (0..9)
        .map(|i| {
            let (col, row) = (i % 3, i / 3);
            Quad::new()
                .at(20.0 + col as f32 * 260.0, 20.0 + row as f32 * 190.0)
                .z(1.0)
                .size(240.0, 170.0)
                .corner_radius(16.0)
                .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light))
        })
        .collect();

    let groups = vec![group(stripes), group(cards)];

    harness.allow_dropped(
        Dropped::BackdropBlur,
        "nine cards against a four-region budget, before it is raised",
    );
    let before = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("an over-budget clipped scene must still render");
    assert_eq!(
        harness
            .last_fidelity_report()
            .dropped(Dropped::BackdropBlur),
        5
    );

    let device = harness.device().clone();
    harness
        .compositor_mut()
        .set_max_backdrop_regions(&device, 9)
        .expect("raise the budget");

    let after = harness
        .render_clipped_groups(&groups, wgpu::Color::BLACK)
        .expect("render at the raised budget");
    assert!(
        harness.last_fidelity_report().is_complete(),
        "every card blurs at the raised budget: {}",
        harness.last_fidelity_report()
    );

    let over_budget = panel_center_offset(8, width);
    assert_ne!(
        before[over_budget..over_budget + 4],
        after[over_budget..over_budget + 4],
        "the ninth card never gained its blur — the clipped path is not \
         budgeting per stratum"
    );

    let within_budget = panel_center_offset(0, width);
    assert_eq!(
        before[within_budget..within_budget + 4],
        after[within_budget..within_budget + 4],
        "cards that fit the original budget must render identically"
    );
}

/// A backdrop with `blur_radius(0.0)` and neutral material settings must act as
/// the pixel-sharp identity even under `BackdropConfig::default()`'s 0.5×
/// `capture_scale` (1 px alternating black/white stripes would collapse to flat
/// grey if downsampled to 0.5× before compositing).
#[test]
#[ignore = "requires GPU backend"]
fn zero_blur_radius_backdrop_is_pixel_sharp_identity() {
    use lumina::api::Color;
    use lumina::backend::buffers::QuadInstance;
    use lumina::testing::CompositorTestHarness;

    const W: u32 = 128;
    const H: u32 = 64;
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    // 1 px alternating black/white vertical stripes: any 0.5× bilinear capture
    // destroys every stripe into mid-grey.
    let stripes: Vec<QuadInstance> = (0..W)
        .step_by(2)
        .map(|x| {
            QuadInstance::new()
                .at(x as f32, 0.0)
                .size(1.0, H as f32)
                .color(Color::BLACK)
        })
        .collect();

    let cfg = BackdropConfig::default()
        .blur_radius(0.0)
        .vibrancy(1.0)
        .brightness(0.0)
        .noise_intensity(0.0);
    assert_eq!(
        cfg.capture_scale, 0.5,
        "test must exercise default 0.5 capture_scale"
    );

    let region = BackdropRegion::new(16.0, 8.0, 96.0, 48.0, cfg);
    let pixels = harness
        .render_with_backdrop(&stripes, &[region], &[], wgpu::Color::WHITE)
        .expect("render zero-blur backdrop");

    // Inside the backdrop region, alternating columns must remain crisp black
    // and white (no 0.5× resampling blur).
    for x in 24..104 {
        let px = crate::common::pixel_at(&pixels, x, 32, W).expect("in bounds");
        if x % 2 == 0 {
            assert!(
                px[0] < 16 && px[1] < 16 && px[2] < 16,
                "even column {x} inside blur(0) backdrop should stay black, got {px:?}"
            );
        } else {
            assert!(
                px[0] > 240 && px[1] > 240 && px[2] > 240,
                "odd column {x} inside blur(0) backdrop should stay white, got {px:?}"
            );
        }
    }
}

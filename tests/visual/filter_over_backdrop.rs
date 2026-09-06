//! Filter over backdrop — one isolation group carrying both a `FilterChain`
//! and backdrop-blur quads (a frosted card under `filter: blur()`), rendered
//! through the real clipped path (`render_clipped_quads` → the filter arm).
//!
//! The specified order (`LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md` §5.5,
//! `FILTER_OVER_BACKDROP_PLAN.md`): the backdrop resolves into the layer
//! first, then the chain runs over the layer — a blurred frosted card blurs
//! its frost, as CSS `backdrop-filter` resolves before an ancestor `filter`.

use lumina::api::{Color, Filter, FilterChain, Quad};
use lumina::backend::materials::Material;
use lumina::layout::{ClippedQuadGroup, FilterRegion};
use lumina::testing::CompositorTestHarness;

const W: u32 = 200;
const H: u32 = 150;
const CELL: f32 = 20.0;
/// The card's box `[x, y, w, h]`: centred, with room for the chain's halo.
const CARD: [f32; 4] = [50.0, 35.0, 100.0, 80.0];

/// A black-and-white checkerboard: displacement warps its grid lines and any
/// tint or blur shows unambiguously against pure black and white.
fn checkerboard() -> ClippedQuadGroup {
    let mut quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .z(0.0)
            .size(W as f32, H as f32)
            .color(Color::WHITE),
    ];
    let (cols, rows) = ((W as f32 / CELL) as u32, (H as f32 / CELL) as u32);
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 0 {
                quads.push(
                    Quad::new()
                        .at(c as f32 * CELL, r as f32 * CELL)
                        .z(0.0)
                        .size(CELL, CELL)
                        .color(Color::BLACK),
                );
            }
        }
    }
    ClippedQuadGroup {
        quads,
        ..Default::default()
    }
}

/// The card as one isolation group: a glass (backdrop-blur) quad, or an
/// opaque control with no backdrop, optionally under a filter chain.
fn card(chain: Option<FilterChain>, glass: bool) -> ClippedQuadGroup {
    let [x, y, w, h] = CARD;
    let quad = Quad::new().at(x, y).z(1.0).size(w, h).corner_radius(16.0);
    let quad = if glass {
        quad.with_material(Material::glass_clear())
    } else {
        quad.color(Color::srgb(0.85, 0.88, 0.95))
    };
    ClippedQuadGroup {
        filter: chain.map(|chain| FilterRegion {
            chain,
            bounds: CARD,
        }),
        quads: vec![quad],
        ..Default::default()
    }
}

fn blur() -> FilterChain {
    FilterChain::new(Filter::Blur(4.0))
}

/// A filtered layer that blurs its backdrop depends on the scene behind it,
/// which the layer cache key never sees — so it must never enter the cache:
/// no hit, and no miss either, on any frame. The same card without a
/// backdrop still caches (miss, then hit), proving the opt-out is specific.
#[test]
#[ignore = "requires GPU backend"]
fn filtered_backdrop_layer_never_enters_the_layer_cache() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");

    for frame in 1..=2 {
        harness
            .render_clipped_groups(
                &[checkerboard(), card(Some(blur()), true)],
                wgpu::Color::BLACK,
            )
            .expect("render");
        assert_eq!(
            harness.compositor_mut().take_layer_filter_cache_stats(),
            (0, 0),
            "frame {frame}: a backdrop-dependent layer must bypass the cache entirely"
        );
    }

    harness
        .render_clipped_groups(
            &[checkerboard(), card(Some(blur()), false)],
            wgpu::Color::BLACK,
        )
        .expect("render control");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (0, 1),
        "a backdrop-free filtered layer still misses on first sight"
    );
    harness
        .render_clipped_groups(
            &[checkerboard(), card(Some(blur()), false)],
            wgpu::Color::BLACK,
        )
        .expect("render control again");
    assert_eq!(
        harness.compositor_mut().take_layer_filter_cache_stats(),
        (1, 0),
        "…and hits on the unchanged next frame"
    );
}

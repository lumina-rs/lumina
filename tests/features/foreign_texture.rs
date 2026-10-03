//! A foreign texture is its view's image: on the clipped path every lumina-ui
//! app renders through, it is copied 1:1, clipped by its ancestors (rounded
//! ones included), painted under later siblings, and never served stale from
//! a layer cache.

use std::sync::Arc;

use lumina::api::{Color, Filter, Overflow, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;
use lumina::testing::GoldenTest;
use lumina::{ForeignTextureId, Radius};

use crate::common::pixel_at;

const W: u32 = 200;
const H: u32 = 160;
const BG: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.05,
    b: 0.08,
    a: 1.0,
};

/// The panel that clips the viewport with `Overflow::Hidden`.
const PANEL: [u32; 4] = [20, 20, 120, 100];
/// The viewport overflows the panel to the right and below.
const VIEWPORT: (u32, u32) = (160, 140);
/// A badge painted after the viewport, over it.
const BADGE: [u32; 4] = [60, 60, 30, 20];

/// Stands in for an external renderer: a texture it owns and fills.
struct Producer {
    texture: wgpu::Texture,
    view: Arc<wgpu::TextureView>,
}

impl Producer {
    fn new(device: &wgpu::Device, (width, height): (u32, u32)) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("foreign producer texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = Arc::new(texture.create_view(&wgpu::TextureViewDescriptor::default()));
        Self { texture, view }
    }

    /// Renders a frame: every texel from `texel(x, y)`.
    fn fill(&self, queue: &wgpu::Queue, texel: impl Fn(u32, u32) -> [u8; 4]) {
        let (width, height) = (self.texture.width(), self.texture.height());
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| texel(x, y))
            .collect();
        queue.write_texture(
            self.texture.as_image_copy(),
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            self.texture.size(),
        );
    }
}

/// Ramps in red and green locate every texel; the blue checker turns any
/// half-pixel misalignment into a blend no tolerance hides.
fn located_texel(x: u32, y: u32) -> [u8; 4] {
    let checker = if (x + y).is_multiple_of(2) { 230 } else { 30 };
    [(40 + x) as u8, (40 + y) as u8, checker, 255]
}

fn gpu() -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H)))
        .expect("Failed to create HeadlessContext")
}

fn absolute(rect: [u32; 4]) -> impl FnOnce(lumina::api::Style) -> lumina::api::Style {
    let [x, y, w, h] = rect.map(|v| v as f32);
    move |s| s.absolute().left(x).top(y).width(w).height(h)
}

/// The panel clipping a foreign viewport, with a badge over the viewport.
fn clipped_viewport(viewport: ForeignTextureId, corner_radius: f32) -> ViewTree {
    let (vw, vh) = VIEWPORT;
    let panel = View::new()
        .with_style(absolute(PANEL))
        .with_style(move |s| {
            s.overflow(Overflow::Hidden)
                .corner_radius(Radius::Px(corner_radius))
        })
        .child(
            View::new()
                .foreign_texture(viewport)
                .with_style(absolute([0, 0, vw, vh])),
        )
        .child(
            View::new()
                .with_style(absolute([
                    BADGE[0] - PANEL[0],
                    BADGE[1] - PANEL[1],
                    BADGE[2],
                    BADGE[3],
                ]))
                .with_style(|s| s.background(Color::WHITE)),
        );
    let root = View::new()
        .with_style(|s| s.width(W as f32).height(H as f32))
        .child(panel);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    tree
}

fn assert_near(pixels: &[u8], x: u32, y: u32, expected: [u8; 4], what: &str) {
    let got = pixel_at(pixels, x, y, W).expect("in bounds");
    let close = got.iter().zip(expected).all(|(&g, e)| g.abs_diff(e) <= 1);
    assert!(
        close,
        "{what} at ({x}, {y}): expected {expected:?}, got {got:?}"
    );
}

/// Every texel of `block` (screen space) shows the texel the viewport origin
/// `(PANEL[0], PANEL[1])` puts under it.
fn assert_texels_copied(pixels: &[u8], block: [u32; 4]) {
    let [bx, by, bw, bh] = block;
    for y in by..by + bh {
        for x in bx..bx + bw {
            let texel = located_texel(x - PANEL[0], y - PANEL[1]);
            assert_near(pixels, x, y, texel, "foreign texel");
        }
    }
}

fn background() -> [u8; 4] {
    // The clear colour is linear; the target stores it sRGB-encoded.
    let encode = |c: f64| {
        let c = c as f32;
        let e = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (e * 255.0).round() as u8
    };
    [encode(BG.r), encode(BG.g), encode(BG.b), 255]
}

#[test]
#[ignore = "requires GPU backend"]
fn a_foreign_texture_is_its_views_image_on_the_clipped_path() {
    let mut ctx = gpu();
    let producer = Producer::new(ctx.device(), VIEWPORT);
    producer.fill(ctx.queue(), located_texel);
    let viewport = ctx
        .register_foreign_texture(producer.view.clone())
        .expect("register");

    let tree = clipped_viewport(viewport, 0.0);
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");

    // Copied 1:1 inside the panel, clear of the badge.
    assert_texels_copied(&pixels, [40, 30, 16, 16]);
    assert_texels_copied(&pixels, [100, 90, 16, 16]);
    // The panel clips what overflows it.
    assert_near(&pixels, 150, 60, background(), "right of the panel");
    assert_near(&pixels, 60, 130, background(), "below the panel");
    // A later sibling paints over the foreign content.
    assert_near(
        &pixels,
        BADGE[0] + BADGE[2] / 2,
        BADGE[1] + BADGE[3] / 2,
        [255; 4],
        "badge",
    );

    let result = GoldenTest::from_env("tests/golden")
        .with_subdir("foreign_texture")
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info())
        .compare("clipped_viewport", &pixels, W, H)
        .expect("Golden comparison failed");
    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// A rounded `Overflow::Hidden` ancestor clips through an alpha mask. The
/// mask's pooled target stretches its content over a power-of-two texture,
/// which resamples every image inside — so this checks the clip, not a 1:1
/// copy.
#[test]
#[ignore = "requires GPU backend"]
fn a_rounded_ancestor_clips_a_foreign_texture() {
    let mut ctx = gpu();
    let producer = Producer::new(ctx.device(), VIEWPORT);
    producer.fill(ctx.queue(), located_texel);
    let viewport = ctx
        .register_foreign_texture(producer.view.clone())
        .expect("register");

    let tree = clipped_viewport(viewport, 16.0);
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");

    assert_near(
        &pixels,
        PANEL[0] + 1,
        PANEL[1] + 1,
        background(),
        "rounded corner",
    );
    assert_near(&pixels, 150, 60, background(), "right of the panel");
    assert_near(&pixels, 60, 130, background(), "below the panel");
    let [r, g, ..] = pixel_at(&pixels, 48, 38, W).expect("in bounds");
    let [want_r, want_g, ..] = located_texel(48 - PANEL[0], 38 - PANEL[1]);
    assert!(
        r.abs_diff(want_r) <= 2 && g.abs_diff(want_g) <= 2,
        "inside the rounded panel shows the texture: expected ~({want_r}, {want_g}), got ({r}, {g})"
    );
    assert_near(
        &pixels,
        BADGE[0] + BADGE[2] / 2,
        BADGE[1] + BADGE[3] / 2,
        [255; 4],
        "badge",
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn the_unclipped_path_draws_the_same_image() {
    let mut ctx = gpu();
    let producer = Producer::new(ctx.device(), VIEWPORT);
    producer.fill(ctx.queue(), located_texel);
    let viewport = ctx
        .register_foreign_texture(producer.view.clone())
        .expect("register");

    let tree = clipped_viewport(viewport, 0.0);
    let pixels = ctx.render_view_tree(&tree, BG).expect("render");

    assert_texels_copied(&pixels, [40, 30, 16, 16]);
    assert_near(
        &pixels,
        BADGE[0] + BADGE[2] / 2,
        BADGE[1] + BADGE[3] / 2,
        [255; 4],
        "badge",
    );
}

/// A filtered subtree's layer is cached while its quads stay the same; one
/// holding a foreign texture must show what the producer drew this frame.
#[test]
#[ignore = "requires GPU backend"]
fn a_filtered_foreign_texture_shows_each_frames_pixels() {
    let mut ctx = gpu();
    let producer = Producer::new(ctx.device(), (80, 60));
    let viewport = ctx
        .register_foreign_texture(producer.view.clone())
        .expect("register");

    let dimmed = View::new()
        .with_style(absolute([20, 20, 80, 60]))
        .with_style(|s| s.filter(Filter::Brightness(0.5)))
        .child(
            View::new()
                .foreign_texture(viewport)
                .with_style(absolute([0, 0, 80, 60])),
        );
    let root = View::new()
        .with_style(|s| s.width(W as f32).height(H as f32))
        .child(dimmed);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");

    producer.fill(ctx.queue(), |_, _| [255, 0, 0, 255]);
    let first = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    let [r, g, ..] = pixel_at(&first, 60, 50, W).expect("in bounds");
    assert!(
        r > 100 && g < 20,
        "first frame is the producer's red, got {r}, {g}"
    );

    producer.fill(ctx.queue(), |_, _| [0, 255, 0, 255]);
    let second = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    let [r, g, ..] = pixel_at(&second, 60, 50, W).expect("in bounds");
    assert!(
        g > 100 && r < 20,
        "second frame is the producer's green, not the first frame's cached layer; got {r}, {g}"
    );
}

/// After a resize the producer recreates its texture; the same id, in the same
/// unchanged tree, shows the new one.
#[test]
#[ignore = "requires GPU backend"]
fn an_updated_foreign_texture_replaces_the_image_in_place() {
    let mut ctx = gpu();
    let before = Producer::new(ctx.device(), (16, 16));
    before.fill(ctx.queue(), |_, _| [255, 0, 0, 255]);
    let viewport = ctx
        .register_foreign_texture(before.view.clone())
        .expect("register");

    let root = View::new()
        .with_style(|s| s.width(W as f32).height(H as f32))
        .child(
            View::new()
                .foreign_texture(viewport)
                .with_style(absolute([20, 20, 32, 32])),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");

    let red = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    assert_near(&red, 36, 36, [255, 0, 0, 255], "the first texture");

    let after = Producer::new(ctx.device(), (8, 8));
    after.fill(ctx.queue(), |_, _| [0, 0, 255, 255]);
    ctx.update_foreign_texture(viewport, after.view.clone())
        .expect("update");

    let blue = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    assert_near(
        &blue,
        36,
        36,
        [0, 0, 255, 255],
        "the replacement, stretched to the box",
    );
}

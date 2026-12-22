//! A compositor builds each pipeline the first time a frame needs it, so what
//! it prewarms decides only when that cost is paid: a frame that builds its
//! pipelines draws what the same frame draws with them prewarmed.

use lumina::api::{Color, Quad};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::HeadlessConfig;
use lumina::backend::materials::Material;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm, FeedbackConfig};
use lumina::layout::ClippedQuadGroup;
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{ColorScheme, GlassVariant, Pipeline, PipelineSet};

const W: u32 = 160;
const H: u32 = 120;
const CELL: u32 = 20;

/// The top-left corners of a checkerboard's white cells, `CELL` px a side:
/// edges for every blur to soften.
fn white_cells() -> impl Iterator<Item = (f32, f32)> {
    (0..H / CELL)
        .flat_map(|row| (0..W / CELL).map(move |col| (row, col)))
        .filter(|(row, col)| (row + col) % 2 == 0)
        .map(|(row, col)| ((col * CELL) as f32, (row * CELL) as f32))
}

fn checkerboard() -> Vec<QuadInstance> {
    white_cells()
        .map(|(x, y)| {
            QuadInstance::new()
                .at(x, y)
                .size(CELL as f32, CELL as f32)
                .color(Color::WHITE)
        })
        .collect()
}

fn harness(prewarm: PipelineSet) -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::with_config(
        HeadlessConfig::new(W, H).prewarm(prewarm),
    ))
    .expect("harness")
}

fn assert_same(name: &str, prewarmed: &[u8], first_use: &[u8]) {
    compare_renders(name, prewarmed, first_use, W, H, Fuzz::EXACT)
        .unwrap_or_else(|mismatch| panic!("built in its first frame, {mismatch}"));
}

/// A region of each algorithm draws the same whether its frame builds the
/// pipelines or they were prewarmed, and the frame builds the material
/// pipeline and the blurs the algorithm can be drawn with, no other.
#[test]
#[ignore = "requires GPU backend"]
fn each_blur_algorithm_draws_the_same_built_in_its_first_frame() {
    let kawase_and_dual = [Pipeline::Kawase, Pipeline::DualFilter];
    for (algorithm, built, unbuilt) in [
        (
            BlurAlgorithm::Gaussian,
            &[Pipeline::Blur][..],
            &kawase_and_dual[..],
        ),
        (BlurAlgorithm::Kawase, &kawase_and_dual, &[Pipeline::Blur]),
        (
            BlurAlgorithm::DualFilter,
            &kawase_and_dual,
            &[Pipeline::Blur],
        ),
    ] {
        let config = BackdropConfig::default()
            .blur_radius(12.0)
            .algorithm(algorithm);
        let regions = [BackdropRegion::new(30.0, 20.0, 100.0, 80.0, config)];
        let render = |harness: &mut CompositorTestHarness| {
            harness
                .render_with_backdrop(&checkerboard(), &regions, &[], wgpu::Color::BLACK)
                .expect("frame renders")
        };

        let mut first_use = harness(PipelineSet::minimal());
        let unwarmed = first_use.compositor().initialized_pipelines();
        assert!(!unwarmed.contains(Pipeline::Material), "{unwarmed:?}");
        let drawn = render(&mut first_use);
        let prewarmed = render(&mut harness(PipelineSet::all()));
        assert_same(
            &format!("pipelines_on_first_use/{algorithm:?}"),
            &prewarmed,
            &drawn,
        );

        let initialized = first_use.compositor().initialized_pipelines();
        for pipeline in [Pipeline::Material].iter().chain(built) {
            assert!(
                initialized.contains(*pipeline),
                "a {algorithm:?} region built no {pipeline:?}"
            );
        }
        for pipeline in unbuilt {
            assert!(
                !initialized.contains(*pipeline),
                "a {algorithm:?} region built {pipeline:?}, which it never draws with"
            );
        }
    }
}

/// The clipped path (view trees, clipped groups) builds what a glass panel
/// draws with in its first frame as well.
#[test]
#[ignore = "requires GPU backend"]
fn a_clipped_glass_panel_draws_the_same_built_in_its_first_frame() {
    let background = white_cells()
        .map(|(x, y)| {
            Quad::new()
                .at(x, y)
                .size(CELL as f32, CELL as f32)
                .color(Color::WHITE)
        })
        .collect();
    let glass = Quad::new()
        .at(30.0, 20.0)
        .z(1.0)
        .size(100.0, 80.0)
        .corner_radius(12.0)
        .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light));
    let mut bg_group = ClippedQuadGroup::default();
    bg_group.quads = background;
    let mut glass_group = ClippedQuadGroup::default();
    glass_group.quads = vec![glass];
    let groups = [bg_group, glass_group];
    let render = |harness: &mut CompositorTestHarness| {
        harness
            .render_clipped_groups(&groups, wgpu::Color::BLACK)
            .expect("frame renders")
    };

    let mut first_use = harness(PipelineSet::minimal());
    let drawn = render(&mut first_use);
    let prewarmed = render(&mut harness(PipelineSet::all()));
    assert_same("pipelines_on_first_use/clipped_glass", &prewarmed, &drawn);
    assert!(
        first_use
            .compositor()
            .initialized_pipelines()
            .contains(Pipeline::Material)
    );
}

/// Enabling feedback builds its pipeline and buffers on a compositor built
/// without them.
#[test]
#[ignore = "requires GPU backend"]
fn enabling_feedback_builds_its_pipeline() {
    let mut harness = harness(PipelineSet::minimal());
    harness
        .enable_feedback(FeedbackConfig::default())
        .expect("feedback enables");
    assert!(
        harness
            .compositor()
            .initialized_pipelines()
            .contains(Pipeline::Feedback)
    );
}

#[cfg(feature = "text")]
mod text {
    use super::{H, W};
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::{Compositor, Pipeline, PipelineSet};

    fn text_context() -> HeadlessContext {
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H).with_text()))
            .expect("context")
    }

    /// The text API draws plain glyphs, so a compositor built with it has
    /// the plain text pipeline whatever it prewarms.
    #[test]
    #[ignore = "requires GPU backend"]
    fn the_text_api_builds_the_plain_text_pipeline() {
        let initialized = text_context().compositor().initialized_pipelines();
        assert!(initialized.contains(Pipeline::Text), "{initialized:?}");
    }

    /// [`Compositor::render_text`] draws a caller's glyphs on a compositor
    /// without the text API, building the text pipeline it lacks.
    #[test]
    #[ignore = "requires GPU backend"]
    fn render_text_builds_the_text_pipeline() {
        let mut ctx = text_context();
        let (device, queue, format) = (ctx.device_arc(), ctx.queue_arc(), ctx.format());
        let instances = {
            let (renderer, atlas) = ctx.compositor_mut().text_resources_mut().expect("text");
            let buffer = renderer.create_buffer("glyphs", 16.0, 20.0);
            renderer.prepare_buffer(&buffer, atlas, &queue, [10.0, 10.0], [1.0; 4])
        };
        let atlas_view = ctx
            .compositor_mut()
            .glyph_atlas_mut()
            .expect("atlas")
            .texture_view()
            .clone();

        let mut bare = Compositor::builder()
            .size(W, H)
            .prewarm(PipelineSet::minimal())
            .build(device.clone(), queue.clone(), format)
            .expect("compositor");
        assert!(!bare.initialized_pipelines().contains(Pipeline::Text));

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glyph instances"),
            size: std::mem::size_of_val(instances.as_slice()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render_text target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        bare.render_text(
            &mut encoder,
            &device,
            &queue,
            &view,
            &atlas_view,
            &buffer,
            &instances,
            None,
        )
        .expect("the glyphs draw");
        queue.submit([encoder.finish()]);
        assert!(bare.initialized_pipelines().contains(Pipeline::Text));
    }
}

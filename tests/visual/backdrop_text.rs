//! Text in frames with backdrop blur, on the auto-backdrop path and the
//! explicit-region path: text beside the glass draws as it does with no
//! glass at all, text beneath the glass shows through its frost, and text
//! above the glass draws crisp on top.

use crate::clipped_backdrop::{Rounded, assert_same_where, steepest_step};
use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::Frame;
use crate::common::pixel_luminance;
use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::PipelineSet;
use lumina::backend::readback::TextureReadback;
use lumina::compositor::{
    AutoBackdropRequest, BackdropRegion, Compositor, InstanceBackdropRequest,
    InstanceRenderRequest, RenderRequest,
};
use lumina::{ColorScheme, GlassVariant, Material, Quad, Radius, Style};

const W: u32 = 500;
const H: u32 = 400;

/// The glass panel, over the right of the text column.
const PANEL: Rounded = Rounded {
    x: 150.0,
    y: 60.0,
    width: 300.0,
    height: 250.0,
    radius: 24.0,
};

/// A compositor with text, rendering into an offscreen target it reads back.
struct Scene {
    ctx: HeadlessContext,
    compositor: Compositor,
    texture: wgpu::Texture,
    readback: TextureReadback,
}

/// One line of text: what it says, its top-left, size, colour and z.
struct Line(&'static str, (f32, f32), f32, Color, f32);

impl Scene {
    fn new() -> Self {
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H)))
            .expect("headless context");
        let compositor = Compositor::builder()
            .size(W, H)
            .scale(1.0)
            .prewarm(PipelineSet::standard())
            .with_text()
            .max_backdrop_regions(4)
            .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
            .expect("compositor");
        let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("Backdrop Text Target"),
            size: wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ctx.format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let readback = TextureReadback::new(ctx.device(), W, H).expect("readback");
        Self {
            ctx,
            compositor,
            texture,
            readback,
        }
    }

    fn queue(&mut self, lines: &[Line]) {
        for &Line(text, (x, y), size, color, z) in lines {
            self.compositor
                .text(text)
                .at(x, y)
                .size(size)
                .color(color)
                .z(z)
                .queue();
        }
    }

    /// Queues `lines`, encodes one frame with `draw`, and reads it back.
    fn frame(
        &mut self,
        lines: &[Line],
        draw: impl FnOnce(
            &mut Compositor,
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
        ),
    ) -> Frame {
        self.queue(lines);
        let view = self
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let (device, queue) = (self.ctx.device(), self.ctx.queue());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Backdrop Text Encoder"),
        });
        draw(&mut self.compositor, device, queue, &mut encoder, &view);
        self.readback
            .copy_texture_to_buffer(&mut encoder, &self.texture);
        queue.submit([encoder.finish()]);
        let pixels = self
            .readback
            .read_pixels_blocking(device)
            .expect("read back");
        Frame::new(pixels, W, H)
    }
}

/// The dark field's colour as the frame's clear, which the field covers.
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.1,
    g: 0.12,
    b: 0.18,
    a: 1.0,
};

fn field() -> Quad {
    Quad::new()
        .at(0.0, 0.0)
        .size(W as f32, H as f32)
        .color(Color::srgb(0.1, 0.12, 0.18))
}

/// How many pixels in `xs × ys` are brighter than the field could be.
fn bright_pixels(frame: &Frame, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> usize {
    ys.flat_map(|y| xs.clone().map(move |x| (x, y)))
        .filter(|&(x, y)| pixel_luminance(frame.at(x, y)) > 0.25)
        .count()
}

/// Every pixel where `a` and `b` differ by more than two levels.
fn differing(a: &Frame, b: &Frame) -> Vec<(u32, u32)> {
    a.coordinates()
        .filter(|&(x, y)| {
            a.at(x, y)
                .iter()
                .zip(b.at(x, y))
                .any(|(p, q)| p.abs_diff(q) > 2)
        })
        .collect()
}

/// Text on a frame with no glass draws: every line lights its row.
#[test]
#[ignore = "requires GPU backend"]
fn text_draws_on_a_frame_without_glass() {
    let mut scene = Scene::new();
    let frame = scene.frame(
        &[
            Line(
                "Text Without Backdrop",
                (20.0, 40.0),
                24.0,
                Color::WHITE,
                0.0,
            ),
            Line(
                "The quick brown fox jumps over the lazy dog.",
                (20.0, 100.0),
                20.0,
                Color::srgb(0.95, 0.90, 0.80),
                0.0,
            ),
            Line(
                "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
                (20.0, 150.0),
                20.0,
                Color::srgb(0.8, 0.9, 1.0),
                0.0,
            ),
            Line(
                "0123456789",
                (20.0, 200.0),
                20.0,
                Color::srgb(0.9, 0.8, 0.7),
                0.0,
            ),
        ],
        |compositor, device, queue, encoder, view| {
            compositor
                .render(
                    device,
                    queue,
                    RenderRequest::new(encoder, view, &[field()], CLEAR, 0.0),
                )
                .expect("render");
        },
    );
    frame.capture("backdrop_text/text_without_backdrop");

    for (row, ys) in [(1, 35..65), (2, 95..120), (3, 145..170), (4, 195..220)] {
        let lit = bright_pixels(&frame, 20..400, ys);
        assert!(lit > 50, "row {row} draws no text: {lit} bright pixels");
    }
}

/// The text behind the glass in the auto-backdrop scene, at z 0.
fn body_text() -> Vec<Line> {
    vec![
        Line(
            "Text Behind Glass (z=0)",
            (20.0, 40.0),
            24.0,
            Color::WHITE,
            0.0,
        ),
        Line(
            "The quick brown fox jumps over the lazy dog.",
            (20.0, 100.0),
            20.0,
            Color::srgb(0.95, 0.90, 0.80),
            0.0,
        ),
        Line(
            "Pack my box with five dozen liquor jugs.",
            (20.0, 150.0),
            20.0,
            Color::srgb(0.80, 0.90, 0.95),
            0.0,
        ),
        Line(
            "How vexingly quick daft zebras jump!",
            (20.0, 200.0),
            20.0,
            Color::srgb(0.95, 0.85, 0.90),
            0.0,
        ),
        Line(
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            (20.0, 280.0),
            20.0,
            Color::srgb(0.9, 0.7, 0.5),
            0.0,
        ),
        Line(
            "0123456789 !@#$%^&*()",
            (20.0, 320.0),
            20.0,
            Color::srgb(0.5, 0.7, 0.9),
            0.0,
        ),
    ]
}

/// The line drawn over the glass, at z 10: pale yellow, which nothing else
/// in the scene is.
fn front() -> Line {
    Line(
        "Text In Front (z=10)",
        (240.0, 245.0),
        16.0,
        Color::srgb(1.0, 1.0, 0.5),
        10.0,
    )
}

/// The rows the front line's glyphs occupy.
const FRONT_ROWS: std::ops::Range<u32> = 241..266;

/// The most, in levels, frosted text changes between neighbouring pixels:
/// through Regular glass it measures 7, where a glyph drawn crisp over the
/// glass steps by well over a hundred.
const FROSTED_TEXT_STEP: u8 = 24;

/// Text beside the glass draws as usual, text beneath it shows through the
/// frost (blurred: it changes the panel without a sharp edge anywhere), and
/// text above the glass draws crisp: everything it changes lies in its own
/// rows, and its glyphs reach their own colour.
#[test]
#[ignore = "requires GPU backend"]
fn text_shows_through_glass_and_draws_crisp_above_it() {
    let mut scene = Scene::new();
    let auto = |scene: &mut Scene, lines: &[Line]| {
        scene.frame(lines, |compositor, device, queue, encoder, view| {
            let glass = Quad::new()
                .at(PANEL.x, PANEL.y)
                .size(PANEL.width, PANEL.height)
                .z(1.0)
                .with_style(
                    Style::new()
                        .background(Color::WHITE.with_alpha(0.1))
                        .corner_radius(Radius::Px(PANEL.radius))
                        .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Light)),
                );
            compositor
                .render_with_auto_backdrop(
                    device,
                    queue,
                    AutoBackdropRequest {
                        encoder,
                        output: view,
                        quads: &[field(), glass],
                        clear_color: CLEAR,
                        time: 0.0,
                        texture: None,
                        textures: None,
                        cursor: None,
                    },
                )
                .expect("render");
        })
    };
    let mut all = body_text();
    all.push(front());
    let full = auto(&mut scene, &all);
    full.capture("backdrop_text/text_with_backdrop");
    let body = auto(&mut scene, &body_text());
    let glass_only = auto(&mut scene, &[]);

    let beside = bright_pixels(&full, 20..140, 35..65);
    assert!(
        beside > 30,
        "text beside the glass draws: {beside} bright pixels"
    );

    let deep_in_panel = |x, y| PANEL.distance(x, y) < -CLEAR_OF_EDGE;
    let through = differing(&body, &glass_only)
        .into_iter()
        .filter(|&(x, y)| deep_in_panel(x, y))
        .count();
    assert!(
        through > 50,
        "the text beneath the glass shows through it: only {through} panel pixels change"
    );
    let step = steepest_step(&body, PANEL, CLEAR_OF_EDGE);
    assert!(
        step <= FROSTED_TEXT_STEP,
        "the text beneath the glass is frosted, but steps by {step} levels between \
         neighbours inside the panel"
    );

    let front = differing(&full, &body);
    let stray: Vec<_> = front
        .iter()
        .filter(|(_, y)| !FRONT_ROWS.contains(y))
        .collect();
    assert!(
        !front.is_empty() && stray.is_empty(),
        "the line above the glass changes {} pixels, {} of them outside its rows, first {:?}",
        front.len(),
        stray.len(),
        stray.first()
    );
    let own_colour = front
        .iter()
        .filter(|&&(x, y)| {
            let [r, g, b, _] = full.at(x, y);
            r >= 250 && g >= 250 && b <= 190
        })
        .count();
    assert!(
        own_colour > 20,
        "the line above the glass draws in its own colour: {own_colour} pixels reach it"
    );
}

/// The explicit-region path: text beside the glass draws, and everywhere
/// outside the panel the frame is the one drawn with no backdrop at all;
/// text beneath the frost still shows through it.
#[test]
#[ignore = "requires GPU backend"]
fn text_survives_the_explicit_backdrop_path() {
    let lines = || {
        let mut lines = body_text();
        lines.truncate(4);
        lines[0].0 = "Text Behind Glass";
        lines
    };
    let mut scene = Scene::new();
    let render = |scene: &mut Scene, lines: &[Line], with_glass: bool| {
        scene.frame(lines, |compositor, device, queue, encoder, view| {
            let background = [field().to_instance(&mut *compositor)];
            let panel = [Quad::new()
                .at(PANEL.x, PANEL.y)
                .size(PANEL.width, PANEL.height)
                .z(1.0)
                .with_style(
                    Style::new()
                        .background(Color::srgba(1.0, 1.0, 1.0, 0.1))
                        .corner_radius(Radius::Px(PANEL.radius)),
                )
                .to_instance(&mut *compositor)];
            let regions =
                [
                    BackdropRegion::frosted_glass(PANEL.x, PANEL.y, PANEL.width, PANEL.height)
                        .with_corner_radius(PANEL.radius),
                ];
            compositor
                .render_instances(
                    device,
                    queue,
                    InstanceRenderRequest {
                        encoder,
                        output: view,
                        instances: &background,
                        clear_color: CLEAR,
                        time: 0.0,
                        damage: None,
                        texture: None,
                        textures: None,
                        backdrop: with_glass.then_some(InstanceBackdropRequest {
                            regions: &regions,
                            foreground: &panel,
                        }),
                    },
                )
                .expect("render");
        })
    };
    let glass = render(&mut scene, &lines(), true);
    glass.capture("backdrop_text/text_with_explicit_backdrop");
    let plain = render(&mut scene, &lines(), false);
    let glass_only = render(&mut scene, &[], true);

    let beside = bright_pixels(&glass, 20..140, 35..65);
    assert!(
        beside > 30,
        "text beside the glass draws: {beside} bright pixels"
    );
    let through = differing(&glass, &glass_only)
        .into_iter()
        .filter(|&(x, y)| PANEL.distance(x, y) < -CLEAR_OF_EDGE)
        .count();
    assert!(
        through > 50,
        "the text beneath the glass shows through it: only {through} panel pixels change"
    );
    assert_same_where(
        &glass,
        &plain,
        |x, y| PANEL.distance(x, y) > CLEAR_OF_EDGE,
        "outside the panel, against the frame with no backdrop",
    );
}

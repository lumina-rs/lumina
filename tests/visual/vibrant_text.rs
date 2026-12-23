//! Vibrant (backdrop-adaptive) text: it draws in its config's primary colour
//! over a dark backdrop and its secondary over a light one.
//!
//! Each scene is predicted from simpler renders in the same run: the backdrop
//! drawn alone, and the text drawn plain, whose coverage the vibrant shader
//! reads too (`common::coverage`). [`ink`] copies the shader's choice of colour
//! from the backdrop's luminance, over every luminance the GPU's read of the
//! backdrop can give ([`luminances_read`]), so every pixel is predicted to
//! within a level of rounding on any GPU; the scenes go to review
//! (`lumina::testing::capture`).
//!
//! The vibrant pipeline is not prewarmed here: it is created on first use, and
//! these renders are also the check that first use works.

use crate::common::coverage::Coverage;
use crate::common::filter::srgb_read_error;
use crate::common::frame::{Frame, over, srgb_byte};
use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::compositor::{Compositor, RenderRequest};
use lumina::{Quad, VibrantTextConfig};

/// A prediction from a backdrop read back through 8 bits rounds once more
/// than the GPU's single blend, so a pixel lands a level either side. The
/// coverage's own rounding is in the predicted range ([`across`]).
const ROUNDING: u8 = 1;

/// The shader discards a glyph's pixels below this coverage.
const DISCARDED: f32 = 0.01;

const LIGHT: Color = Color::rgb(230, 230, 230);
const DARK: Color = Color::rgb(38, 38, 38);

/// The luminance vibrant_text.wgsl computes from a backdrop's linear colour.
fn luminance_of(colour: [f32; 3]) -> f32 {
    0.2126 * colour[0] + 0.7152 * colour[1] + 0.0722 * colour[2]
}

/// The lowest and highest luminance the shader can compute over a backdrop
/// of linear colour `behind`: it samples the backdrop's bytes, each channel
/// to within [`srgb_read_error`] of its byte's decode.
fn luminances_read(behind: [f32; 3]) -> (f32, f32) {
    let error = luminance_of(behind.map(|c| srgb_read_error(srgb_byte(c))));
    (luminance_of(behind) - error, luminance_of(behind) + error)
}

/// What the vibrant shader draws over a flat backdrop it reads at `luminance`:
/// its ink, and the alpha a fully covered pixel takes, its contrast boost
/// included (vibrant_text.wgsl's `vibrant_fragment`).
fn ink(config: &VibrantTextConfig, luminance: f32) -> ([f32; 3], f32) {
    let mid = (config.lum_min + config.lum_max) * 0.5;
    let half_range = (config.lum_max - config.lum_min).max(0.0) * 0.5;
    let toward_secondary = if half_range <= 1e-6 {
        if luminance >= mid { 1.0 } else { 0.0 }
    } else {
        let t = ((luminance - (mid - half_range)) / (2.0 * half_range)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let [r, g, b, a] = [0, 1, 2, 3].map(|i| {
        let (primary, secondary) = (config.primary_color[i], config.secondary_color[i]);
        primary + (secondary - primary) * toward_secondary
    });
    let side_span = if luminance < mid {
        mid.max(1e-4)
    } else {
        (1.0 - mid).max(1e-4)
    };
    let mid_proximity = (1.0 - (luminance - mid).abs() / side_span).clamp(0.0, 1.0);
    let boost = 1.0 + config.contrast_boost * mid_proximity;
    ([r, g, b], a * boost)
}

/// The range of pixels text leaves, lowest and highest per channel, where
/// its coverage is `c` read to within `slack` and `pixel` is what coverage
/// leaves: monotone in coverage, so the ends of `c ± slack` bound it. Where a
/// boost drives the ink toward black, a near-black byte is a fraction of the
/// coverage's own level, and a single coverage would miss by several.
fn across(c: f32, slack: f32, pixel: impl Fn(f32) -> [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let (low, high) = (pixel((c - slack).max(0.0)), pixel((c + slack).min(1.0)));
    (
        [0, 1, 2].map(|i| low[i].min(high[i])),
        [0, 1, 2].map(|i| low[i].max(high[i])),
    )
}

/// The pixels vibrant text of coverage `c`, read to within `slack`, leaves
/// over `behind`; `None` where the coverage is too near the discard threshold
/// for a readback to tell which side of it the shader saw.
fn vibrant_over(
    config: &VibrantTextConfig,
    behind: [f32; 3],
    c: f32,
    slack: f32,
) -> Option<([f32; 3], [f32; 3])> {
    if (c - DISCARDED).abs() < 0.002 {
        return None;
    }
    if c < DISCARDED {
        return Some((behind, behind));
    }
    let pixels = |read| {
        let (colour, alpha) = ink(config, read);
        across(c, slack, |c| over(behind, colour, (c * alpha).min(1.0)))
    };
    // Across a read this narrow the ink moves monotonically between the
    // shader's breakpoints (its clamps at `lum_min` and `lum_max`, and the
    // boost's peak at `mid`), so those and the read's ends bound it.
    let mid = (config.lum_min + config.lum_max) * 0.5;
    let (dimmest, brightest) = luminances_read(behind);
    let reads = [brightest, config.lum_min, config.lum_max, mid]
        .map(|read: f32| read.clamp(dimmest, brightest));
    Some(
        reads
            .into_iter()
            .fold(pixels(dimmest), |(low, high), read| {
                let (low_at, high_at) = pixels(read);
                (
                    [0, 1, 2].map(|i| low[i].min(low_at[i])),
                    [0, 1, 2].map(|i| high[i].max(high_at[i])),
                )
            }),
    )
}

#[derive(Clone, Copy)]
struct Line {
    text: &'static str,
    y: f32,
    size: f32,
    ink: VibrantTextConfig,
}

impl Line {
    /// The pixels this line's text of coverage `c`, read to within `slack`,
    /// leaves over `behind`.
    fn over(&self, behind: [f32; 3], c: f32, slack: f32) -> Option<([f32; 3], [f32; 3])> {
        vibrant_over(&self.ink, behind, c, slack)
    }
}

/// The line among `lines` that owns row `y`: each owns the rows from just
/// above its own y to just above the next line's.
fn owner(lines: &[Line], y: u32) -> usize {
    lines
        .iter()
        .rposition(|line| y as f32 >= line.y - 4.0)
        .unwrap_or(0)
}

/// A compositor drawing through `Compositor::render`, the flat path.
struct Scene {
    ctx: HeadlessContext,
    compositor: Compositor,
    width: u32,
    height: u32,
}

impl Scene {
    fn new(width: u32, height: u32) -> Self {
        let mut ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(width, height)
                .with_text()
                .bundled_fonts_only(),
        ))
        .expect("headless context");
        crate::common::frame::blend_text_coverage_as_it_is(ctx.compositor_mut());
        let mut compositor = Compositor::builder()
            .size(width, height)
            .scale(1.0)
            .with_text()
            .bundled_fonts_only()
            .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
            .expect("compositor");
        crate::common::frame::blend_text_coverage_as_it_is(&mut compositor);
        Self {
            ctx,
            compositor,
            width,
            height,
        }
    }

    /// Draws `lines` from `x`, each in `ink` or, given none, its own, over
    /// `background` on `clear`.
    fn render(
        &mut self,
        background: &[Quad],
        clear: Color,
        lines: &[Line],
        x: f32,
        ink: Option<Color>,
    ) -> Frame {
        for line in lines {
            let text = self
                .compositor
                .text(line.text)
                .at(x, line.y)
                .size(line.size);
            match ink {
                Some(colour) => text.color(colour).queue(),
                None => text.vibrant(line.ink).queue(),
            }
        }
        let (width, height) = (self.width, self.height);
        let texture = self.ctx.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("vibrant text test target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.ctx.format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder =
            self.ctx
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("vibrant text test"),
                });
        let clear = wgpu::Color {
            r: f64::from(clear.linear_r()),
            g: f64::from(clear.linear_g()),
            b: f64::from(clear.linear_b()),
            a: 1.0,
        };
        self.compositor
            .render(
                self.ctx.device(),
                self.ctx.queue(),
                RenderRequest::new(&mut encoder, &view, background, clear, 0.0),
            )
            .expect("frame renders");
        let readback =
            lumina::backend::readback::TextureReadback::new(self.ctx.device(), width, height)
                .expect("readback");
        let mut copy = self
            .ctx
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vibrant text readback"),
            });
        readback.copy_texture_to_buffer(&mut copy, &texture);
        self.ctx.queue().submit([encoder.finish(), copy.finish()]);
        let pixels = readback
            .read_pixels_blocking(self.ctx.device())
            .expect("readback");
        Frame::new(pixels, width, height)
    }

    /// Draws `lines` from `x` over `background` and checks every pixel: the
    /// backdrop alone where no line has ink, the ink of the line owning its
    /// row over the backdrop where one does, and a fully covered pixel of
    /// each line over a light stripe and over a dark one.
    fn assert_lines(&mut self, name: &str, background: &[Quad], lines: &[Line], x: f32) {
        let frame = self.render(background, Color::BLACK, lines, x, None);
        frame.capture(name);
        let behind = self.render(background, Color::BLACK, &[], x, None);
        let c = Coverage::new(
            self.render(&[], Color::BLACK, lines, x, Some(Color::WHITE)),
            self.render(&[], Color::WHITE, lines, x, Some(Color::BLACK)),
        );
        frame.assert_stores_between(ROUNDING, name, |px, py| {
            let coverage = c.at(i64::from(px), i64::from(py));
            lines[owner(lines, py)].over(
                behind.linear(px, py),
                coverage,
                c.slack(px.into(), py.into()),
            )
        });

        for (index, line) in lines.iter().enumerate() {
            for (shade, backdrop) in [("light", LIGHT), ("dark", DARK)] {
                let full = frame.coordinates().any(|(px, py)| {
                    owner(lines, py) == index
                        && c.at(i64::from(px), i64::from(py)) > 0.99
                        && behind.linear(px, py)
                            == [
                                backdrop.linear_r(),
                                backdrop.linear_g(),
                                backdrop.linear_b(),
                            ]
                });
                assert!(
                    full,
                    "{name}: \"{}\" fully covers a pixel over a {shade} stripe",
                    line.text
                );
            }
        }
    }
}

/// Eight stripes, light and dark in turn, across the frame.
fn stripes(width: f32, height: f32) -> Vec<Quad> {
    let stripe = width / 8.0;
    (0..8)
        .map(|i| {
            Quad::new()
                .at(i as f32 * stripe, 0.0)
                .size(stripe, height)
                .color(if i % 2 == 0 { LIGHT } else { DARK })
        })
        .collect()
}

/// Vibrant text adapts to striped backdrops (default and custom tinted
/// configs) and adapts to the clear colour alone through both
/// `Compositor::render` and `render_to_view`, sharing one `Scene`.
#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_adapts_to_its_backdrop() {
    let mut scene = Scene::new(400, 200);

    // 1. Vibrant text takes its secondary colour over light stripes and its
    // primary over dark ones, each line in its own config.
    {
        let blue = VibrantTextConfig::with_colors([0.8, 0.9, 1.0, 1.0], [0.0, 0.1, 0.3, 1.0])
            .with_thresholds(0.3, 0.7)
            .with_contrast_boost(0.2);
        let auto = VibrantTextConfig::default();
        let lines = [
            Line {
                text: "Vibrant Text Row 1",
                y: 40.0,
                size: 24.0,
                ink: auto,
            },
            Line {
                text: "Vibrant Text Row 2",
                y: 80.0,
                size: 24.0,
                ink: auto,
            },
            Line {
                text: "Blue Tint Vibrant",
                y: 120.0,
                size: 20.0,
                ink: blue,
            },
        ];
        scene.assert_lines(
            "vibrant_text/adapts_to_background",
            &stripes(400.0, 200.0),
            &lines,
            20.0,
        );
    }

    // 2. A frame of vibrant text alone clears to its colour before the text
    // draws, and the text adapts to that colour: checked through both
    // `Compositor::render` and `render_to_view`.
    {
        let lines = [Line {
            text: "Alone",
            y: 40.0,
            size: 32.0,
            ink: VibrantTextConfig::default(),
        }];
        let rendered = scene.render(&[], LIGHT, &lines, 20.0, None);
        rendered.capture("vibrant_text/alone");

        scene
            .ctx
            .compositor_mut()
            .text(lines[0].text)
            .at(20.0, lines[0].y)
            .size(lines[0].size)
            .vibrant(VibrantTextConfig::default())
            .queue();
        let clear = wgpu::Color {
            r: f64::from(LIGHT.linear_r()),
            g: f64::from(LIGHT.linear_g()),
            b: f64::from(LIGHT.linear_b()),
            a: 1.0,
        };
        scene.ctx.render(&[], clear).expect("frame renders");
        let to_view = Frame::new(
            scene.ctx.read_pixels().expect("read back"),
            scene.width,
            scene.height,
        );

        let c = Coverage::new(
            scene.render(&[], Color::BLACK, &lines, 20.0, Some(Color::WHITE)),
            scene.render(&[], Color::WHITE, &lines, 20.0, Some(Color::BLACK)),
        );
        let ground = [LIGHT.linear_r(), LIGHT.linear_g(), LIGHT.linear_b()];
        for (path, frame) in [
            ("Compositor::render", &rendered),
            ("render_to_view", &to_view),
        ] {
            frame.assert_stores_between(
                ROUNDING,
                &format!("vibrant text alone over the clear colour through {path}"),
                |x, y| {
                    lines[0].over(
                        ground,
                        c.at(i64::from(x), i64::from(y)),
                        c.slack(x.into(), y.into()),
                    )
                },
            );
        }
    }
}

/// The View-level `text_vibrant_auto()` reaches the clipped path: a label
/// straddling a dark half and a light one adapts on each side.
#[test]
#[ignore = "requires GPU backend"]
fn a_view_s_vibrant_text_adapts_on_the_clipped_path() {
    use lumina::Space;
    use lumina::api::{Style, View};
    use lumina::layout::{ClippedQuadGroup, InteractionContext, ViewTree};
    use lumina::testing::CompositorTestHarness;

    const W: u32 = 240;
    const H: u32 = 80;
    let half = |colour: Color| {
        View::new().style(
            Style::new()
                .width(120.0)
                .height(H as f32)
                .background(colour),
        )
    };
    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .row()
                .gap(Space::Px(0.0)),
        )
        .child(half(Color::rgb(20, 20, 31)))
        .child(half(Color::rgb(235, 235, 224)))
        .child(
            View::new()
                .style(
                    Style::new()
                        .absolute()
                        .left(40.0)
                        .top(24.0)
                        .width(160.0)
                        .height(32.0),
                )
                .text("ADAPTIVE")
                .font_size(26.0)
                .text_vibrant_auto(),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let scene = tree.generate_clipped_scene(&InteractionContext::new(), 0.0);
    let config = scene.text[0].vibrant.expect("the label is vibrant");

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    crate::common::frame::blend_text_coverage_as_it_is(harness.compositor_mut());
    // The scene's quads, and its text as laid out or, given an ink, plain in it.
    let mut render = |groups: &[ClippedQuadGroup], ink: Option<Color>, clear: Color| {
        let text = scene.text.iter().cloned().map(|mut text| {
            if let Some(colour) = ink {
                text.vibrant = None;
                text.color = colour.into();
            }
            text
        });
        harness
            .compositor_mut()
            .queue_positioned_text(text.collect());
        let clear = wgpu::Color {
            r: f64::from(clear.linear_r()),
            g: f64::from(clear.linear_g()),
            b: f64::from(clear.linear_b()),
            a: 1.0,
        };
        Frame::new(
            harness
                .render_clipped_groups(groups, clear)
                .expect("render"),
            W,
            H,
        )
    };
    let frame = render(&scene.quad_groups, None, Color::BLACK);
    frame.capture("vibrant_text/view_api_straddles_boundary");
    let c = Coverage::new(
        render(&[], Some(Color::WHITE), Color::BLACK),
        render(&[], Some(Color::BLACK), Color::WHITE),
    );
    harness.compositor_mut().queue_positioned_text(Vec::new());
    let behind = Frame::new(
        harness
            .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
            .expect("render"),
        W,
        H,
    );
    frame.assert_stores_between(ROUNDING, "the label over both halves", |x, y| {
        vibrant_over(
            &config,
            behind.linear(x, y),
            c.at(i64::from(x), i64::from(y)),
            c.slack(x.into(), y.into()),
        )
    });
    for (side, xs) in [("dark", 40..120), ("light", 120..200)] {
        let inked = xs
            .flat_map(|x| (24..56).map(move |y| (x, y)))
            .any(|(x, y)| c.at(x, y) > 0.99);
        assert!(inked, "the label fully covers a pixel over the {side} half");
    }
}

/// Vibrant text rendered inside a feedback frame (`CompositorTestHarness::enable_feedback`)
/// samples the frame's light/dark backdrop and composites identically to the
/// analytical vibrant formula over both halves.
#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_in_feedback_frame() {
    use lumina::compositor::FeedbackConfig;
    use lumina::testing::CompositorTestHarness;

    const W: u32 = 240;
    const H: u32 = 80;
    let config = VibrantTextConfig::default();
    let label = Line {
        text: "Vibrant Feedback",
        y: 26.0,
        size: 24.0,
        ink: config,
    };

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    crate::common::frame::blend_text_coverage_as_it_is(harness.compositor_mut());
    harness
        .enable_feedback(FeedbackConfig::default())
        .expect("enable feedback");

    let bg_quads = [
        Quad::new()
            .at(0.0, 0.0)
            .size(120.0, H as f32)
            .color(DARK)
            .to_instance(harness.compositor_mut()),
        Quad::new()
            .at(120.0, 0.0)
            .size(120.0, H as f32)
            .color(LIGHT)
            .to_instance(harness.compositor_mut()),
    ];

    let behind = Frame::new(
        harness
            .render_feedback_frame(&bg_quads, wgpu::Color::BLACK)
            .expect("feedback backdrop"),
        W,
        H,
    );

    // Fresh feedback harness so frame 1 has no prior trail from `behind`.
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    crate::common::frame::blend_text_coverage_as_it_is(harness.compositor_mut());
    harness
        .enable_feedback(FeedbackConfig::default())
        .expect("enable feedback");
    let bg_quads = [
        Quad::new()
            .at(0.0, 0.0)
            .size(120.0, H as f32)
            .color(DARK)
            .to_instance(harness.compositor_mut()),
        Quad::new()
            .at(120.0, 0.0)
            .size(120.0, H as f32)
            .color(LIGHT)
            .to_instance(harness.compositor_mut()),
    ];
    harness
        .compositor_mut()
        .text(label.text)
        .at(16.0, label.y)
        .size(label.size)
        .vibrant(label.ink)
        .queue();
    let frame = Frame::new(
        harness
            .render_feedback_frame(&bg_quads, wgpu::Color::BLACK)
            .expect("feedback vibrant text"),
        W,
        H,
    );
    frame.capture("vibrant_text/feedback_frame");

    // Measure glyph coverage cleanly without feedback.
    let mut cov_harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("cov harness");
    crate::common::frame::blend_text_coverage_as_it_is(cov_harness.compositor_mut());
    let mut render_plain = |clear: wgpu::Color, ink: Color| {
        cov_harness
            .compositor_mut()
            .text(label.text)
            .at(16.0, label.y)
            .size(label.size)
            .color(ink)
            .queue();
        Frame::new(cov_harness.render_simple(&[], clear).expect("plain"), W, H)
    };
    let c = Coverage::new(
        render_plain(wgpu::Color::BLACK, Color::WHITE),
        render_plain(wgpu::Color::WHITE, Color::BLACK),
    );

    frame.assert_stores_between(ROUNDING, "vibrant text in feedback frame", |x, y| {
        vibrant_over(
            &config,
            behind.linear(x, y),
            c.at(i64::from(x), i64::from(y)),
            c.slack(x.into(), y.into()),
        )
    });
    for (side, xs) in [("dark", 16..120), ("light", 120..224)] {
        let inked = xs
            .flat_map(|x| (20..56).map(move |y| (x, y)))
            .any(|(x, y)| c.at(x, y) > 0.99);
        assert!(inked, "feedback label must cover a pixel over {side} half");
    }
}

/// WCAG 2.1 contrast ratio between two linear luminances.
fn contrast_ratio(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Default vibrant text must never collapse into low-contrast gray-on-gray on
/// midtone surfaces (frosted glass, specular highlights, gray ramps) — in
/// either `BlendSpace::Linear` or `BlendSpace::Srgb` (used by `lumina-ui`).
#[test]
#[ignore = "requires GPU backend"]
fn vibrant_text_stays_readable_across_midtones_and_blend_spaces() {
    use lumina::backend::BlendSpace;
    use lumina::testing::CompositorTestHarness;

    const W: u32 = 400;
    const H: u32 = 80;
    // Covers dark, perceptual mid-gray (~120, right on the 0.19 linear
    // crossover), frosted-glass midtone (135, where the old [0.3, 0.7] ramp
    // collapsed to ~1:1), upper midtone (180), and bright cream (235).
    const SHADES: [u8; 8] = [24, 68, 104, 120, 135, 160, 195, 235];
    let stripe_w = W as f32 / SHADES.len() as f32;

    let render_in_space = |space: BlendSpace| -> (Frame, Frame) {
        let mut harness = pollster::block_on(CompositorTestHarness::with_config(
            HeadlessConfig::new(W, H)
                .blend_space(space)
                .with_text()
                .bundled_fonts_only(),
        ))
        .expect("harness");
        crate::common::frame::blend_text_coverage_as_it_is(harness.compositor_mut());
        let bg: Vec<_> = SHADES
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                Quad::new()
                    .at(i as f32 * stripe_w, 0.0)
                    .size(stripe_w, H as f32)
                    .color(Color::rgb(s, s, s))
                    .to_instance(harness.compositor_mut())
            })
            .collect();
        let behind = Frame::new(
            harness.render_simple(&bg, wgpu::Color::BLACK).expect("bg"),
            W,
            H,
        );
        // Repeat a wide bold-like token in every stripe so every shade gets
        // fully covered interior glyph pixels well away from stripe seams.
        for (i, _) in SHADES.iter().enumerate() {
            harness
                .compositor_mut()
                .text("WM")
                .at(i as f32 * stripe_w + 6.0, 22.0)
                .size(28.0)
                .vibrant_auto()
                .queue();
        }
        let frame = Frame::new(
            harness
                .render_simple(&bg, wgpu::Color::BLACK)
                .expect("vibrant"),
            W,
            H,
        );
        (behind, frame)
    };

    let (behind_lin, frame_lin) = render_in_space(BlendSpace::Linear);
    let (behind_srgb, frame_srgb) = render_in_space(BlendSpace::Srgb);
    frame_lin.capture("vibrant_text/midtone_ramp_linear");
    frame_srgb.capture("vibrant_text/midtone_ramp_srgb");

    for (space_name, behind, frame) in [
        ("Linear", &behind_lin, &frame_lin),
        ("Srgb", &behind_srgb, &frame_srgb),
    ] {
        for (i, &shade) in SHADES.iter().enumerate() {
            let x0 = (i as u32 * (W / SHADES.len() as u32)) + 4;
            let x1 = ((i + 1) as u32 * (W / SHADES.len() as u32)) - 4;
            let bg_lum = luminance_of(behind.linear(x0, 10));
            let mut best_cr = 1.0f32;
            for y in 20..60 {
                for x in x0..x1 {
                    let fg_lum = luminance_of(frame.linear(x, y));
                    best_cr = best_cr.max(contrast_ratio(fg_lum, bg_lum));
                }
            }
            assert!(
                best_cr >= 4.0,
                "{space_name}: vibrant text over sRGB({shade}) (linear Y={bg_lum:.3}) \
                 only reached {best_cr:.2}:1 contrast (must stay >= 4.0:1)"
            );
        }
    }

    // Both BlendSpace::Linear and BlendSpace::Srgb must choose the same dark
    // vs light ink side on every stripe (no gamma-space threshold drift).
    for (i, &shade) in SHADES.iter().enumerate() {
        let x0 = (i as u32 * (W / SHADES.len() as u32)) + 4;
        let x1 = ((i + 1) as u32 * (W / SHADES.len() as u32)) - 4;
        let bg_lin = luminance_of(behind_lin.linear(x0, 10));
        let max_delta = |frame: &Frame, bg: f32| -> f32 {
            let mut best = 0.0f32;
            for y in 20..60 {
                for x in x0..x1 {
                    let d = luminance_of(frame.linear(x, y)) - bg;
                    if d.abs() > best.abs() {
                        best = d;
                    }
                }
            }
            best
        };
        let d_lin = max_delta(&frame_lin, bg_lin);
        let d_srgb = max_delta(&frame_srgb, luminance_of(behind_srgb.linear(x0, 10)));
        assert!(
            d_lin.signum() == d_srgb.signum(),
            "Linear (ΔY={d_lin:+.3}) and Srgb (ΔY={d_srgb:+.3}) disagreed on ink polarity \
             over sRGB({shade})"
        );
    }
}

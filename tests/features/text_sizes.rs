//! Every font size and line height an app can pass shapes, measures and
//! draws.
//!
//! cosmic-text asserts that a line height is not zero, and never returns from
//! laying out lines of a height below zero. Each scene here therefore runs on
//! a thread of its own under a deadline, so a size that reaches cosmic-text
//! as it was given fails its test in seconds instead of holding the suite.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use lumina::api::{Color, FlexDirection, Space, Style, View};
use lumina::layout::{TextMeasurer, ViewTree};
use lumina::testing::{Fuzz, capture, compare_renders};
use lumina::text::TextRenderer;
use lumina::{FidelityReport, HeadlessConfig, HeadlessContext};

const W: u32 = 240;
const H: u32 = 80;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;
const MARKER: Color = Color::rgb(255, 0, 0);

/// Longer than a scene takes with its GPU context made from cold on a
/// software rasterizer, and short enough that a hang fails while the rest of
/// the suite is still running.
const DEADLINE: Duration = Duration::from_secs(30);

/// A length no surface can show: under it, a run measures as nothing.
const NOTHING: f32 = 1e-30;

/// Sizes no text has, and zero.
const NO_SIZE: [f32; 7] = [
    0.0,
    -0.0,
    -14.0,
    f32::MIN,
    f32::NEG_INFINITY,
    f32::INFINITY,
    f32::NAN,
];

/// What `scene` returns, run on a thread of its own. Fails naming `what` when
/// the scene panics or is still running at the deadline; a scene that hangs
/// keeps its thread until the test binary exits.
fn within_deadline<T: Send + 'static>(what: &str, scene: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(scene());
    });
    match result.recv_timeout(DEADLINE) {
        Ok(value) => value,
        Err(RecvTimeoutError::Timeout) => panic!("{what}: still running after {DEADLINE:?}"),
        Err(RecvTimeoutError::Disconnected) => panic!("{what}: panicked"),
    }
}

/// The logical size of `text` shaped at `font_size` and `line_height`, at
/// display `scale`, wrapped at `width` when one is given.
fn measured(
    text: &'static str,
    font_size: f32,
    line_height: f32,
    scale: f32,
    width: Option<f32>,
) -> (f32, f32) {
    within_deadline(
        &format!("{text:?} at {font_size} / {line_height}, scale {scale}, width {width:?}"),
        move || {
            let mut renderer = TextRenderer::new();
            renderer.set_scale_factor(scale);
            let buffer = match width {
                Some(width) => {
                    renderer.create_buffer_with_width(text, font_size, line_height, width)
                }
                None => renderer.create_buffer(text, font_size, line_height),
            };
            renderer.measure(&buffer)
        },
    )
}

#[test]
fn a_run_of_no_size_is_no_wider_than_nothing_and_keeps_its_line() {
    for font_size in NO_SIZE {
        for scale in [1.0, 2.0] {
            for width in [None, Some(60.0)] {
                let (wide, high) = measured("Hello wide world", font_size, 18.0, scale, width);
                assert!(
                    (0.0..NOTHING).contains(&wide),
                    "{font_size} at scale {scale}, width {width:?}: {wide} wide"
                );
                assert_eq!(high, 18.0, "{font_size} at scale {scale}, width {width:?}");
            }
        }
    }
}

#[test]
fn lines_of_no_height_keep_their_text() {
    let (wide_as_set, _) = measured("Hello wide world", 14.0, 18.0, 1.0, None);
    for line_height in NO_SIZE {
        for scale in [1.0, 2.0] {
            let (wide, high) = measured("Hello wide world", 14.0, line_height, scale, None);
            assert_eq!(wide, wide_as_set, "{line_height} at scale {scale}");
            assert!(
                (0.0..NOTHING).contains(&high),
                "{line_height} at scale {scale}: {high} high"
            );
            // Wrapped onto three lines, each of no height.
            let (_, high) = measured("Hello wide world", 14.0, line_height, scale, Some(40.0));
            assert!(
                (0.0..NOTHING).contains(&high),
                "{line_height} at scale {scale}, wrapped: {high} high"
            );
        }
    }
}

#[test]
fn a_run_with_neither_a_size_nor_a_line_height_measures_as_nothing() {
    for font_size in NO_SIZE {
        for line_height in NO_SIZE {
            let (wide, high) = measured("Hello wide world", font_size, line_height, 1.0, None);
            assert!(
                (0.0..NOTHING).contains(&wide) && (0.0..NOTHING).contains(&high),
                "{font_size} / {line_height}: {wide} by {high}"
            );
        }
    }
}

/// The size cosmic-text is given is in device pixels, so a size the scale
/// factor multiplies down to zero has to be caught after it has.
#[test]
fn a_size_that_is_nothing_in_device_pixels_shapes() {
    let (wide, high) = measured("Hello wide world", 1e-44, 1e-44, 0.001, None);
    assert!((0.0..NOTHING).contains(&wide) && (0.0..NOTHING).contains(&high));
}

/// The other routes into shaping: rich text, ellipsized text, a field's
/// preedit, and layout's measurer.
#[test]
fn every_route_into_shaping_takes_a_size_no_text_has() {
    for size in NO_SIZE {
        within_deadline(&format!("every route at {size}"), move || {
            let mut renderer = TextRenderer::new();
            let spans = [
                ("Hello ", cosmic_text::Attrs::new()),
                ("world", cosmic_text::Attrs::new()),
            ];
            let rich = renderer.create_buffer_rich(spans, size, size);
            let (ellipsized, _) =
                renderer.create_buffer_with_middle_truncation("Hello wide world", size, size, 40.0);
            let (preedit, _, _) =
                renderer.create_buffer_with_preedit("Hello", 2, "wide", size, size);
            for buffer in [&rich, &ellipsized, &preedit] {
                let (wide, high) = renderer.measure(buffer);
                assert!(
                    (0.0..NOTHING).contains(&wide) && (0.0..NOTHING).contains(&high),
                    "{size}: {wide} by {high}"
                );
            }
            let (wide, high) =
                renderer.measure_text("Hello wide world", size, size, Some(40.0), None, None);
            assert!(
                (0.0..NOTHING).contains(&wide) && (0.0..NOTHING).contains(&high),
                "{size} through the measurer: {wide} by {high}"
            );
        });
    }
}

/// A label's text at `font_size`, on the raster lane or as scalable text.
#[derive(Clone, Copy, Debug)]
enum Lane {
    Raster,
    #[cfg(feature = "text-sdf")]
    Scalable,
}

impl Lane {
    const ALL: &[Self] = &[
        Self::Raster,
        #[cfg(feature = "text-sdf")]
        Self::Scalable,
    ];

    fn label(self, label: View) -> View {
        match self {
            Self::Raster => label,
            #[cfg(feature = "text-sdf")]
            Self::Scalable => label.text_scalable(),
        }
    }
}

/// `root` laid out and drawn, with what the frame reported.
fn drawn(what: String, root: impl FnOnce() -> View + Send + 'static) -> (Vec<u8>, FidelityReport) {
    within_deadline(&what.clone(), move || {
        let mut ctx =
            pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H).with_text()))
                .expect("headless context");
        let mut tree = ViewTree::new(root()).expect("tree");
        let measurer = ctx.compositor_mut().text_renderer_mut().expect("text");
        tree.compute_layout_with_text(W as f32, H as f32, measurer)
            .expect("layout");
        let pixels = ctx
            .frame(CLEAR)
            .view_tree(&tree)
            .render()
            .unwrap_or_else(|error| panic!("{what}: {error}"));
        (pixels, ctx.last_fidelity_report())
    })
}

/// A row of `label` and a red marker that starts where the label ends.
fn beside_a_marker(label: View) -> View {
    View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .gap(Space::Px(0.0)),
        )
        .child(label)
        .child(View::new().style(Style::new().width(20.0).height(10.0).background(MARKER)))
}

/// Pixels of white ink in `rows` of a frame.
fn ink(pixels: &[u8], rows: std::ops::Range<u32>) -> usize {
    let row = (W * 4) as usize;
    pixels[rows.start as usize * row..rows.end as usize * row]
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[..3].iter().all(|&channel| channel > 128))
        .count()
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let at = ((y * W + x) * 4) as usize;
    [pixels[at], pixels[at + 1], pixels[at + 2]]
}

/// A size of zero asks for no text, and a size no text has counts as zero:
/// the frame is the one drawn with nothing in the label's place, and nothing
/// is reported missing from it.
#[test]
#[ignore = "requires GPU backend"]
fn text_of_no_size_is_drawn_as_if_it_were_not_there() {
    let (without, _) = drawn("no label".into(), || beside_a_marker(View::new()));
    assert_eq!(
        pixel(&without, 10, 5),
        [255, 0, 0],
        "the marker leads the row"
    );
    for &lane in Lane::ALL {
        for (index, size) in NO_SIZE.into_iter().enumerate() {
            let what = format!("{lane:?} text at a size of {size}");
            let (pixels, report) = drawn(what.clone(), move || {
                beside_a_marker(
                    lane.label(
                        View::new()
                            .text("Hello world")
                            .text_color(Color::WHITE)
                            .font_size(size),
                    ),
                )
            });
            let name = format!("text_sizes/no_size_{lane:?}").to_lowercase();
            if size == 0.0 && size.is_sign_positive() {
                capture(&name, &pixels, W, H).expect("capture");
            }
            assert!(report.is_complete(), "{what}: {report:?}");
            compare_renders(
                &format!("{name}_{index}"),
                &without,
                &pixels,
                W,
                H,
                Fuzz::EXACT,
            )
            .unwrap_or_else(|mismatch| panic!("{what}: {mismatch}"));
        }
    }
}

/// A line height of zero is one a label can have: its text draws about the
/// line, half above it, and takes no room. A line height no text has counts
/// as zero.
#[test]
#[ignore = "requires GPU backend"]
fn text_on_lines_of_no_height_draws_about_its_line_and_takes_no_room() {
    /// The row the label's line of no height lies on.
    const LINE: u32 = 30;
    for &lane in Lane::ALL {
        for line_height in NO_SIZE {
            let what = format!("{lane:?} text at a line height of {line_height}");
            let (pixels, report) = drawn(what.clone(), move || {
                View::new()
                    .style(
                        Style::new()
                            .width(W as f32)
                            .height(H as f32)
                            .flex_direction(FlexDirection::Column)
                            .gap(Space::Px(0.0)),
                    )
                    .child(View::new().style(Style::new().height(LINE as f32)))
                    .child(
                        lane.label(
                            View::new()
                                .text("Hello world")
                                .text_color(Color::WHITE)
                                .font_size(20.0)
                                .line_height(line_height),
                        ),
                    )
                    .child(View::new().style(Style::new().height(10.0).background(MARKER)))
            });
            if line_height == 0.0 && line_height.is_sign_positive() {
                let name = format!("text_sizes/no_line_height_{lane:?}").to_lowercase();
                capture(&name, &pixels, W, H).expect("capture");
            }
            assert!(report.is_complete(), "{what}: {report:?}");
            assert!(ink(&pixels, 0..LINE) > 50, "{what}: no ink above its line");
            assert!(ink(&pixels, LINE..H) > 50, "{what}: no ink below its line");
            // The marker's ten rows start on the line, right of the text.
            let x = W - 5;
            assert_eq!(pixel(&pixels, x, LINE - 1), [0, 0, 0], "{what}");
            assert_eq!(pixel(&pixels, x, LINE), [255, 0, 0], "{what}");
            assert_eq!(pixel(&pixels, x, LINE + 9), [255, 0, 0], "{what}");
            assert_eq!(pixel(&pixels, x, LINE + 10), [0, 0, 0], "{what}");
        }
    }
}

/// A size no surface holds a glyph of still lays out and draws a frame. What
/// the frame shows of it is not stated here: its glyphs are stretched, and
/// their pens lie past any target.
#[test]
#[ignore = "requires GPU backend"]
fn text_at_a_size_past_any_surface_draws_a_frame() {
    for &lane in Lane::ALL {
        for size in [1e7, 1e12, 1e30, f32::MAX] {
            let what = format!("{lane:?} text at a size of {size}");
            let _ = drawn(what, move || {
                beside_a_marker(
                    lane.label(
                        View::new()
                            .text("Hello world")
                            .text_color(Color::WHITE)
                            .font_size(size),
                    ),
                )
            });
        }
    }
}

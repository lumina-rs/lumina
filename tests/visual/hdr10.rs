//! HDR10 output through the real present path: an `Rgba16Float` scene
//! resolved by `HdrResolve` for a BT.2100 PQ display, exactly as
//! `Frame::present` does on an `Rgb10a2Unorm` swapchain (see
//! `HeadlessConfig::hdr10`).
//!
//! The signal is absolute luminance, so the assertions check code values
//! against the standard's curve: SDR white lands at PQ(203 nits), black at
//! zero, and a 4x emitter under passthrough at PQ(812 nits); under passthrough
//! every pixel of the frame is predicted from the standard. The frame goes to
//! review (`lumina::testing::capture`).

use lumina::api::{Color, DisplayEncoding, HdrConfig, Quad, ToneMapOperator};
use lumina::backend::headless::HeadlessConfig;
use lumina::math::hdr_transfer::{HDR10_REFERENCE_WHITE_NITS, encode_hdr10, pq_encode};
use lumina::testing::{CompositorTestHarness, capture};

const W: u32 = 128;
const H: u32 = 64;
const BLACK: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

fn hdr10_harness() -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::with_config_and_text(
        HeadlessConfig::new(W, H).hdr10(),
        "tests/golden",
    ))
    .expect("HDR10 headless harness")
}

fn set_operator(harness: &mut CompositorTestHarness, operator: ToneMapOperator) {
    let resolve = harness
        .context_mut()
        .hdr_resolve_mut()
        .expect("harness was built with HeadlessConfig::hdr10");
    resolve.set_config(HdrConfig {
        operator,
        ..HdrConfig::default()
    });
}

fn rgb(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

/// The 8-bit code an achromatic luminance takes on the PQ display target.
fn pq_byte(nits: f32) -> i32 {
    (pq_encode(nits) * 255.0).round() as i32
}

fn assert_grey(pixels: &[u8], x: u32, y: u32, byte: i32, what: &str) {
    let px = rgb(pixels, x, y);
    for c in px {
        assert!(
            (c as i32 - byte).abs() <= 1,
            "{what}: expected PQ code {byte} in every channel, got {px:?}"
        );
    }
}

/// The swatches' left edges and linear BT.709 colours: a quarter of SDR white,
/// SDR white, a 4x emitter, and pure red. Each is 24 × 32 px at y = 16.
const SWATCHES: [(u32, [f32; 3]); 4] = [
    (8, [0.25, 0.25, 0.25]),
    (40, [1.0, 1.0, 1.0]),
    (72, [4.0, 4.0, 4.0]),
    (104, [1.0, 0.0, 0.0]),
];

/// The four [`SWATCHES`] on black.
fn swatches() -> Vec<Quad> {
    SWATCHES
        .iter()
        .map(|&(x, [r, g, b])| {
            Quad::new()
                .at(x as f32, 16.0)
                .size(24.0, 32.0)
                .color(Color::linear(r, g, b, 1.0))
        })
        .collect()
}

/// The linear BT.709 colour drawn at pixel `(x, y)`: a swatch's, or black.
/// The swatches sit on whole pixels, so every pixel is all one or the other.
fn drawn_at(x: u32, y: u32) -> [f32; 3] {
    SWATCHES
        .iter()
        .find(|&&(left, _)| (left..left + 24).contains(&x) && (16..48).contains(&y))
        .map_or([0.0; 3], |&(_, color)| color)
}

/// The resolve stage reports the display it encodes for.
#[test]
#[ignore = "requires GPU backend"]
fn hdr10_harness_resolves_for_a_pq_display() {
    let mut harness = hdr10_harness();
    let display = harness
        .context_mut()
        .hdr_resolve_mut()
        .expect("hdr10 harness")
        .display();
    assert_eq!(display.encoding, DisplayEncoding::Bt2100Pq);
    assert_eq!(display.sdr_white_nits, HDR10_REFERENCE_WHITE_NITS);
}

/// SDR white lands at reference white on the PQ curve and black at zero,
/// whichever operator runs; passthrough carries the 4x emitter above white,
/// ACES rolls it off to just under.
#[test]
#[ignore = "requires GPU backend"]
fn hdr10_signal_follows_the_pq_curve() {
    let mut harness = hdr10_harness();
    let white = pq_byte(HDR10_REFERENCE_WHITE_NITS);
    let quarter = pq_byte(HDR10_REFERENCE_WHITE_NITS * 0.25);

    let aces = harness.render_quads(&swatches(), BLACK).expect("render");
    assert_grey(&aces, 4, 4, 0, "black field");
    let aces_quarter = rgb(&aces, 20, 32)[0] as i32;
    let aces_white = rgb(&aces, 52, 32)[0] as i32;
    assert!(
        aces_quarter > 0 && aces_quarter < aces_white,
        "ACES keeps the swatches ordered: quarter {aces_quarter}, white {aces_white}"
    );
    assert!(
        aces_white < white && aces_white > pq_byte(HDR10_REFERENCE_WHITE_NITS * 0.7),
        "ACES compresses SDR white a little: got {aces_white}, white is {white}"
    );
    let aces_emitter = rgb(&aces, 84, 32)[0] as i32;
    assert!(
        aces_emitter <= white && aces_emitter > aces_white,
        "ACES rolls the emitter off to at most reference white: {aces_emitter} vs {white}"
    );

    set_operator(&mut harness, ToneMapOperator::Passthrough);
    let pass = harness.render_quads(&swatches(), BLACK).expect("render");
    assert_grey(&pass, 4, 4, 0, "black field");
    assert_grey(&pass, 20, 32, quarter, "quarter white under passthrough");
    assert_grey(&pass, 52, 32, white, "SDR white under passthrough");
    assert_grey(
        &pass,
        84,
        32,
        pq_byte(HDR10_REFERENCE_WHITE_NITS * 4.0),
        "4x emitter under passthrough",
    );

    // Red in BT.2020 keeps most of its energy in R but leaks a little into
    // G and B, which PQ then lifts well above zero: BT.709 red is not a
    // BT.2020 primary.
    let red = rgb(&pass, 116, 32);
    assert!(red[0] > red[1] && red[0] > red[2], "red stays red: {red:?}");
    assert!(
        red[1] > 0 && red[2] > 0,
        "BT.709 red has BT.2020 minors: {red:?}"
    );
    assert!(
        (red[0] as i32) < white,
        "red's R channel is dimmer than white's: {red:?} vs {white}"
    );

    // Under passthrough the whole frame is the standard's: each pixel carries
    // its colour through the BT.709 → BT.2020 matrix and the PQ curve, with
    // SDR white at 203 nits, and the swatches end on their quads' bounds.
    capture("hdr10/pq_signal", &pass, W, H).expect("capture");
    let wrong: Vec<(u32, u32, [u8; 3], [i32; 3])> = (0..H)
        .flat_map(|y| (0..W).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let want = encode_hdr10(drawn_at(x, y), HDR10_REFERENCE_WHITE_NITS)
                .map(|code| (code * 255.0).round() as i32);
            let got = rgb(&pass, x, y);
            (0..3)
                .any(|c| (i32::from(got[c]) - want[c]).abs() > 1)
                .then_some((x, y, got, want))
        })
        .collect();
    if let Some((x, y, got, want)) = wrong.first() {
        panic!(
            "{} pixels are off the HDR10 signal by more than a level; first ({x}, {y}) \
             carries {got:?} where {want:?} belongs",
            wrong.len()
        );
    }
}

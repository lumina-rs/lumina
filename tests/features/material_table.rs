//! The material table holds what a render call draws and the materials an app
//! pinned, however long the compositor runs; each material's box-shadows are
//! a run in the shadow table, laid out again as the live materials change.

use lumina::api::{Quad, Style};
use lumina::{Color, HeadlessConfig, HeadlessContext, Shadow};

const W: u32 = 400;
const H: u32 = 140;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;

/// A white 60 px square at `x` with a soft shadow of `color` around it.
fn shadowed(x: f32, color: Color) -> Quad {
    Quad::new()
        .at(x, 40.0)
        .size(60.0, 60.0)
        .color(Color::WHITE)
        .shadow(12.0, color, [0.0, 0.0])
}

/// Every pixel within 20 px of the square at `x`, its shadow's reach.
fn around(pixels: &[u8], x: u32) -> Vec<u8> {
    let row = W as usize * 4;
    pixels
        .chunks_exact(row)
        .skip(20)
        .take(100)
        .flat_map(|line| line[(x as usize - 20) * 4..(x as usize + 80) * 4].to_vec())
        .collect()
}

/// A material that keeps drawing while the others around it come and go:
/// the shadow table is laid out again, its run moves down to where a freed
/// material's run was and the next material's run takes the slot it left,
/// though only the new material's row was written, and it still draws its
/// own shadow.
#[test]
#[ignore = "requires GPU backend"]
fn a_material_keeps_its_shadow_as_the_shadow_table_is_laid_out_again() {
    let mut ctx =
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H))).expect("context");
    let shadow = |color: Color| Shadow {
        offset: [0.0, 0.0],
        blur: 12.0,
        spread: 0.0,
        color,
        inset: false,
    };
    // Two shadows: blue's run starts after them.
    let red = Quad::new().at(20.0, 40.0).size(60.0, 60.0).with_style(
        Style::new().background(Color::WHITE).box_shadow(vec![
            shadow(Color::srgb(1.0, 0.0, 0.0)),
            shadow(Color::srgb(0.5, 0.0, 0.0)),
        ]),
    );
    let blue = shadowed(300.0, Color::srgb(0.0, 0.0, 1.0));
    let yellow = shadowed(20.0, Color::srgb(1.0, 1.0, 0.0));
    let green = shadowed(160.0, Color::srgb(0.0, 1.0, 0.0));

    let first = ctx
        .frame(CLEAR)
        .quads(&[red, blue.clone(), green.clone()])
        .render()
        .expect("red, blue and green");
    ctx.frame(CLEAR)
        .quads(&[blue.clone(), green.clone()])
        .render()
        .expect("without red");
    // Yellow takes red's row and its first slot; blue moves down one, and
    // green takes the slot blue left.
    let last = ctx
        .frame(CLEAR)
        .quads(&[yellow, blue, green])
        .render()
        .expect("yellow in red's place");

    let materials = ctx.compositor().materials().map(|cache| cache.len());
    assert_eq!(materials, Some(4), "the default, yellow, blue and green");
    assert_eq!(around(&last, 300), around(&first, 300), "blue's shadow");
    assert_eq!(around(&last, 160), around(&first, 160), "green's shadow");
}

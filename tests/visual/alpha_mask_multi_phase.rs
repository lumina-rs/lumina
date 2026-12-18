//! Regression test for the alpha-mask + multi-phase rendering bug.
//!
//! `render_clipped_quad_groups` runs once for the main tree and once per
//! overlay phase. Each invocation processes its own coalesced alpha-mask
//! quads and uploads them to the shared `foreground_buffer`. The old code
//! wrote those quads at `offset = 0` on every call, so when wgpu later
//! flushed the queue the *last* write won and earlier calls' encoded mask
//! draws read the wrong shape from `foreground_buffer`.
//!
//! In practice (with the Taskflow sample) the canvas card's 480×720 mask
//! quad was clobbered by a context menu's small mask quad, so the card's
//! content RTT was composited through a tiny mask and most of the card's
//! filled rectangles disappeared.
//!
//! The fix threads a per-frame cursor (`mask_frame_offset`) through the
//! calls so each write lands at a unique offset and `CoalescedMask::
//! mask_instance_start` is an absolute index into `foreground_buffer`.
//!
//! This test exercises the exact shape of the bug: a large main-tree
//! alpha-mask group plus a small overlay alpha-mask group. Without the
//! fix the main fill is mostly clipped away; with the fix both regions
//! render correctly.

use lumina::api::{Color, Quad, Shape};
use lumina::layout::{AlphaMaskRegion, ClippedQuadGroup};
use lumina::testing::CompositorTestHarness;

/// Reads the RGBA pixel at `(x, y)` from a row-major RGBA8 buffer.
fn pixel_at(pixels: &[u8], width: u32, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let i = ((y * width + x) * 4) as usize;
    (pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3])
}

#[test]
#[ignore = "requires GPU backend"]
fn alpha_mask_main_and_overlay_dont_clobber_each_other() {
    // Geometry chosen so the two masks live in clearly separated regions
    // of the framebuffer. If the overlay mask overwrites the main mask,
    // the main region's center pixel will be (close to) the clear color
    // instead of red.
    const W: u32 = 200;
    const H: u32 = 200;

    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H))
        .expect("Failed to create test harness");

    let main_mask = AlphaMaskRegion {
        shape: Shape::RoundedRect,
        bounds: [50.0, 50.0, 100.0, 100.0], // large center region
        corner_radii: [0.0; 4],
        feather: 1.0,
    };
    let overlay_mask = AlphaMaskRegion {
        shape: Shape::RoundedRect,
        bounds: [10.0, 10.0, 30.0, 30.0], // small corner region
        corner_radii: [0.0; 4],
        feather: 1.0,
    };

    let groups = vec![
        // Main tree: large alpha-mask group with a solid red fill.
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: Some(main_mask),
            quads: vec![
                Quad::new()
                    .at(50.0, 50.0)
                    .size(100.0, 100.0)
                    .color(Color::srgb(1.0, 0.0, 0.0)),
            ],
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
            ..Default::default()
        },
        // Overlay (phase 1): small alpha-mask group with a blue fill in a
        // different position. Whatever the overlay writes to the shared
        // foreground_buffer must NOT corrupt the main group's mask data.
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: Some(overlay_mask),
            quads: vec![
                Quad::new()
                    .at(10.0, 10.0)
                    .z(1000.0)
                    .size(30.0, 30.0)
                    .color(Color::srgb(0.0, 0.0, 1.0)),
            ],
            overlay_index: Some(0),
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
            ..Default::default()
        },
    ];

    let pixels = harness
        .render_clipped_groups(&groups, wgpu::Color::WHITE)
        .expect("Render failed");

    // Center of the main mask region — should be red (the main fill),
    // not transparent / clear / blue. Pre-fix this pixel was outside
    // the (clobbered) tiny mask and therefore the clear color.
    let (r, g, b, _a) = pixel_at(&pixels, W, 100, 100);
    assert!(
        r > 200 && g < 60 && b < 60,
        "Expected red at the main mask's center (100, 100); got rgba=({r}, {g}, {b}). \
         This usually means the overlay's mask quad clobbered the main's at \
         offset 0 in foreground_buffer."
    );

    // Center of the overlay mask region — should be blue.
    let (r, g, b, _a) = pixel_at(&pixels, W, 25, 25);
    assert!(
        b > 200 && r < 60 && g < 60,
        "Expected blue at the overlay mask's center (25, 25); got rgba=({r}, {g}, {b})."
    );

    // A pixel outside both mask regions — should not contain either fill.
    // (Outside the masked region the masked blit doesn't paint, so the
    // contents are whatever the scene target was initialized to; the
    // important thing is that neither the red nor blue fill bled out
    // here, which would indicate a mis-sized mask.)
    let (r, g, b, _a) = pixel_at(&pixels, W, 180, 180);
    assert!(
        !(r > 60 && g < 60 && b < 60),
        "Red main fill bled outside its 50..150 mask region to (180, 180); rgba=({r}, {g}, {b})."
    );
    assert!(
        !(b > 60 && r < 60 && g < 60),
        "Blue overlay fill bled outside its 10..40 mask region to (180, 180); rgba=({r}, {g}, {b})."
    );
}

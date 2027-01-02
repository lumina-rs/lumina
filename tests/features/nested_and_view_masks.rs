//! GPU integration tests for Phase 3 (nested stencil `clip_shape` masks) and
//! Phase 4 (view-masking-view via `View::mask` / `View::mask_with`).

use lumina::{
    AlignItems, Color, Filter, FlexDirection, HeadlessConfig, HeadlessContext, JustifyContent,
    MaskMode, Position, Radius, Shape, Space, Style, View, ViewMaskConfig, ViewTree,
};

fn pixel_at(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
}

// =============================================================================
// Phase 3 — Nested Stencil Masks (`clip_shape` intersection & sibling isolation)
// =============================================================================

/// Two-level and three-level nested `clip_shape` intersections:
///   outer circle (0..160) ∩ rotated square diamond (centered, 45°) ∩ horizontal pill
/// plus an unclipped sibling outside the outer circle and a depth-1 sibling
/// inside only the outer circle, verifying clean stencil restoration after pop.
#[test]
#[ignore = "requires GPU backend"]
fn nested_clip_shape_three_level_intersection_and_sibling_restoration() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(220, 160)))
        .expect("headless context");

    // Level 3 content: bright red fill covering the whole pill.
    // Clipped by:
    //   1. Circle centered at (80, 80), radius 80 -> [0..160, 0..160]
    //   2. 45°-rotated square (diamond) centered at (80, 80), side 100
    //      -> vertices at (80 ± 70.7, 80) and (80, 80 ± 70.7), half-Manhattan = 70.7
    //   3. Horizontal pill centered at (80, 80): [10..150, 55..105] (h=50, r=25),
    //      positioned at local (-20, 25) inside the 100x100 rotated diamond and
    //      counter-rotated -45° so its world box is axis-aligned around (80, 80).
    let level3_content = View::new().style(Style::new().fill().background(Color::RED));
    let level3_pill = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(-20.0)
                .top(25.0)
                .size(140.0, 50.0)
                .rotate_degrees(-45.0)
                .corner_radius(Radius::Px(25.0))
                .clip_shape(Shape::RoundedRect),
        )
        .child(level3_content);

    let level2_diamond = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(30.0)
                .top(30.0)
                .size(100.0, 100.0)
                .rotate_degrees(45.0)
                .clip_shape(Shape::RoundedRect),
        )
        .child(level3_pill);

    // Depth-1 sibling inside the circle only (top strip y=10..30, x=50..110):
    // verifies popping from depth 3 back to depth 1 does not leak inner clips.
    let depth1_sibling = View::new().style(
        Style::new()
            .position(Position::Absolute)
            .left(50.0)
            .top(10.0)
            .size(60.0, 22.0)
            .background(Color::GREEN),
    );

    let level1_circle = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(0.0)
                .top(0.0)
                .size(160.0, 160.0)
                .clip_shape(Shape::Ellipse),
        )
        .child(level2_diamond)
        .child(depth1_sibling);

    // Depth-0 sibling completely outside the circle (x=170..210, y=20..140):
    // verifies popping back to unclipped depth 0 renders normally.
    let unclipped_sibling = View::new().style(
        Style::new()
            .position(Position::Absolute)
            .left(170.0)
            .top(20.0)
            .size(40.0, 120.0)
            .background(Color::BLUE),
    );

    let root = View::new()
        .style(Style::new().size(220.0, 160.0))
        .child(level1_circle)
        .child(unclipped_sibling);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(220.0, 160.0).expect("layout");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render nested stencil");

    // 1. Center (80, 80): inside circle ∩ diamond ∩ pill -> bright red.
    let center = pixel_at(&frame, 220, 80, 80);
    assert!(
        center[0] > 230 && center[1] < 15 && center[2] < 15,
        "intersection center (80,80) must be bright red, got {center:?}"
    );

    // 2. Inside circle ∩ diamond, OUTSIDE pill: (80, 42) has |dx|+|dy| = 38 < 70.7
    //    and r = 38 < 80, but y=42 < 55 (above pill) -> MUST be black (not union!).
    let above_pill = pixel_at(&frame, 220, 80, 42);
    assert!(
        above_pill[0] < 15 && above_pill[1] < 15 && above_pill[2] < 15,
        "inside circle & diamond but above pill (80,42) must be clipped black, got {above_pill:?}"
    );

    // 3. Inside circle ∩ pill, OUTSIDE diamond: (20, 80) has dx=-60, dy=0 -> inside
    //    pill [10..150, 55..105] and circle r=60<80; let's check (20, 62):
    //    |dx| + |dy| = 60 + 18 = 78 > 70.71 (outside diamond!), inside circle (r=62.6<80),
    //    inside pill (rounded end centered at (35, 80) with r=25 -> dist=sqrt(15^2+18^2)=23.4<25).
    let outside_diamond = pixel_at(&frame, 220, 20, 62);
    assert!(
        outside_diamond[0] < 15 && outside_diamond[1] < 15 && outside_diamond[2] < 15,
        "inside circle & pill but outside rotated diamond (20,62) must be clipped black, got {outside_diamond:?}"
    );

    // 4. Depth-1 sibling inside outer circle at (80, 20) -> bright green (proves
    //    popping depth 3 -> depth 1 restored outer stencil cleanly).
    let d1_inside = pixel_at(&frame, 220, 80, 20);
    assert!(
        d1_inside[1] > 230 && d1_inside[0] < 15,
        "depth-1 sibling inside circle (80,20) must be green, got {d1_inside:?}"
    );
    // Corner of depth-1 sibling outside outer circle: (52, 11) has dx=-28, dy=-69
    // -> r = 74.5 < 80; check (15, 15) is black.
    let circle_corner = pixel_at(&frame, 220, 15, 15);
    assert!(
        circle_corner[0] < 15 && circle_corner[1] < 15 && circle_corner[2] < 15,
        "outside circle corner (15,15) must be black, got {circle_corner:?}"
    );

    // 5. Unclipped depth-0 sibling at (190, 80) -> bright blue.
    let d0_sibling = pixel_at(&frame, 220, 190, 80);
    assert!(
        d0_sibling[2] > 230 && d0_sibling[0] < 15,
        "unclipped depth-0 sibling (190,80) must be blue, got {d0_sibling:?}"
    );
}

/// Nested `clip_shape` clipping BOTH child quads AND text glyphs:
///   outer circle (0..160) ∩ inner right-half rect (80..160)
/// A wide row of white 'H' glyphs spans x=0..160 across the center; text must
/// appear ONLY inside the right semicircle (x > 84, inside circle) and NEVER
/// leak into the left half (x < 76) or outside the circle corners.
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn nested_clip_shape_clips_text_and_child_views() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(160, 160).with_text(),
    ))
    .expect("headless context");

    let text_child = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(0.0)
                .top(60.0)
                .size(160.0, 40.0)
                .background(Color::rgb(0, 80, 0)),
        )
        .text("HHHHHHHHHHHHHHHH")
        .text_color(Color::WHITE)
        .font_size(28.0);

    let inner_right_half = View::new()
        .style(
            Style::new()
                .position(Position::Absolute)
                .left(80.0)
                .top(0.0)
                .size(80.0, 160.0)
                .clip_shape(Shape::RoundedRect),
        )
        .child(text_child);

    let outer_circle = View::new()
        .style(Style::new().size(160.0, 160.0).clip_shape(Shape::Ellipse))
        .child(inner_right_half);

    let mut tree = ViewTree::new(outer_circle).expect("tree");
    ctx.layout_view_tree(&mut tree, 160.0, 160.0, 1.0)
        .expect("layout with text");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render nested stencil text");

    // Left half (x in 10..74) is inside circle but OUTSIDE inner right-half rect:
    // neither green background nor white glyphs may appear there.
    let mut max_left = 0u8;
    for y in 55..105u32 {
        for x in 10..74u32 {
            let p = pixel_at(&frame, 160, x, y);
            max_left = max_left.max(p[0]).max(p[1]).max(p[2]);
        }
    }
    assert!(
        max_left < 10,
        "left half outside inner clip_shape must hide both quad and text, max RGB={max_left}"
    );

    // Right-top corner (x in 140..158, y in 2..20) is inside inner right-half rect
    // but OUTSIDE outer circle -> must stay black.
    let corner = pixel_at(&frame, 160, 150, 10);
    assert!(
        corner[0] < 10 && corner[1] < 10 && corner[2] < 10,
        "outside outer circle at (150,10) must be black, got {corner:?}"
    );

    // Right semicircle interior (x in 86..140, y in 60..98) MUST contain visible
    // white text glyphs AND green child background.
    let mut white_glyph_px = 0usize;
    let mut green_bg_px = 0usize;
    for y in 60..98u32 {
        for x in 86..140u32 {
            let p = pixel_at(&frame, 160, x, y);
            if p[0] > 180 && p[1] > 180 && p[2] > 180 {
                white_glyph_px += 1;
            } else if p[1] > 50 && p[0] < 15 {
                green_bg_px += 1;
            }
        }
    }
    assert!(
        white_glyph_px > 30,
        "expected visible white text inside nested clip_shape intersection, found {white_glyph_px}"
    );
    assert!(
        green_bg_px > 50,
        "expected visible green child background inside intersection, found {green_bg_px}"
    );
}

// =============================================================================
// Phase 4 — View-Masking-View (`View::mask` & `View::mask_with`)
// =============================================================================

/// View-masking-view with a gradient view fade mask in BOTH Alpha and Luminance modes.
#[test]
#[ignore = "requires GPU backend"]
fn view_mask_gradient_fade_alpha_and_luminance_modes() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(160, 64)))
        .expect("headless context");

    // Alpha mode: horizontal gradient from opaque white -> transparent white.
    let alpha_mask = View::new().style(
        Style::new()
            .fill()
            .gradient(Color::WHITE, Color::TRANSPARENT),
    );
    let alpha_root = View::new()
        .style(Style::new().size(160.0, 64.0).background(Color::RED))
        .mask(alpha_mask);

    let mut tree = ViewTree::new(alpha_root).expect("alpha tree");
    tree.compute_layout(160.0, 64.0).expect("layout");
    let alpha_frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render alpha view mask");

    let left = pixel_at(&alpha_frame, 160, 1, 32);
    let mid = pixel_at(&alpha_frame, 160, 80, 32);
    let right = pixel_at(&alpha_frame, 160, 159, 32);
    assert!(
        left[0] > 240 && right[0] < 18 && left[0] > mid[0] && mid[0] > right[0],
        "alpha gradient view mask must fade red smoothly left->right: left={left:?}, mid={mid:?}, right={right:?}"
    );

    // Luminance mode: opaque black -> opaque white gradient view.
    let lum_mask = View::new().style(Style::new().fill().gradient(Color::BLACK, Color::WHITE));
    let lum_root = View::new()
        .style(Style::new().size(160.0, 64.0).background(Color::GREEN))
        .mask_with(lum_mask, ViewMaskConfig::new().mode(MaskMode::Luminance));

    let mut lum_tree = ViewTree::new(lum_root).expect("lum tree");
    lum_tree.compute_layout(160.0, 64.0).expect("layout");
    let lum_frame = ctx
        .render_view_tree(&lum_tree, wgpu::Color::BLACK)
        .expect("render luminance view mask");

    let l_left = pixel_at(&lum_frame, 160, 0, 32);
    let l_mid = pixel_at(&lum_frame, 160, 80, 32);
    let l_right = pixel_at(&lum_frame, 160, 159, 32);
    assert!(
        l_left[1] < 18 && l_right[1] > 240 && l_left[1] < l_mid[1] && l_mid[1] < l_right[1],
        "luminance gradient view mask must fade green smoothly black->white: left={l_left:?}, mid={l_mid:?}, right={l_right:?}"
    );
}

/// View-masking-view with a TEXT view as the mask: a bright red->blue gradient
/// shines ONLY through the letterforms of "III", leaving surrounding pixels black.
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn view_mask_text_view_cuts_gradient_to_letterforms() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(180, 80).with_text(),
    ))
    .expect("headless context");

    let text_mask = View::new()
        .style(
            Style::new()
                .fill()
                .align(AlignItems::Center)
                .justify(JustifyContent::Center),
        )
        .child(
            View::new()
                .text("LUMINA")
                .text_color(Color::WHITE)
                .font_size(40.0),
        );

    let root = View::new()
        .style(
            Style::new()
                .size(180.0, 80.0)
                .gradient(Color::RED, Color::BLUE),
        )
        .mask(text_mask);

    let mut tree = ViewTree::new(root).expect("tree");
    ctx.layout_view_tree(&mut tree, 180.0, 80.0, 1.0)
        .expect("layout with text");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render text-as-mask");

    // Corners outside the text must be completely masked out (black).
    for (x, y) in [(4, 4), (175, 4), (4, 75), (175, 75)] {
        let p = pixel_at(&frame, 180, x, y);
        assert!(
            p[0] < 10 && p[1] < 10 && p[2] < 10,
            "corner ({x},{y}) outside text mask must be black, got {p:?}"
        );
    }

    // Left half of the text should have bright red-dominant letterform pixels,
    // right half should have bright blue-dominant letterform pixels, and the
    // background between strokes should remain dark.
    let mut red_letter_px = 0usize;
    let mut blue_letter_px = 0usize;
    let mut dark_interior_px = 0usize;
    for y in 16..64u32 {
        for x in 12..90u32 {
            let p = pixel_at(&frame, 180, x, y);
            if p[0] > 120 && p[0] > p[2] {
                red_letter_px += 1;
            } else if p[0] < 10 && p[2] < 10 {
                dark_interior_px += 1;
            }
        }
        for x in 90..168u32 {
            let p = pixel_at(&frame, 180, x, y);
            if p[2] > 120 && p[2] > p[0] {
                blue_letter_px += 1;
            }
        }
    }
    assert!(
        red_letter_px > 40,
        "expected red-tinted gradient pixels through left letterforms, found {red_letter_px}"
    );
    assert!(
        blue_letter_px > 40,
        "expected blue-tinted gradient pixels through right letterforms, found {blue_letter_px}"
    );
    assert!(
        dark_interior_px > 200,
        "expected masked dark gaps around letterforms, found {dark_interior_px}"
    );
}

/// Composed multi-child mask view + `invert`, `blur`, and `Filter::DropShadow`
/// silhouette following!
#[test]
#[ignore = "requires GPU backend"]
fn view_mask_composed_children_invert_blur_and_drop_shadow() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(160, 160)))
        .expect("headless context");

    // 1. Composed multi-child mask (two separated white circles inside 120x120)
    //    with Filter::DropShadow -> shadow must follow BOTH circles, NOT the
    //    unmasked rectangular element bounds.
    let two_dots_mask = View::new()
        .style(
            Style::new()
                .fill()
                .flex_direction(FlexDirection::Row)
                .align(AlignItems::Center)
                .justify(JustifyContent::SpaceAround),
        )
        .child(
            View::new().style(
                Style::new()
                    .size(40.0, 40.0)
                    .background(Color::WHITE)
                    .shape(Shape::Ellipse),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .size(40.0, 40.0)
                    .background(Color::WHITE)
                    .shape(Shape::Ellipse),
            ),
        );

    let masked = View::new()
        .style(
            Style::new()
                .size(120.0, 120.0)
                .background(Color::RED)
                .filter(Filter::DropShadow {
                    offset: [0.0, 22.0],
                    blur: 2.0,
                    color: Color::BLUE,
                }),
        )
        .mask(two_dots_mask);

    let root = View::new()
        .style(Style::new().size(160.0, 160.0).padding(Space::Px(20.0)))
        .child(masked);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(160.0, 160.0).expect("layout");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render composed mask + drop shadow");

    // Element box is [20..140, 20..140]. SpaceAround places two 40px dots
    // centered at x = 20 + 30 = 50 and x = 20 + 90 = 110, both at y = 80.
    let dot1 = pixel_at(&frame, 160, 50, 80);
    let dot2 = pixel_at(&frame, 160, 110, 80);
    let gap = pixel_at(&frame, 160, 80, 80);
    let dot1_shadow = pixel_at(&frame, 160, 50, 108);
    let gap_shadow = pixel_at(&frame, 160, 80, 108);
    assert!(
        dot1[0] > 230 && dot2[0] > 230,
        "both mask circles must reveal red content: dot1={dot1:?}, dot2={dot2:?}"
    );
    assert!(
        gap[0] < 10 && gap[1] < 10 && gap[2] < 10,
        "gap between mask circles must be masked black, got {gap:?}"
    );
    assert!(
        dot1_shadow[2] > 180 && dot1_shadow[0] < 20,
        "blue drop shadow must appear below circle 1 at (50,108), got {dot1_shadow:?}"
    );
    assert!(
        gap_shadow[2] < 15,
        "gap between circles must NOT cast a drop shadow at (80,108), got {gap_shadow:?}"
    );

    // 2. Invert + Blur: left half mask with invert=true and blur=16.
    //    Right half becomes visible red, left half black, center x=76 feathers smoothly.
    let half_mask = View::new()
        .style(Style::new().fill())
        .child(View::new().style(Style::new().size(80.0, 160.0).background(Color::WHITE)));
    let inv_blur_root = View::new()
        .style(Style::new().size(160.0, 160.0).background(Color::RED))
        .mask_with(half_mask, ViewMaskConfig::new().invert().blur(16.0));
    let mut inv_tree = ViewTree::new(inv_blur_root).expect("inv blur tree");
    inv_tree.compute_layout(160.0, 160.0).expect("layout");
    let inv_frame = ctx
        .render_view_tree(&inv_tree, wgpu::Color::BLACK)
        .expect("render inverted blurred mask");

    let far_left = pixel_at(&inv_frame, 160, 10, 80);
    let edge_feather = pixel_at(&inv_frame, 160, 76, 80);
    let far_right = pixel_at(&inv_frame, 160, 150, 80);
    assert!(
        far_left[0] < 15 && far_right[0] > 230,
        "inverted mask must hide left and show right: left={far_left:?}, right={far_right:?}"
    );
    assert!(
        edge_feather[0] > 25 && edge_feather[0] < 230,
        "blurred inverted mask must feather across edge at x=76, got {edge_feather:?}"
    );
}

/// Mutating a mask view on frame 2 must bust both `LayerFilterCache` and
/// `DamageTracker` so the updated mask renders immediately.
#[test]
#[ignore = "requires GPU backend"]
fn view_mask_mutation_invalidates_cache_and_damage() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(128, 64)))
        .expect("headless context");

    let make_scene = |mask_on_left: bool| {
        let mask_child = View::new().style(
            Style::new()
                .position(Position::Absolute)
                .left(if mask_on_left { 0.0 } else { 64.0 })
                .top(0.0)
                .size(64.0, 64.0)
                .background(Color::WHITE),
        );
        View::new()
            .key("animated-masked-card")
            .style(Style::new().size(128.0, 64.0).background(Color::RED))
            .mask(View::new().style(Style::new().fill()).child(mask_child))
    };

    let mut tree = ViewTree::new(make_scene(true)).expect("tree");
    tree.compute_layout(128.0, 64.0).expect("layout 1");
    let frame1 = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render frame 1");
    assert!(pixel_at(&frame1, 128, 32, 32)[0] > 230);
    assert!(pixel_at(&frame1, 128, 96, 32)[0] < 10);

    // Frame 2: mask shifts from left half to right half.
    tree.set_root(make_scene(false)).expect("set_root");
    tree.compute_layout(128.0, 64.0).expect("layout 2");
    let frame2 = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render frame 2");
    let left2 = pixel_at(&frame2, 128, 32, 32);
    let right2 = pixel_at(&frame2, 128, 96, 32);
    assert!(
        left2[0] < 10 && right2[0] > 230,
        "frame 2 must invalidate cache & damage after mask mutation: left={left2:?}, right={right2:?}"
    );
}

/// 2× HiDPI scale factor parity for both nested `clip_shape` and `View::mask`.
#[test]
#[ignore = "requires GPU backend"]
fn nested_clip_shape_and_view_mask_2x_hidpi_parity() {
    // 200x100 logical at 2x scale = 400x200 physical framebuffer.
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(400, 200).scale_factor(2.0),
    ))
    .expect("headless context 2x");

    // Left half [0..100, 0..100] logical -> [0..200, 0..200] physical:
    //   nested clip_shape (circle ∩ inner square [25..75, 25..75]).
    let nested_stencil = View::new()
        .style(Style::new().size(100.0, 100.0).clip_shape(Shape::Ellipse))
        .child(
            View::new()
                .style(
                    Style::new()
                        .position(Position::Absolute)
                        .left(25.0)
                        .top(25.0)
                        .size(50.0, 50.0)
                        .clip_shape(Shape::RoundedRect),
                )
                .child(View::new().style(Style::new().size(100.0, 100.0).background(Color::RED))),
        );

    // Right half [100..200, 0..100] logical -> [200..400, 0..200] physical:
    //   View::mask with centered 50x50 circle view.
    let view_masked = View::new()
        .style(Style::new().size(100.0, 100.0).background(Color::GREEN))
        .mask(
            View::new()
                .style(
                    Style::new()
                        .fill()
                        .align(AlignItems::Center)
                        .justify(JustifyContent::Center),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .size(50.0, 50.0)
                            .background(Color::WHITE)
                            .shape(Shape::Ellipse),
                    ),
                ),
        );

    let root = View::new()
        .style(
            Style::new()
                .size(200.0, 100.0)
                .flex_direction(FlexDirection::Row),
        )
        .child(nested_stencil)
        .child(view_masked);

    let mut tree = ViewTree::new(root).expect("tree");
    tree.set_scale_factor(2.0);
    tree.compute_layout(200.0, 100.0).expect("layout 2x");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render 2x");

    let phys_w = 400u32;
    // Left half nested stencil: logical (50, 50) -> physical (100, 100) is red;
    // logical (15, 50) -> physical (30, 100) is outside inner square -> black.
    assert!(
        pixel_at(&frame, phys_w, 100, 100)[0] > 230,
        "2x nested stencil center must be red"
    );
    assert!(
        pixel_at(&frame, phys_w, 30, 100)[0] < 10,
        "2x nested stencil outside inner square must be black"
    );

    // Right half view mask: logical (150, 50) -> physical (300, 100) is green;
    // logical (110, 10) -> physical (220, 20) is outside centered 50x50 circle -> black.
    assert!(
        pixel_at(&frame, phys_w, 300, 100)[1] > 230,
        "2x view mask center must be green"
    );
    assert!(
        pixel_at(&frame, phys_w, 220, 20)[1] < 10,
        "2x view mask corner must be black"
    );
}

/// Multiple `View::mask` layers in one frame reuse the single-slot
/// `view_mask_pool` (`TARGETS_PER_VIEW_MASK = 1`) cleanly without clobbering.
#[test]
#[ignore = "requires GPU backend"]
fn multiple_view_masked_layers_in_one_frame() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(240, 80)))
        .expect("headless context");

    let mut row = View::new().style(
        Style::new()
            .size(240.0, 80.0)
            .flex_direction(FlexDirection::Row),
    );
    let colors = [Color::RED, Color::GREEN, Color::BLUE];
    for color in colors {
        let card = View::new()
            .style(Style::new().size(80.0, 80.0).background(color))
            .mask(
                View::new()
                    .style(
                        Style::new()
                            .fill()
                            .align(AlignItems::Center)
                            .justify(JustifyContent::Center),
                    )
                    .child(
                        View::new().style(
                            Style::new()
                                .size(48.0, 48.0)
                                .background(Color::WHITE)
                                .shape(Shape::Ellipse),
                        ),
                    ),
            );
        row = row.child(card);
    }

    let mut tree = ViewTree::new(row).expect("tree");
    tree.compute_layout(240.0, 80.0).expect("layout");
    let frame = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render 3 view-masked layers");

    assert!(pixel_at(&frame, 240, 40, 40)[0] > 230, "card 0 center red");
    assert!(pixel_at(&frame, 240, 4, 4)[0] < 10, "card 0 corner black");
    assert!(
        pixel_at(&frame, 240, 120, 40)[1] > 230,
        "card 1 center green"
    );
    assert!(pixel_at(&frame, 240, 84, 4)[1] < 10, "card 1 corner black");
    assert!(
        pixel_at(&frame, 240, 200, 40)[2] > 230,
        "card 2 center blue"
    );
    assert!(pixel_at(&frame, 240, 164, 4)[2] < 10, "card 2 corner black");
}

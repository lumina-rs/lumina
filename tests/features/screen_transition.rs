//! Screen-transition compositing tests through the headless renderer.
//!
//! Verifies that [`ScreenTransition`] composites two whole screens correctly at
//! a mid-transition frame: the on-top screen occludes the beneath screen
//! (including its text) where they overlap, each screen sits at the
//! direction-derived offset, and the endpoints (`progress` 0 and 1) show exactly
//! one screen. These exercise the live render path
//! ([`lumina::HeadlessFrame::animated_view_tree`]) and the shared
//! `collect_screen_transition_render_data` the renderer also uses.

use lumina::api::{Color, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle, ViewTree};
use lumina::{Space, Transition};

const W: u32 = 400;
const H: u32 = 300;
const BG: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.05,
    b: 0.08,
    a: 1.0,
};

fn red() -> Color {
    Color::srgb(0.9, 0.15, 0.15)
}
fn green() -> Color {
    Color::srgb(0.15, 0.8, 0.2)
}

/// A screen that fills the viewport with a solid color.
fn solid_screen(color: Color) -> ViewTree {
    let view = View::new().with_style(|s| {
        s.background(color)
            .width_percent(100.0)
            .height_percent(100.0)
    });
    ViewTree::new(view).expect("screen tree")
}

/// A screen filled with `color` and packed with large white text, so a screen
/// composited on top of it must occlude visible glyphs.
fn texty_screen(color: Color) -> ViewTree {
    let mut rows = Vec::new();
    for row in 0..8 {
        rows.push(
            View::new()
                .text(format!("OUTGOING SCREEN TEXT ROW {row}"))
                .font_size(20.0)
                .text_color(Color::WHITE)
                .with_style(|s| s.padding(Space::Px(6.0))),
        );
    }
    let view = View::new()
        .with_style(|s| {
            s.background(color)
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(4.0))
        })
        .children(rows);
    ViewTree::new(view).expect("texty screen tree")
}

fn empty_main() -> ViewTree {
    let view = View::new().with_style(|s| {
        s.background(Color::srgb(0.05, 0.05, 0.08))
            .width_percent(100.0)
            .height_percent(100.0)
    });
    ViewTree::new(view).expect("main tree")
}

/// A screen filled with `color` whose white text carries a large `z_index`
/// (accumulating past the per-layer z-band span). Without the producer's z-clamp
/// this text would escape its layer and bleed over the other screen; with it, the
/// text stays pinned to its own layer.
fn high_z_texty_screen(color: Color) -> ViewTree {
    let mut rows = Vec::new();
    for row in 0..8 {
        rows.push(
            View::new()
                .text(format!("HIGH-Z TEXT ROW {row}"))
                .font_size(20.0)
                .text_color(Color::WHITE)
                .with_style(|s| s.padding(Space::Px(6.0)).z_index(300.0)),
        );
    }
    let view = View::new()
        .with_style(|s| {
            s.background(color)
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(4.0))
        })
        .children(rows);
    ViewTree::new(view).expect("high-z screen tree")
}

/// Lays out the main tree and both screen trees at the viewport size.
fn layout_all(ctx: &mut HeadlessContext, main: &mut ViewTree, screens: &mut [&mut ViewTree]) {
    let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
    main.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("main layout");
    for s in screens {
        s.compute_layout_with_text(W as f32, H as f32, measurer)
            .expect("screen layout");
    }
}

fn px(pixels: &[u8], x: u32, y: u32) -> (u8, u8, u8) {
    let idx = ((y * W + x) * 4) as usize;
    (pixels[idx], pixels[idx + 1], pixels[idx + 2])
}

fn ctx() -> HeadlessContext {
    let config = HeadlessConfig::new(W, H).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("HeadlessContext")
}

// =============================================================================
// Push: incoming slides in over the trailing edge, outgoing parallaxes beneath
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn push_midpoint_composites_both_screens() {
    let mut ctx = ctx();
    let mut main = empty_main();
    let mut outgoing = solid_screen(red());
    let mut incoming = solid_screen(green());
    layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);

    // Mid-transition push. At progress 0.5 (LTR, vw = 400):
    //   incoming (green, on top) offset_x = +200 → spans [200, 600]
    //   outgoing (red, beneath)  offset_x = -60  → spans [-60, 340]
    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        Transition::SMOOTH,
    );
    st.progress = 0.5;
    main.begin_screen_transition(st);

    let pixels = ctx
        .frame(BG)
        .animated_view_tree(&main)
        .render()
        .expect("render");

    // Left region: only the outgoing (red) screen.
    let (r, g, b) = px(&pixels, 40, 150);
    assert!(
        r > 120 && r > g && r > b,
        "left should be outgoing red, got ({r},{g},{b})"
    );

    // Overlap region (x=300 ∈ both): incoming on top must occlude outgoing.
    let (r, g, b) = px(&pixels, 300, 150);
    assert!(
        g > 120 && g > r && g > b,
        "overlap should be incoming green (occludes outgoing), got ({r},{g},{b})"
    );

    // Right region (x=370): incoming only (outgoing ended at 340).
    let (r, g, b) = px(&pixels, 370, 150);
    assert!(
        g > 120 && g > r && g > b,
        "right should be incoming green, got ({r},{g},{b})"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn push_incoming_occludes_outgoing_text() {
    let mut ctx = ctx();
    let mut main = empty_main();
    let mut outgoing = texty_screen(red()); // red bg + white text
    let mut incoming = solid_screen(green()); // opaque green, no text
    layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);

    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        Transition::SMOOTH,
    );
    st.progress = 0.5;
    main.begin_screen_transition(st);

    let pixels = ctx
        .frame(BG)
        .animated_view_tree(&main)
        .render()
        .expect("render");

    // Where incoming covers the outgoing screen (x≥200), no white text from the
    // outgoing screen may bleed through. Scan the overlap band for white pixels.
    let mut white = 0;
    for y in 0..H {
        for x in 220..330 {
            let (r, g, b) = px(&pixels, x, y);
            if r > 200 && g > 200 && b > 200 {
                white += 1;
            }
        }
    }
    assert_eq!(
        white, 0,
        "outgoing screen text bled through the incoming screen ({white} white px)"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn push_endpoints_show_single_screen() {
    let mut ctx = ctx();

    // progress 0.0 → outgoing at identity fills the viewport (incoming offscreen right).
    {
        let mut main = empty_main();
        let mut outgoing = solid_screen(red());
        let mut incoming = solid_screen(green());
        layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);
        let mut st = ScreenTransition::new(
            outgoing,
            incoming,
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        st.progress = 0.0;
        main.begin_screen_transition(st);
        let pixels = ctx
            .frame(BG)
            .animated_view_tree(&main)
            .render()
            .expect("render");
        let (r, g, b) = px(&pixels, 200, 150);
        assert!(
            r > 120 && r > g && r > b,
            "progress 0 should be all red, got ({r},{g},{b})"
        );
    }

    // progress 1.0 → incoming at identity fills the viewport.
    {
        let mut main = empty_main();
        let mut outgoing = solid_screen(red());
        let mut incoming = solid_screen(green());
        layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);
        let mut st = ScreenTransition::new(
            outgoing,
            incoming,
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        st.progress = 1.0;
        main.begin_screen_transition(st);
        let pixels = ctx
            .frame(BG)
            .animated_view_tree(&main)
            .render()
            .expect("render");
        let (r, g, b) = px(&pixels, 200, 150);
        assert!(
            g > 120 && g > r && g > b,
            "progress 1 should be all green, got ({r},{g},{b})"
        );
    }
}

// =============================================================================
// Pop: outgoing slides out on top, incoming parallaxes back in beneath
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn pop_midpoint_outgoing_on_top() {
    let mut ctx = ctx();
    let mut main = empty_main();
    let mut outgoing = solid_screen(red());
    let mut incoming = solid_screen(green());
    layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);

    // Pop at progress 0.5: outgoing (red, on top) offset_x = +200 → [200,600];
    // incoming (green, beneath) offset_x = -60 → [-60,340].
    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Pop,
        Transition::SMOOTH,
    );
    st.progress = 0.5;
    main.begin_screen_transition(st);

    let pixels = ctx
        .frame(BG)
        .animated_view_tree(&main)
        .render()
        .expect("render");

    // Left: incoming only (green).
    let (r, g, b) = px(&pixels, 40, 150);
    assert!(
        g > 120 && g > r && g > b,
        "left should be incoming green, got ({r},{g},{b})"
    );

    // Overlap (x=300): outgoing on top occludes incoming → red.
    let (r, g, b) = px(&pixels, 300, 150);
    assert!(
        r > 120 && r > g && r > b,
        "overlap should be outgoing red (on top), got ({r},{g},{b})"
    );
}

// =============================================================================
// Clipped render path: the same scenarios through render_clipped_view_tree,
// which routes screen-transition groups into the compositor's dedicated
// screen-transition phases (between the main phase and overlays). These prove
// the phasing occludes correctly with no depth buffer.
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn clipped_push_midpoint_composites_both_screens() {
    let mut ctx = ctx();
    let mut main = empty_main();
    let mut outgoing = solid_screen(red());
    let mut incoming = solid_screen(green());
    layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);

    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        Transition::SMOOTH,
    );
    st.progress = 0.5;
    main.begin_screen_transition(st);

    let pixels = ctx.render_clipped_view_tree(&main, BG).expect("render");

    let (r, g, b) = px(&pixels, 40, 150);
    assert!(
        r > 120 && r > g && r > b,
        "left should be outgoing red, got ({r},{g},{b})"
    );
    let (r, g, b) = px(&pixels, 300, 150);
    assert!(
        g > 120 && g > r && g > b,
        "overlap should be incoming green (occludes outgoing), got ({r},{g},{b})"
    );
    let (r, g, b) = px(&pixels, 370, 150);
    assert!(
        g > 120 && g > r && g > b,
        "right should be incoming green, got ({r},{g},{b})"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn clipped_push_incoming_occludes_outgoing_text() {
    let mut ctx = ctx();
    let mut main = empty_main();
    let mut outgoing = texty_screen(red());
    let mut incoming = solid_screen(green());
    layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);

    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        Transition::SMOOTH,
    );
    st.progress = 0.5;
    main.begin_screen_transition(st);

    let pixels = ctx.render_clipped_view_tree(&main, BG).expect("render");

    // The dedicated screen phases must make the incoming screen's background
    // occlude the outgoing screen's white text where they overlap.
    let mut white = 0;
    for y in 0..H {
        for x in 220..330 {
            let (r, g, b) = px(&pixels, x, y);
            if r > 200 && g > 200 && b > 200 {
                white += 1;
            }
        }
    }
    assert_eq!(
        white, 0,
        "outgoing text bled through incoming screen in the clipped path ({white} white px)"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn clipped_pop_midpoint_outgoing_on_top() {
    let mut ctx = ctx();
    let mut main = empty_main();
    let mut outgoing = solid_screen(red());
    let mut incoming = solid_screen(green());
    layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);

    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Pop,
        Transition::SMOOTH,
    );
    st.progress = 0.5;
    main.begin_screen_transition(st);

    let pixels = ctx.render_clipped_view_tree(&main, BG).expect("render");

    let (r, g, b) = px(&pixels, 40, 150);
    assert!(
        g > 120 && g > r && g > b,
        "left should be incoming green, got ({r},{g},{b})"
    );
    let (r, g, b) = px(&pixels, 300, 150);
    assert!(
        r > 120 && r > g && r > b,
        "overlap should be outgoing red (on top), got ({r},{g},{b})"
    );
}

// =============================================================================
// Regression: a screen's high internal z-index must not lift its content out of
// its layer (clamped into the layer's z-band by the collectors). Before the
// clamp, back-screen text at z_index 300 escaped into the front screen's phase
// (clipped path) or sorted over the front screen (flat path), bleeding through.
// =============================================================================

fn assert_no_back_text_bleed(pixels: &[u8]) {
    // The incoming (green) screen covers x>=200 at progress 0.5; no white text
    // from the beneath (red) screen may show there.
    let mut white = 0;
    for y in 0..H {
        for x in 220..330 {
            let (r, g, b) = px(pixels, x, y);
            if r > 200 && g > 200 && b > 200 {
                white += 1;
            }
        }
    }
    assert_eq!(
        white, 0,
        "high-z back-screen text bled over the front screen ({white} white px)"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn high_z_back_text_stays_in_layer_both_paths() {
    let mut ctx = ctx();

    for clipped in [false, true] {
        let mut main = empty_main();
        let mut outgoing = high_z_texty_screen(red());
        let mut incoming = solid_screen(green());
        layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);
        let mut st = ScreenTransition::new(
            outgoing,
            incoming,
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        st.progress = 0.5;
        main.begin_screen_transition(st);

        let pixels = if clipped {
            ctx.render_clipped_view_tree(&main, BG).expect("render")
        } else {
            ctx.frame(BG)
                .animated_view_tree(&main)
                .render()
                .expect("render")
        };
        assert_no_back_text_bleed(&pixels);
    }
}

// =============================================================================
// Regression: a screen composites whether or not it owns quads. A screen whose
// only content is text (or whose quads were lifted into the shared-element
// phase) contributes no quad group, so counting the compositor's screen phases
// from the groups alone left it with no phase — the clipped path then indexed
// the text plan past its end for the top screen and silently dropped both
// screens' glyphs.
// =============================================================================

/// A screen with no background and no quads at all: one white label, pushed
/// `top` logical pixels down so the two screens' text occupies disjoint bands.
fn text_only_screen(label: &str, top: f32) -> ViewTree {
    let view = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding_top(Space::Px(top))
                .padding_left(Space::Px(20.0))
        })
        .child(
            View::new()
                .text(label)
                .font_size(40.0)
                .text_color(Color::WHITE),
        );
    ViewTree::new(view).expect("text-only screen tree")
}

/// The brightest pixel in the horizontal band `y ∈ [y0, y1)`, as (r, g, b).
fn brightest_in_band(pixels: &[u8], y0: u32, y1: u32) -> (u8, u8, u8) {
    let mut best = (0u8, 0u8, 0u8);
    for y in y0..y1 {
        for x in 0..W {
            let p = px(pixels, x, y);
            if u32::from(p.0) + u32::from(p.1) + u32::from(p.2)
                > u32::from(best.0) + u32::from(best.1) + u32::from(best.2)
            {
                best = p;
            }
        }
    }
    best
}

#[test]
#[ignore = "requires GPU backend"]
fn clipped_text_only_screens_both_draw_their_text() {
    let mut ctx = ctx();
    let mut main = empty_main();
    let mut outgoing = text_only_screen("OUTGOING", 30.0);
    let mut incoming = text_only_screen("INCOMING", 190.0);
    layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);

    // A cross-dissolve: both screens sit at their laid-out position, so each
    // one's band is exactly where its label was laid out.
    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::Fade,
        NavDirection::Push,
        Transition::SMOOTH,
    );
    st.progress = 0.5;
    main.begin_screen_transition(st);

    let pixels = ctx.render_clipped_view_tree(&main, BG).expect("render");

    let (r, g, b) = brightest_in_band(&pixels, 30, 90);
    assert!(
        r > 100 && g > 100 && b > 100,
        "outgoing text-only screen drew no glyphs; brightest was ({r},{g},{b})"
    );
    let (r, g, b) = brightest_in_band(&pixels, 190, 250);
    assert!(
        r > 100 && g > 100 && b > 100,
        "incoming text-only screen drew no glyphs; brightest was ({r},{g},{b})"
    );
}

/// A destination screen combining solid background, rounded overflow-clipped
/// card, accent quad, and text — used to verify a settled transition matches
/// the destination tree drawn alone at both 1× and 2× scale.
fn rich_destination_screen() -> ViewTree {
    let card = View::new()
        .with_style(|s| {
            s.width(220.0)
                .height(140.0)
                .padding(Space::Px(16.0))
                .column()
                .gap(Space::Px(10.0))
                .background(Color::srgb(0.18, 0.24, 0.42))
                .corner_radius(lumina::Radius::Px(14.0))
                .overflow(lumina::api::Overflow::Hidden)
        })
        .child(
            View::new()
                .text("Destination Screen")
                .font_size(20.0)
                .text_color(Color::WHITE),
        )
        .child(View::new().with_style(|s| {
            s.width(120.0)
                .height(36.0)
                .background(Color::srgb(0.9, 0.55, 0.15))
                .corner_radius(lumina::Radius::Px(8.0))
        }));

    let root = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .background(Color::srgb(0.10, 0.13, 0.20))
                .padding(Space::Px(32.0))
        })
        .child(card);
    ViewTree::new(root).expect("destination screen tree")
}

/// Two routes, one picture (and 2× offscreen-target invariant): a settled
/// screen transition (`progress = 1.0`, rendered through the screen snapshot
/// layer target and composited into the scene) equals the destination tree
/// drawn directly, at both 1× and 2× scale.
#[test]
#[ignore = "requires GPU backend"]
fn settled_screen_transition_equals_destination_tree_at_1x_and_2x() {
    for scale in [1.0f32, 2.0] {
        let pw = (W as f32 * scale) as u32;
        let ph = (H as f32 * scale) as u32;
        let make_ctx = || {
            let config = HeadlessConfig::new(pw, ph).with_text();
            let mut ctx =
                pollster::block_on(HeadlessContext::new(config)).expect("headless context");
            ctx.compositor_mut().set_scale_factor(scale);
            ctx
        };

        // Route A: destination tree drawn directly.
        let direct = {
            let mut ctx = make_ctx();
            let mut dest = rich_destination_screen();
            dest.set_scale_factor(scale);
            let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
            dest.compute_layout_with_text(W as f32, H as f32, measurer)
                .expect("dest layout");
            ctx.render_clipped_view_tree(&dest, BG)
                .expect("direct render")
        };

        // Route B: settled screen transition (progress = 1.0) through offscreen
        // transition screen target + composite_screen.
        let transitioned = {
            let mut ctx = make_ctx();
            let mut main = empty_main();
            let mut outgoing = texty_screen(red());
            let mut incoming = rich_destination_screen();
            main.set_scale_factor(scale);
            outgoing.set_scale_factor(scale);
            incoming.set_scale_factor(scale);
            layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);
            let mut st = ScreenTransition::new(
                outgoing,
                incoming,
                ScreenTransitionStyle::slide(),
                NavDirection::Push,
                Transition::SMOOTH,
            );
            st.progress = 1.0;
            main.begin_screen_transition(st);
            ctx.render_clipped_view_tree(&main, BG)
                .expect("transition render")
        };

        crate::common::assert_renders_agree(
            &format!("settled_screen_transition_{scale}x"),
            ("direct", &direct),
            ("transitioned", &transitioned),
            (pw, ph),
            1,
            "target/test_output/screen_transition",
        );
    }
}

/// A screen with a capsule-clipped blurred highlight and a filtered text label.
fn filtered_screen(bg: Color, label: &str) -> ViewTree {
    use lumina::api::{Filter, Overflow, Position};

    let glow = View::new().with_style(|s| {
        s.position(Position::Absolute)
            .left(14.0)
            .right(14.0)
            .bottom(5.0)
            .height(12.0)
            .corner_radius(lumina::Radius::Px(12.0))
            .background(Color::rgba(255, 255, 255, 180))
            .filter(Filter::Blur(2.0))
    });
    let pill = View::new()
        .with_style(|s| {
            s.width(150.0)
                .height(40.0)
                .corner_radius(lumina::Radius::Px(20.0))
                .overflow(Overflow::Hidden)
                .background(Color::rgb(20, 95, 195))
        })
        .child(glow);
    let blurred_label = View::new()
        .text(label)
        .font_size(18.0)
        .text_color(Color::WHITE)
        .with_style(|s| {
            s.padding(Space::Px(8.0))
                .background(Color::rgb(40, 55, 85))
                .corner_radius(lumina::Radius::Px(6.0))
                .filter(Filter::Blur(1.5))
        });
    let root = View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(14.0))
                .padding(Space::Px(32.0))
                .background(bg)
        })
        .child(pill)
        .child(blurred_label);
    ViewTree::new(root).expect("filtered screen tree")
}

/// Two routes, one picture (and 2× offscreen-target invariant): a settled
/// transition screen holding both a rounded-clipped blurred highlight and
/// filtered text matches the direct render at 1× and 2× scale — even when the
/// outgoing screen has an identically placed filtered label (verifying
/// per-screen filtered-text routing).
#[test]
#[ignore = "requires GPU backend"]
fn filtered_screen_transition_matches_direct_at_1x_and_2x() {
    for scale in [1.0f32, 2.0] {
        let pw = (W as f32 * scale) as u32;
        let ph = (H as f32 * scale) as u32;
        let make_ctx = || {
            let config = HeadlessConfig::new(pw, ph).with_text();
            let mut ctx =
                pollster::block_on(HeadlessContext::new(config)).expect("headless context");
            ctx.compositor_mut().set_scale_factor(scale);
            ctx
        };

        let direct = {
            let mut ctx = make_ctx();
            let mut dest = filtered_screen(Color::rgb(18, 24, 38), "Incoming Label");
            dest.set_scale_factor(scale);
            let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
            dest.compute_layout_with_text(W as f32, H as f32, measurer)
                .expect("dest layout");
            ctx.render_clipped_view_tree(&dest, BG)
                .expect("direct render")
        };

        let transitioned = {
            let mut ctx = make_ctx();
            let mut main = empty_main();
            // Same layout and filter bounds on outgoing and incoming screens.
            let mut outgoing = filtered_screen(Color::rgb(65, 22, 24), "Outgoing Label");
            let mut incoming = filtered_screen(Color::rgb(18, 24, 38), "Incoming Label");
            main.set_scale_factor(scale);
            outgoing.set_scale_factor(scale);
            incoming.set_scale_factor(scale);
            layout_all(&mut ctx, &mut main, &mut [&mut outgoing, &mut incoming]);
            let mut st = ScreenTransition::new(
                outgoing,
                incoming,
                ScreenTransitionStyle::slide(),
                NavDirection::Push,
                Transition::SMOOTH,
            );
            st.progress = 1.0;
            main.begin_screen_transition(st);
            let pixels = ctx
                .render_clipped_view_tree(&main, BG)
                .expect("transition render");
            assert!(
                ctx.last_fidelity_report().is_complete(),
                "filtered transition dropped content: {}",
                ctx.last_fidelity_report()
            );
            pixels
        };

        crate::common::assert_renders_agree(
            &format!("filtered_screen_transition_{scale}x"),
            ("direct", &direct),
            ("transitioned", &transitioned),
            (pw, ph),
            1,
            "target/test_output/screen_transition",
        );
    }
}

/// Regression: a pane-scoped screen transition sitting flush against a rounded
/// ancestor frame (like Builder Live Preview's `preview-artboard`) must respect
/// the ancestor's inner rounded clip on its outer corners while keeping the
/// inner split edge against the sidebar crisp.
#[test]
#[ignore = "requires GPU backend"]
fn pane_scoped_transition_with_rounded_ancestor_clips_outer_corners() {
    use lumina::layout::Rect;
    let mut ctx = ctx();
    let frame_rect = Rect::new(40.0, 30.0, 320.0, 240.0);
    let pane_rect = Rect::new(140.0, 30.0, 220.0, 240.0);
    let radii = [24.0; 4];

    let mut main = empty_main();
    let mut outgoing = solid_screen(Color::WHITE);
    let mut incoming = solid_screen(Color::WHITE);
    {
        let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
        main.compute_layout_with_text(W as f32, H as f32, measurer)
            .expect("main layout");
        outgoing
            .compute_layout_with_text(pane_rect.width, pane_rect.height, measurer)
            .expect("outgoing layout");
        incoming
            .compute_layout_with_text(pane_rect.width, pane_rect.height, measurer)
            .expect("incoming layout");
    }

    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::Fade,
        NavDirection::Push,
        Transition::SMOOTH,
    )
    .region(pane_rect)
    .region_rounded_clip(frame_rect, radii);
    st.progress = 0.5;
    main.begin_screen_transition(st);

    let pixels = ctx.render_clipped_view_tree(&main, BG).expect("render");

    // Top-right and bottom-right corner pixels outside the 24px arc must stay
    // at the dark clear background (not sharp white screen pixels).
    let tr = px(&pixels, 358, 32);
    let br = px(&pixels, 358, 268);
    assert!(
        tr.0 < 30 && tr.1 < 30 && tr.2 < 30,
        "top-right corner must be clipped by rounded ancestor, got {tr:?}"
    );
    assert!(
        br.0 < 30 && br.1 < 30 && br.2 < 30,
        "bottom-right corner must be clipped by rounded ancestor, got {br:?}"
    );

    // Top-left of the right pane (x = 142, y = 32) is 102px inside the frame's
    // left edge, so it must remain sharp white (flush with sidebar).
    let pane_tl = px(&pixels, 142, 32);
    assert!(
        pane_tl.0 > 220 && pane_tl.1 > 220 && pane_tl.2 > 220,
        "inner top-left corner of right pane must stay sharp white, got {pane_tl:?}"
    );
    // Just left of the pane scissor (x = 136, y = 120) must remain dark clear.
    let left_of_pane = px(&pixels, 136, 120);
    assert!(
        left_of_pane.0 < 30 && left_of_pane.1 < 30 && left_of_pane.2 < 30,
        "pixels left of pane scissor must remain untouched, got {left_of_pane:?}"
    );
}

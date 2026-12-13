//! Layout-managed [`GpuCanvas`] integration and visual tests.
//!
//! Verifies that a [`View::gpu_canvas`] allocates its backing texture at the
//! view's laid-out physical box, reuses it across unchanged frames, resizes
//! automatically when layout or DPI changes, deduplicates multiple
//! `resolve_images` passes in one frame, clamps cleanly past the device
//! texture limit, and composites with rounded corners and sibling ordering.

use std::cell::RefCell;
use std::rc::Rc;

use lumina::api::{Color, GpuCanvas, Radius, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::compositor::Degraded;
use lumina::layout::ViewTree;

use crate::common::frame::Frame;
use crate::common::pixel_at;

const W: u32 = 200;
const H: u32 = 160;
const BG: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.05,
    b: 0.08,
    a: 1.0,
};

#[derive(Debug, Clone, PartialEq)]
struct PaintRecord {
    width: u32,
    height: u32,
    logical_size: [f32; 2],
    scale_factor: f32,
    resized: bool,
    time: f64,
}

fn clear_target(cx: &mut lumina::CanvasContext<'_>, color: wgpu::Color) {
    let _pass = cx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("gpu_canvas test clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: cx.target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn layout_tree(root: View, width: f32, height: f32) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width, height).expect("layout");
    tree
}

#[test]
#[ignore = "requires GPU backend"]
fn a_gpu_canvas_allocates_reuses_resizes_and_cleans_up() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H)))
        .expect("headless context");

    let log: Rc<RefCell<Vec<PaintRecord>>> = Rc::new(RefCell::new(Vec::new()));
    let fill = Rc::new(RefCell::new(wgpu::Color {
        r: 0.0,
        g: 0.8,
        b: 0.2,
        a: 1.0,
    }));
    let skip_when_unresized = Rc::new(RefCell::new(false));

    let canvas = GpuCanvas::new({
        let log = log.clone();
        let fill = fill.clone();
        let skip = skip_when_unresized.clone();
        move |cx| {
            log.borrow_mut().push(PaintRecord {
                width: cx.width,
                height: cx.height,
                logical_size: cx.logical_size,
                scale_factor: cx.scale_factor,
                resized: cx.resized,
                time: cx.time,
            });
            if *skip.borrow() && !cx.resized {
                return;
            }
            clear_target(cx, *fill.borrow());
        }
    });

    // Frame 1: initial allocation at 100x80 at (20, 20), green fill.
    let build = |w: f32, h: f32| {
        layout_tree(
            View::new()
                .with_style(|s| s.width(W as f32).height(H as f32))
                .child(
                    View::new()
                        .gpu_canvas(canvas.clone())
                        .with_style(move |s| s.absolute().left(20.0).top(20.0).width(w).height(h)),
                ),
            W as f32,
            H as f32,
        )
    };

    let mut tree = build(100.0, 80.0);
    ctx.resolve_images(&mut tree, 1.0);
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("frame 1");
    Frame::new(pixels.clone(), W, H).capture("gpu_canvas/basic_green");

    let [r, g, b, _] = pixel_at(&pixels, 70, 60, W).expect("inside canvas");
    assert!(
        g > 200 && r < 20 && b < 140,
        "expected green inside canvas, got ({r}, {g}, {b})"
    );
    let [or, og, ob, _] = pixel_at(&pixels, 150, 130, W).expect("outside canvas");
    assert!(
        og < 100 && or < 100 && ob < 120,
        "expected dark clear outside canvas, got ({or}, {og}, {ob})"
    );

    assert_eq!(log.borrow().len(), 1);
    assert!(log.borrow()[0].resized);
    assert_eq!((log.borrow()[0].width, log.borrow()[0].height), (100, 80));

    // Frame 2: same size, painter skips recording a pass — texture must retain frame 1's green!
    *skip_when_unresized.borrow_mut() = true;
    *fill.borrow_mut() = wgpu::Color {
        r: 0.9,
        g: 0.1,
        b: 0.1,
        a: 1.0,
    };
    ctx.resolve_images(&mut tree, 1.0);
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("frame 2");
    assert_eq!(log.borrow().len(), 2);
    assert!(!log.borrow()[1].resized, "unchanged size must not resize");
    let [r, g, b, _] = pixel_at(&pixels, 70, 60, W).expect("retained green");
    assert!(
        g > 200 && r < 20,
        "skipped paint must retain prior pixels, got ({r}, {g}, {b})"
    );

    // Frame 3: rebuild at 150x110 — triggers resize and repaints red across the grown region.
    let mut grown = build(150.0, 110.0);
    ctx.resolve_images(&mut grown, 1.0);
    let pixels = ctx.render_clipped_view_tree(&grown, BG).expect("frame 3");
    assert_eq!(log.borrow().len(), 3);
    assert!(log.borrow()[2].resized);
    assert_eq!((log.borrow()[2].width, log.borrow()[2].height), (150, 110));
    let [r, g, b, _] = pixel_at(&pixels, 155, 115, W).expect("grown region");
    assert!(
        r > 220 && g < 120 && b < 120,
        "grown region must show red fill, got ({r}, {g}, {b})"
    );

    // Frame 4: unmount canvas — no paint call, backing texture is swept.
    let mut empty = layout_tree(
        View::new().with_style(|s| s.width(W as f32).height(H as f32)),
        W as f32,
        H as f32,
    );
    ctx.resolve_images(&mut empty, 1.0);
    let _ = ctx.render_clipped_view_tree(&empty, BG).expect("frame 4");
    assert_eq!(log.borrow().len(), 3, "unmounted canvas must not paint");

    // Re-mounting the same handle afterwards allocates fresh (`resized == true`).
    let mut remounted = build(80.0, 60.0);
    ctx.resolve_images(&mut remounted, 1.0);
    let _ = ctx
        .render_clipped_view_tree(&remounted, BG)
        .expect("frame 5");
    assert_eq!(log.borrow().len(), 4);
    assert!(
        log.borrow()[3].resized,
        "re-mounting after sweep must allocate fresh"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn a_gpu_canvas_scales_with_hidpi_passes_time_and_deduplicates_resolves() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W * 2, H * 2).scale_factor(2.0),
    ))
    .expect("headless context");

    let log: Rc<RefCell<Vec<PaintRecord>>> = Rc::new(RefCell::new(Vec::new()));
    let canvas = GpuCanvas::new({
        let log = log.clone();
        move |cx| {
            log.borrow_mut().push(PaintRecord {
                width: cx.width,
                height: cx.height,
                logical_size: cx.logical_size,
                scale_factor: cx.scale_factor,
                resized: cx.resized,
                time: cx.time,
            });
            clear_target(
                cx,
                wgpu::Color {
                    r: 0.1,
                    g: 0.3,
                    b: 0.9,
                    a: 1.0,
                },
            );
        }
    });

    let mut tree = layout_tree(
        View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(
                View::new()
                    .gpu_canvas(canvas.clone())
                    .with_style(|s| s.width(100.0).height(60.0)),
            ),
        W as f32,
        H as f32,
    );

    // Calling resolve_images twice before one frame (as lumina-ui does when
    // after_layout installs a pending overlay) must paint exactly once and
    // preserve `resized == true`.
    ctx.resolve_images(&mut tree, 2.0);
    ctx.resolve_images(&mut tree, 2.0);
    let pixels = ctx
        .frame(BG)
        .time(1.75)
        .animated_clipped_view_tree(&tree, 0.0)
        .render()
        .expect("render");

    assert_eq!(log.borrow().len(), 1, "double resolve must paint once");
    let rec = &log.borrow()[0];
    assert_eq!((rec.width, rec.height), (200, 120));
    assert_eq!(rec.logical_size, [100.0, 60.0]);
    assert!((rec.scale_factor - 2.0).abs() < 1e-6);
    assert!(rec.resized);
    assert!((rec.time - 1.75).abs() < 1e-9);

    let [r, g, b, _] = pixel_at(&pixels, 100, 60, W * 2).expect("inside HiDPI canvas");
    assert!(
        b > 220 && r < 110 && g < 160,
        "expected blue inside HiDPI canvas, got ({r}, {g}, {b})"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn a_gpu_canvas_takes_rounded_corners_and_sits_under_siblings() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H)))
        .expect("headless context");

    let canvas = GpuCanvas::new(|cx| {
        clear_target(
            cx,
            wgpu::Color {
                r: 0.9,
                g: 0.5,
                b: 0.0,
                a: 1.0,
            },
        );
    });

    let mut tree = layout_tree(
        View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .child(View::new().gpu_canvas(canvas).with_style(|s| {
                s.absolute()
                    .left(20.0)
                    .top(20.0)
                    .width(120.0)
                    .height(100.0)
                    .corner_radius(Radius::Px(20.0))
            }))
            .child(View::new().with_style(|s| {
                s.absolute()
                    .left(60.0)
                    .top(50.0)
                    .width(40.0)
                    .height(30.0)
                    .background(Color::WHITE)
            })),
        W as f32,
        H as f32,
    );

    ctx.resolve_images(&mut tree, 1.0);
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    Frame::new(pixels.clone(), W, H).capture("gpu_canvas/rounded_with_overlay");

    // Top-left corner of the rounded canvas box stays background.
    let [cr, cg, cb, _] = pixel_at(&pixels, 21, 21, W).expect("corner");
    assert!(
        cr < 100 && cg < 100 && cb < 120,
        "rounded corner should be transparent to clear, got ({cr}, {cg}, {cb})"
    );
    // Inside canvas shows orange.
    let [ir, ig, ib, _] = pixel_at(&pixels, 40, 40, W).expect("interior");
    assert!(
        ir > 220 && ig > 160 && ib < 40,
        "interior should be orange, got ({ir}, {ig}, {ib})"
    );
    // Sibling badge paints white on top of the canvas.
    let [br, bg, bb, _] = pixel_at(&pixels, 80, 65, W).expect("badge");
    assert!(
        br > 250 && bg > 250 && bb > 250,
        "sibling badge should sit above canvas, got ({br}, {bg}, {bb})"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn a_gpu_canvas_past_the_device_texture_limit_clamps_and_reports_degraded() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(64, 64).max_texture_side(64),
    ))
    .expect("headless context");

    let recorded_size = Rc::new(RefCell::new((0u32, 0u32)));
    let canvas = GpuCanvas::new({
        let recorded_size = recorded_size.clone();
        move |cx| {
            *recorded_size.borrow_mut() = (cx.width, cx.height);
            clear_target(
                cx,
                wgpu::Color {
                    r: 0.2,
                    g: 0.7,
                    b: 0.9,
                    a: 1.0,
                },
            );
        }
    });

    let mut tree = layout_tree(
        View::new()
            .with_style(|s| s.width(64.0).height(64.0))
            .child(
                View::new()
                    .gpu_canvas(canvas)
                    .with_style(|s| s.flex_shrink(0.0).width(128.0).height(64.0)),
            ),
        64.0,
        64.0,
    );

    ctx.resolve_images(&mut tree, 1.0);
    let _ = ctx
        .render_clipped_view_tree(&tree, BG)
        .expect("clamped render");
    assert_eq!(*recorded_size.borrow(), (64, 32));
    assert!(
        ctx.last_fidelity_report().degraded(Degraded::Image) >= 1,
        "clamped canvas must report Degraded::Image"
    );
}

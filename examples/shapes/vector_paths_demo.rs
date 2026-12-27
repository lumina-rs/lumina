//! Analytical GPU vector paths demo (`Shape::Path`).
//!
//! Showcases resolution-independent cubic/quadratic Bézier fills & strokes,
//! multi-contour `EvenOdd` vs `NonZero` cutouts, animated dashed Bézier
//! connectors, CSS `clip-path: path(...)`, curved Liquid Glass backdrop cards,
//! and live 120 Hz path morphing — all evaluated analytically on the GPU.
//!
//! Controls:
//! - Q / Escape: Quit

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lumina::api::Color;
use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::{
    CapStyle, ColorScheme, FillRule, GlassVariant, JoinStyle, Material, PathStroke, Shape,
    StrokePattern, VectorPath, VectorPathBuilder, View,
};
use winit::event::WindowEvent;
use winit::keyboard::{KeyCode, PhysicalKey};

struct VectorPathsDemo;

impl VectorPathsDemo {
    fn build_tree(width: f32, height: f32, time: f64) -> View {
        let t = time as f32;

        // 1. Holed concentric ring (EvenOdd vs NonZero) from SVG arc data.
        let ring_d = "M 2 12 A 10 10 0 1 0 22 12 A 10 10 0 1 0 2 12 Z \
                      M 7 12 A 5 5 0 1 0 17 12 A 5 5 0 1 0 7 12 Z";
        let ring_eo = VectorPath::from_svg_d_in_viewbox(ring_d, [0.0, 0.0, 24.0, 24.0])
            .unwrap()
            .build_fill(FillRule::EvenOdd)
            .unwrap();
        let ring_nz = VectorPath::from_svg_d_in_viewbox(ring_d, [0.0, 0.0, 24.0, 24.0])
            .unwrap()
            .build_fill(FillRule::NonZero)
            .unwrap();

        // 2. Smooth cubic heart silhouette with matching-AA border & shadow.
        let heart_d = "M 12 21 C 5 16 2 11 2 7 C 2 3.5 5 2 8 2 C 10 2 11.4 3.2 12 4.6 \
                       C 12.6 3.2 14 2 16 2 C 19 2 22 3.5 22 7 C 22 11 19 16 12 21 Z";
        let heart = VectorPath::from_svg_d_in_viewbox(heart_d, [0.0, 0.0, 24.0, 24.0])
            .unwrap()
            .build_fill(FillRule::NonZero)
            .unwrap();

        // 3. Morphing organic cubic silhouette (zero CPU resvg re-rasterization).
        let wobble = (t * 2.0).sin() * 0.14;
        let wobble2 = (t * 1.6 + 1.2).cos() * 0.12;
        let mut blob_b = VectorPathBuilder::new();
        blob_b
            .move_to(0.15, 0.50)
            .cubic_to(0.15, 0.12 + wobble, 0.85, 0.12 - wobble2, 0.85, 0.50)
            .cubic_to(0.85, 0.88 + wobble2, 0.15, 0.88 - wobble, 0.15, 0.50)
            .close();
        let morph_blob = blob_b.build_fill(FillRule::NonZero).unwrap();

        // 4. Dashed marching-ants cubic Bézier node connector.
        let connector = VectorPath::cubic_curve(
            (0.06, 0.82),
            (0.45, 0.82),
            (0.55, 0.18),
            (0.94, 0.18),
            PathStroke::new(5.0).cap(CapStyle::Round),
        )
        .unwrap();

        // 5. Sharp mitered curved ribbon (quads meeting at apex).
        let mut wave_b = VectorPathBuilder::new();
        wave_b
            .move_to(0.06, 0.72)
            .quad_to(0.28, 0.12, 0.50, 0.45)
            .quad_to(0.72, 0.12, 0.94, 0.72);
        let miter_curve = wave_b
            .build_stroke(
                PathStroke::new(6.0)
                    .cap(CapStyle::Square)
                    .join(JoinStyle::Miter),
            )
            .unwrap();

        // 6. Curved arch for Liquid Glass backdrop card.
        let mut arch_b = VectorPathBuilder::new();
        arch_b
            .move_to(0.08, 0.92)
            .cubic_to(0.08, 0.04, 0.92, 0.04, 0.92, 0.92)
            .close();
        let glass_arch = arch_b.build_fill(FillRule::NonZero).unwrap();

        let mut root = View::new().with_style(move |s| {
            s.width(width)
                .height(height)
                .background(Color::rgb(13, 15, 22))
        });

        // Row 1: EvenOdd Ring, NonZero Disk, Heart with border, Morphing Blob
        root = root
            .child(View::new().with_style({
                let p = ring_eo.clone();
                move |s| {
                    s.absolute()
                        .left(48.0)
                        .top(48.0)
                        .width(140.0)
                        .height(140.0)
                        .shape(Shape::path(p.clone()))
                        .gradient(Color::rgb(34, 211, 238), Color::rgb(99, 102, 241))
                        .shadow(16.0, Color::srgba(0.1, 0.7, 0.9, 0.35), [0.0, 6.0])
                }
            }))
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(224.0)
                    .top(48.0)
                    .width(140.0)
                    .height(140.0)
                    .shape(Shape::path(ring_nz.clone()))
                    .background(Color::rgb(56, 70, 115))
                    .shadow(14.0, Color::srgba(0.25, 0.35, 0.75, 0.35), [0.0, 6.0])
            }))
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(400.0)
                    .top(48.0)
                    .width(140.0)
                    .height(140.0)
                    .shape(Shape::path(heart.clone()))
                    .gradient(Color::rgb(251, 113, 133), Color::rgb(245, 158, 11))
                    .border(2.5, Color::WHITE.with_alpha(0.75))
                    .shadow(18.0, Color::srgba(0.95, 0.3, 0.45, 0.4), [0.0, 8.0])
            }))
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(576.0)
                    .top(48.0)
                    .width(160.0)
                    .height(140.0)
                    .shape(Shape::path(morph_blob.clone()))
                    .gradient(Color::rgb(52, 211, 153), Color::rgb(14, 165, 233))
                    .shadow(16.0, Color::srgba(0.1, 0.8, 0.6, 0.35), [0.0, 6.0])
            }));

        // Row 2: Dashed Bézier connector, Mitered quad stroke, clip-path: path(...) ring, Curved Glass Arch
        root = root
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(48.0)
                    .top(248.0)
                    .width(176.0)
                    .height(140.0)
                    .shape(Shape::path(connector.clone()))
                    .background(Color::rgb(250, 204, 21))
                    .stroke_pattern(StrokePattern::dashed(14.0, 10.0).with_offset(-t * 36.0))
            }))
            .child(View::new().with_style(move |s| {
                s.absolute()
                    .left(256.0)
                    .top(248.0)
                    .width(160.0)
                    .height(140.0)
                    .shape(Shape::path(miter_curve.clone()))
                    .background(Color::rgb(167, 139, 250))
            }))
            // Clipped vertical stripes inside the EvenOdd ring (`clip-path: path(...)`)
            .child({
                let mut clipped = View::new().with_style(move |s| {
                    s.absolute()
                        .left(448.0)
                        .top(248.0)
                        .width(140.0)
                        .height(140.0)
                        .clip_shape(Shape::path(ring_eo.clone()))
                });
                clipped = clipped.child(View::new().with_style(|s| {
                    s.absolute()
                        .left(0.0)
                        .top(0.0)
                        .width(140.0)
                        .height(140.0)
                        .background(Color::rgb(30, 41, 59))
                }));
                for i in 0..7 {
                    let stripe_x = 14.0 + i as f32 * 18.0;
                    let col = if i % 2 == 0 {
                        Color::rgb(244, 114, 182)
                    } else {
                        Color::rgb(56, 189, 248)
                    };
                    clipped = clipped.child(View::new().with_style(move |s| {
                        s.absolute()
                            .left(stripe_x)
                            .top(0.0)
                            .width(10.0)
                            .height(140.0)
                            .background(col)
                    }));
                }
                clipped
            });

        // Symmetrical background stripes behind the curved Liquid Glass arch
        for i in 0..6 {
            let sx = 626.0 + i as f32 * 25.0;
            let col = if i % 2 == 0 {
                Color::rgb(234, 88, 12)
            } else {
                Color::rgb(37, 99, 235)
            };
            root = root.child(View::new().with_style(move |s| {
                s.absolute()
                    .left(sx)
                    .top(240.0)
                    .width(15.0)
                    .height(156.0)
                    .background(col)
            }));
        }
        root = root.child(View::new().with_style(move |s| {
            s.absolute()
                .left(624.0)
                .top(248.0)
                .width(144.0)
                .height(140.0)
                .z_index(2.0)
                .shape(Shape::path(glass_arch.clone()))
                .background(Color::TRANSPARENT)
                .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Dark))
        }));

        root
    }
}

impl App for VectorPathsDemo {
    fn is_animating(&self) -> bool {
        true
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        if let WindowEvent::KeyboardInput { event: key, .. } = event
            && key.state.is_pressed()
            && matches!(
                key.physical_key,
                PhysicalKey::Code(KeyCode::Escape | KeyCode::KeyQ)
            )
        {
            cx.exit();
        }
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let root = Self::build_tree(frame.width, frame.height, frame.time);
        let mut tree = lumina::layout::ViewTree::new(root).expect("valid tree");
        frame
            .renderer
            .frame(wgpu::Color::BLACK, frame.time)?
            .view_tree(&mut tree)
            .present()?;
        Ok(())
    }
}

fn main() {
    AppLoop::new("Lumina — GPU Vector Paths")
        .size(816, 440)
        .run(VectorPathsDemo)
        .expect("run vector_paths_demo");
}

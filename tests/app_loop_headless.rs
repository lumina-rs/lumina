//! GPU integration tests for offscreen `Renderer::new_headless` and windowless
//! `AppLoop` headless capture (`render_to_png`, `render_to_png_bytes`, virtual
//! clock stepping, 2x scale, and video frame dumps).

#![cfg(not(target_arch = "wasm32"))]

use std::time::Duration;

use lumina::app_loop::{App, AppLoop, FrameCx, SnapConfig};
use lumina::backend::{RenderError, Renderer, RendererConfig};
use lumina::{Color, Quad};

struct CountingApp {
    ready_called: bool,
    times: Vec<f64>,
    dts: Vec<f32>,
}

impl CountingApp {
    fn new() -> Self {
        Self {
            ready_called: false,
            times: Vec::new(),
            dts: Vec::new(),
        }
    }
}

impl App for CountingApp {
    fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
        assert!(renderer.is_headless());
        assert!(renderer.screenshot_supported());
        self.ready_called = true;
        Ok(())
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        self.times.push(frame.time);
        self.dts.push(frame.dt);

        // Move a bright red square across the canvas as virtual time advances
        // so the rendered output depends on the virtual clock.
        let x = 20.0 + (frame.time as f32 * 200.0).min(frame.width - 100.0);
        let quads = [Quad::new()
            .at(x, 20.0)
            .size(80.0, 80.0)
            .color(Color::srgb(0.95, 0.2, 0.2))
            .corner_radius(8.0)];
        let clear = wgpu::Color {
            r: 0.05,
            g: 0.08,
            b: 0.14,
            a: 1.0,
        };
        frame
            .renderer
            .frame(clear, frame.time)?
            .quads(&quads)
            .present()?;
        Ok(())
    }
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn offscreen_renderer_resizes_and_produces_screenshots() {
    let mut renderer = pollster::block_on(Renderer::new_headless(
        320,
        200,
        2.0,
        RendererConfig::default(),
    ))
    .expect("headless renderer init");
    assert!(renderer.is_headless());
    assert!(renderer.screenshot_supported());
    assert_eq!(renderer.size(), (160.0, 100.0));

    renderer.resize(400, 300);
    assert_eq!(renderer.size(), (200.0, 150.0));

    renderer.request_screenshot();
    renderer
        .frame(
            wgpu::Color {
                r: 0.1,
                g: 0.2,
                b: 0.3,
                a: 1.0,
            },
            0.0,
        )
        .expect("begin frame")
        .present()
        .expect("present frame");

    let shot = renderer
        .take_screenshot()
        .expect("screenshot present")
        .expect("screenshot ok");
    assert_eq!((shot.width, shot.height), (400, 300));
    let png = shot.to_png().expect("encode png");
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn app_loop_render_to_png_bytes_steps_virtual_clock_at_hidpi() {
    let mut app = CountingApp::new();
    let config = SnapConfig::default()
        .size(300, 200)
        .scale(2.0)
        .after(Duration::from_millis(250))
        .fps(20);

    // Move app into a wrapper that reports back captured timestamps.
    struct Observer<'a>(&'a mut CountingApp);
    impl App for Observer<'_> {
        fn on_ready(&mut self, renderer: &mut Renderer) -> Result<(), RenderError> {
            self.0.on_ready(renderer)
        }
        fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
            self.0.render(frame)
        }
    }

    let png = AppLoop::new("Headless Test")
        .render_to_png_bytes(Observer(&mut app), config)
        .expect("headless render_to_png_bytes");

    assert!(app.ready_called);
    // 250ms at 20 fps => frame 0 (t=0.0) plus 5 steps (0.05..=0.25) = 6 frames.
    assert_eq!(app.times.len(), 6);
    assert_eq!(app.times[0], 0.0);
    assert!((app.times[5] - 0.25).abs() < 1e-6);
    assert_eq!(app.dts[0], 0.0);
    assert!((app.dts[1] - 0.05).abs() < 1e-5);

    let decoded = image::load_from_memory(&png)
        .expect("decode PNG")
        .to_rgba8();
    assert_eq!(decoded.dimensions(), (600, 400));

    // At t=0.25, the red quad starts at logical x = 20 + 50 = 70 (physical 140..300),
    // y = 20..100 (physical 40..200). Sample its center (220, 120).
    let px = decoded.get_pixel(220, 120);
    assert!(
        px[0] > 200 && px[1] < 80 && px[2] < 80 && px[3] == 255,
        "got {px:?}"
    );
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn app_loop_render_to_png_writes_snap_and_video_frames_atomically() {
    let dir = std::env::temp_dir().join(format!(
        "lumina_apploop_headless_test_{}",
        std::process::id()
    ));
    let video_dir = dir.join("frames");
    let snap_path = dir.join("final.png");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let config = SnapConfig::new(&snap_path)
        .size(160, 120)
        .after_ms(100)
        .fps(20)
        .video_dir(&video_dir);

    AppLoop::new("Video Test")
        .render_to_png(CountingApp::new(), config)
        .expect("headless render_to_png");

    assert!(snap_path.exists());
    assert!(!dir.join("final.png.partial").exists());
    // 100ms at 20fps = frame_0000, frame_0001, frame_0002 (3 frames)
    for idx in 0..3 {
        let p = video_dir.join(format!("frame_{idx:04}.png"));
        assert!(p.exists(), "missing {}", p.display());
    }
    assert!(!video_dir.join("frame_0003.png").exists());

    std::fs::remove_dir_all(&dir).expect("cleanup temp dir");
}

//! Embedded kiosk demo - a touch UI with no display server.
//!
//! The full embedded route: a `ViewTree` rendered by the GPU, read back,
//! copied into a DRM dumb buffer and page-flipped (`DrmPresenter`), with
//! touch, mouse and keyboard arriving from evdev
//! (`ViewTree::handle_evdev_event`).
//!
//! # Requirements
//!
//! - Linux with DRM/KMS support, on a GPU no display server is presenting on
//! - User must be in the `video` and `input` groups
//!
//! ```bash
//! sudo usermod -a -G video,input $USER
//! # Log out and back in for group changes to take effect
//! ```
//!
//! # Running
//!
//! From a virtual console (Ctrl+Alt+F3):
//!
//! ```bash
//! cargo run --release --example kiosk_demo --features embedded
//! ```
//!
//! Set `LUMINA_DRM_CARD=/dev/dri/card0` to choose the GPU that drives the
//! display. Tap the buttons; press ESC to exit.

use std::cell::Cell;
use std::error::Error;
use std::rc::Rc;

use lumina::backend::{HeadlessConfig, HeadlessContext};
use lumina::platform::input::keys::KEY_ESC;
use lumina::platform::{DrmDevice, DrmPresenter, InputEvent, InputProcessor};
use lumina::{AlignItems, Color, JustifyContent, Style, StyleOverride, Transition, View, ViewTree};
use web_time::Instant;

const BACKGROUND: Color = Color::rgb(20, 20, 31);
const PANEL: Color = Color::rgb(31, 31, 46);
const ACCENT: Color = Color::rgb(59, 130, 245);
const ACCENT_PRESSED: Color = Color::rgb(38, 102, 217);
const TEXT: Color = Color::WHITE;
const TEXT_MUTED: Color = Color::rgb(153, 153, 179);

/// A finger-sized button that adds `step` to `count`.
fn step_button(label: &str, key: &'static str, count: &Rc<Cell<i32>>, step: i32) -> View {
    let count = Rc::clone(count);
    View::new()
        .key(key)
        .style(
            Style::new()
                .width(160.0)
                .height(96.0)
                .background(ACCENT)
                .corner_radius(16.0)
                .center(),
        )
        .pressed_style(StyleOverride::new().background(ACCENT_PRESSED).scale(0.97))
        .transition(Transition::SNAPPY)
        .on_click(move || count.set(count.get() + step))
        .child(View::new().text(label).font_size(40.0).text_color(TEXT))
}

fn build_ui(width: f32, height: f32, count: &Rc<Cell<i32>>) -> Result<ViewTree, Box<dyn Error>> {
    let root = View::new()
        .style(
            Style::new()
                .width(width)
                .height(height)
                .background(BACKGROUND)
                .column()
                .align(AlignItems::Center)
                .justify(JustifyContent::Center)
                .gap(32.0),
        )
        .children([
            View::new()
                .text("Lumina on DRM/KMS")
                .font_size(36.0)
                .text_color(TEXT),
            View::new()
                .text("No display server. Tap a button; ESC exits.")
                .font_size(18.0)
                .text_color(TEXT_MUTED),
            View::new()
                .style(
                    Style::new()
                        .background(PANEL)
                        .corner_radius(24.0)
                        .padding(32.0)
                        .row()
                        .align(AlignItems::Center)
                        .gap(32.0),
                )
                .children([
                    step_button("-", "decrement", count, -1),
                    View::new().style(Style::new().width(160.0).center()).child(
                        View::new()
                            .text(count.get().to_string())
                            .font_size(64.0)
                            .text_color(TEXT),
                    ),
                    step_button("+", "increment", count, 1),
                ]),
        ]);

    let mut tree = ViewTree::new(root)?;
    tree.compute_layout(width, height)?;
    Ok(tree)
}

fn main() -> Result<(), Box<dyn Error>> {
    let device = match std::env::var_os("LUMINA_DRM_CARD") {
        Some(path) => DrmDevice::open(path)?,
        None => DrmDevice::open_default()?,
    };
    println!("Opened DRM device: {}", device.path());

    let connectors = device.connectors()?;
    let connector = connectors
        .iter()
        .find(|c| c.connected)
        .ok_or("no connected display found")?;
    let mode = connector
        .modes
        .iter()
        .find(|m| m.preferred)
        .or_else(|| connector.modes.first())
        .ok_or("the connected display reports no modes")?;
    println!(
        "{}: {}x{}@{}Hz",
        connector.name, mode.width, mode.height, mode.refresh_hz
    );

    let mut presenter = DrmPresenter::new(&device, connector.handle, mode.clone())?;
    let (width, height) = presenter.size();
    let mut gpu = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(width, height).with_text(),
    ))?;
    println!("Rendering on {}", gpu.adapter_info().name);

    // A kiosk may have no input attached yet; it still has a screen to draw.
    let mut input = match InputProcessor::new(width, height) {
        Ok(input) => Some(input),
        Err(e) => {
            eprintln!("Input unavailable: {e}");
            None
        }
    };

    let count = Rc::new(Cell::new(0));
    let mut shown = count.get();
    let mut tree = build_ui(width as f32, height as f32, &count)?;
    let clear = wgpu::Color::BLACK;
    let mut last_frame = Instant::now();

    'frames: loop {
        for event in input.iter_mut().flat_map(|input| input.poll()) {
            if matches!(event, InputEvent::KeyPress { key: KEY_ESC, .. }) {
                break 'frames;
            }
            tree.handle_evdev_event(gpu.interaction_state_mut(), &event);
        }

        if count.get() != shown {
            shown = count.get();
            tree = build_ui(width as f32, height as f32, &count)?;
        }

        let now = Instant::now();
        let dt = now.duration_since(last_frame).as_secs_f32();
        last_frame = now;
        gpu.interaction_state_mut().update_animations(dt);

        let rgba = gpu.render_frame_api_path(&[&tree], &[], clear)?;
        // Blocks until the previous flip lands, pacing the loop to the display.
        presenter.present_rgba(&rgba)?;
    }

    println!("Kiosk demo exited cleanly.");
    Ok(())
}

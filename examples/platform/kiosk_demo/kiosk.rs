//! The kiosk itself: DRM/KMS output and evdev input, both Linux-only.
//!
//! With `platform-logind` the devices come from logind and VT switches are
//! honoured (`session.rs`); without it, or when there is no logind session,
//! the kiosk opens the nodes itself and owns the console it started on.

use std::cell::Cell;
use std::error::Error;
use std::path::PathBuf;
use std::rc::Rc;

use lumina::backend::{HeadlessConfig, HeadlessContext};
use lumina::platform::input::keys::KEY_ESC;
use lumina::platform::{DrmDevice, DrmPresenter, InputEvent, InputProcessor};
use lumina::{
    AlignItems, Color, DesignTokens, JustifyContent, PipelineSet, Radius, Space, Style,
    StyleOverride, TextTier, TypeRamp, TypeScale, View, ViewTree,
};
use web_time::Instant;

#[cfg(feature = "platform-logind")]
use crate::session::{Flow, Logind};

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
                .corner_radius(Radius::Px(16.0))
                .center(),
        )
        .pressed_style(StyleOverride::new().background(ACCENT_PRESSED).scale(0.97))
        .on_click(move || count.set(count.get() + step))
        .child(
            View::new()
                .text(label)
                .text_tier(TextTier::Display)
                .text_color(TEXT),
        )
}

/// The neutral ramp read from across a counter: twice the size, the same
/// proportions.
fn kiosk_tokens() -> DesignTokens {
    DesignTokens {
        type_scale: TypeScale {
            ramp: TypeRamp::neutral().scaled(2.0),
            ..TypeScale::default()
        },
        ..DesignTokens::default()
    }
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
                .gap(Space::Xxl),
        )
        .children([
            View::new()
                .text("Lumina on DRM/KMS")
                .text_tier(TextTier::Title)
                .text_color(TEXT),
            View::new()
                .text("No display server. Tap a button; ESC exits.")
                .text_tier(TextTier::Body)
                .text_color(TEXT_MUTED),
            View::new()
                .style(
                    Style::new()
                        .background(PANEL)
                        .corner_radius(Radius::Px(24.0))
                        .padding(Space::Xxl)
                        .row()
                        .align(AlignItems::Center)
                        .gap(Space::Xxl),
                )
                .children([
                    step_button("-", "decrement", count, -1),
                    View::new().style(Style::new().width(160.0).center()).child(
                        View::new()
                            .text(count.get().to_string())
                            .text_tier(TextTier::Display)
                            .text_color(TEXT),
                    ),
                    step_button("+", "increment", count, 1),
                ]),
        ]);

    let mut tree = ViewTree::new(root)?;
    tree.set_design_tokens(kiosk_tokens());
    tree.compute_layout(width, height)?;
    Ok(tree)
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let card = std::env::var_os("LUMINA_DRM_CARD").map(PathBuf::from);

    #[cfg(feature = "platform-logind")]
    let mut logind = Logind::connect();
    #[cfg(not(feature = "platform-logind"))]
    let mut logind: Option<Console> = None;

    let device = match (&mut logind, &card) {
        (Some(logind), card) => logind.open_drm(card.as_deref())?,
        (None, Some(path)) => DrmDevice::open(path)?,
        (None, None) => DrmDevice::open_default()?,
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
    // A display presents what it drew; what it could not is logged.
    let mut gpu = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(width, height)
            .with_text()
            .report_dropped()
            // A display builds its pipelines up front, so no frame waits on one.
            .prewarm(PipelineSet::standard()),
    ))?;
    println!("Rendering on {}", gpu.adapter_info().name);

    // A kiosk may have no input attached yet; it still has a screen to draw.
    let mut input = match &mut logind {
        Some(logind) => logind.open_input(width, height),
        None => match InputProcessor::new(width, height) {
            Ok(input) => Some(input),
            Err(e) => {
                eprintln!("Input unavailable: {e}");
                None
            }
        },
    };
    if input.is_none() {
        eprintln!("No input devices; the screen still draws.");
    }

    let count = Rc::new(Cell::new(0));
    let mut shown = count.get();
    let mut tree = build_ui(width as f32, height as f32, &count)?;
    let clear = wgpu::Color::BLACK;
    let mut last_frame = Instant::now();

    'frames: loop {
        if let Some(logind) = &mut logind {
            let flow = logind.pump(&mut presenter, &mut input, gpu.interaction_state_mut())?;
            if flow == Flow::Paused {
                // Another session has the seat: no frames, no input, until
                // logind resumes us. The clock restarts on resume so the
                // animations do not jump by the time away.
                logind.wait();
                last_frame = Instant::now();
                continue;
            }
        }

        for event in input.iter_mut().flat_map(|input| input.poll()) {
            if matches!(event, InputEvent::KeyPress { key: KEY_ESC, .. }) {
                break 'frames;
            }
            if let Some(logind) = &mut logind
                && logind.on_key(&event)?
            {
                continue;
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

        let rgba = gpu.frame(clear).animated_view_tree(&tree).render()?;
        // Blocks until the previous flip lands, pacing the loop to the display.
        presenter.present_rgba(&rgba)?;
    }

    println!("Kiosk demo exited cleanly.");
    Ok(())
}

/// Stand-in for the session type when `platform-logind` is off, so the run
/// loop reads the same either way. Never constructed.
#[cfg(not(feature = "platform-logind"))]
enum Console {}

#[cfg(not(feature = "platform-logind"))]
impl Console {
    fn open_drm(&mut self, _: Option<&std::path::Path>) -> Result<DrmDevice, Box<dyn Error>> {
        match *self {}
    }
    fn open_input(&mut self, _: u32, _: u32) -> Option<InputProcessor> {
        match *self {}
    }
    fn on_key(&mut self, _: &InputEvent) -> Result<bool, Box<dyn Error>> {
        match *self {}
    }
}

#[cfg(not(feature = "platform-logind"))]
#[derive(PartialEq)]
enum Flow {
    Paused,
}

#[cfg(not(feature = "platform-logind"))]
impl Console {
    fn pump(
        &mut self,
        _: &mut DrmPresenter<'_>,
        _: &mut Option<InputProcessor>,
        _: &mut lumina::layout::InteractionContext,
    ) -> Result<Flow, Box<dyn Error>> {
        match *self {}
    }
    fn wait(&mut self) {
        match *self {}
    }
}

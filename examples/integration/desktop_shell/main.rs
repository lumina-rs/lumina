//! Lumina Desktop Shell — Interactive Compositor Showcase
//!
//! Demonstrates Lumina as a GPU compositor substrate using pure `View` + `Style`
//! + `ViewTree` primitives (zero `lumina-ui` dependency):
//! - Measured Liquid Glass (`Material::glass`) over live text and foreign GPU textures
//! - Zero-relayout titlebar dragging via `NodeTransform` (commit on release)
//! - Focus-interpolated `Filter::DropShadow` window elevation and 8-way resizing
//! - Closed-form exact springs (`Spring`, `Spring1D`) on snap, maximize, minimize, and dock
//! - Procedural `Gradient::period_px` / `phase_px` + `focal()` wallpapers (Light & Dark)
//! - Embedded shared-device GPU viewport (`View::foreign_texture`)
//! - 250-row cached scrollable stream (`cache_scroll_content(true)`)
//! - Live `DamageTracker` telemetry and optional `DebugOverlayMode` (`--features debug-overlay`)
//!
//! # Controls
//!
//! - Drag titlebar: move window (`NodeTransform`, zero relayout; edge snap on release)
//! - Drag edges / corners: resize window
//! - Double-click titlebar / `F`: maximize or restore focused window
//! - `M`: minimize focused window to dock
//! - `Tab`: open / cycle MRU window switcher HUD (`Enter` to commit, `Esc` to dismiss)
//! - `1` / `2` / `3`: focus or restore Live GPU / Activity / Inspector
//! - `Space`: pause or resume Live GPU shader (drops to 0 FPS idle when settled)
//! - `T`: cycle color scheme (`System` → `Light` → `Dark`)
//! - `O`: toggle Under-the-Hood Compositor HUD
//! - `G`: cycle `DebugOverlayMode` (with `--features debug-overlay`)
//! - `R`: reset layout to editorial triad
//! - `Q` / `Esc`: dismiss switcher/HUD, then quit
//!
//! # Running
//!
//! ```bash
//! cargo run --release --example desktop_shell
//! cargo run --release --features debug-overlay --example desktop_shell
//! ```

mod canvas;
mod state;
mod theme;
mod views;

use std::cell::RefCell;
use std::rc::Rc;

use lumina::app_loop::{App, AppLoop, EventCx, FrameCx};
use lumina::backend::RenderError;
use lumina::layout::NodeTransform;
use lumina::{ColorScheme, ForeignTextureId, ViewTree};
use web_time::Instant;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

use canvas::ForeignFieldRenderer;
use state::{DesktopState, DragUpdate, TITLEBAR_HEIGHT, WindowId};
use views::{ActionQueue, ShellAction, build_desktop_tree};

const DOUBLE_CLICK_MS: u128 = 360;

struct DesktopShellApp {
    state: DesktopState,
    tree: Option<ViewTree>,
    actions: ActionQueue,
    foreign_renderer: Option<ForeignFieldRenderer>,
    foreign_texture_id: Option<ForeignTextureId>,
    built_revision: u64,
    wallpaper_phase_px: f32,
    last_titlebar_click: Option<(WindowId, Instant)>,
    last_cursor: [f32; 2],
    last_scheme: ColorScheme,
    #[cfg(feature = "debug-overlay")]
    debug_overlay: lumina::compositor::DebugOverlayMode,
}

impl DesktopShellApp {
    fn new() -> Self {
        let initial_scheme = ColorScheme::detect();
        Self {
            state: DesktopState::new((1280.0, 800.0), initial_scheme),
            tree: None,
            actions: Rc::new(RefCell::new(Vec::new())),
            foreign_renderer: None,
            foreign_texture_id: None,
            built_revision: 0,
            wallpaper_phase_px: 0.0,
            last_titlebar_click: None,
            last_cursor: [0.0, 0.0],
            last_scheme: initial_scheme,
            #[cfg(feature = "debug-overlay")]
            debug_overlay: lumina::compositor::DebugOverlayMode::None,
        }
    }

    fn rebuild_tree(&mut self, renderer: &mut lumina::Renderer) {
        let foreign_size = self
            .foreign_renderer
            .as_ref()
            .map(ForeignFieldRenderer::size)
            .unwrap_or((480, 300));
        let root = build_desktop_tree(
            &self.state,
            self.foreign_texture_id,
            foreign_size,
            self.wallpaper_phase_px,
            &self.actions,
        );

        let result = if let Some(tree) = &mut self.tree {
            tree.set_root(root)
        } else {
            ViewTree::new(root).map(|tree| {
                self.tree = Some(tree);
            })
        };

        if let Err(err) = result {
            eprintln!("desktop_shell: ViewTree build error: {err}");
            return;
        }

        let (w, h) = renderer.size();
        let (phys_w, _) = renderer.physical_size();
        let scale = if w > 0.0 { phys_w as f32 / w } else { 1.0 };
        if let Some(tree) = &mut self.tree
            && let Err(err) = renderer.layout_view_tree(tree, w, h, scale)
        {
            eprintln!("desktop_shell: layout error: {err}");
        }
        self.built_revision = self.state.revision;
    }

    fn drain_actions(&mut self, _renderer: &mut lumina::Renderer) {
        let pending: Vec<ShellAction> = self.actions.borrow_mut().drain(..).collect();
        for action in pending {
            match action {
                ShellAction::Focus(id) => self.state.focus(id),
                ShellAction::TitlebarDown { id, pos } => {
                    let now = Instant::now();
                    let is_double = self.last_titlebar_click.is_some_and(|(prev_id, at)| {
                        prev_id == id && now.duration_since(at).as_millis() <= DOUBLE_CLICK_MS
                    });
                    if is_double {
                        self.last_titlebar_click = None;
                        self.state.toggle_maximize(id);
                    } else {
                        self.last_titlebar_click = Some((id, now));
                        self.state.begin_move(id, pos);
                    }
                }
                ShellAction::BeginResize { id, edge, pos } => {
                    self.state.begin_resize(id, edge, pos);
                }
                ShellAction::Close(id) => self.state.close_window(id),
                ShellAction::Minimize(id) => self.state.toggle_minimize(id),
                ShellAction::Maximize(id) => self.state.toggle_maximize(id),
                ShellAction::DockActivate(id) => self.state.dock_activate(id),
                ShellAction::DockHover(hovered) => self.state.set_dock_hover(hovered),
                ShellAction::ToggleSwitcher => self.state.open_or_cycle_switcher(),
                ShellAction::PickSwitcher(id) => {
                    self.state.dismiss_switcher();
                    self.state.focus(id);
                }
                ShellAction::Cascade => self.state.cascade_windows(),
                ShellAction::Tile => self.state.tile_windows(),
                ShellAction::ResetLayout => self.state.reset_layout(),
                ShellAction::CycleScheme => self.state.cycle_scheme(),
                ShellAction::SetScheme(s) => self.state.set_scheme_override(s),
                ShellAction::SetGlass(g) => self.state.set_glass_preset(g),
                ShellAction::SetWallpaper(w) => self.state.set_wallpaper(w),
                ShellAction::ToggleAmbientDrift => self.state.toggle_ambient_drift(),
                ShellAction::SetSpringFeel(f) => self.state.set_spring_feel(f),
                ShellAction::ToggleLiveCanvas => self.state.toggle_live_canvas(),
                ShellAction::ToggleHud => self.state.toggle_hud(),
                #[cfg(feature = "debug-overlay")]
                ShellAction::CycleDebugOverlay => self.cycle_debug_overlay(_renderer),
            }
        }
    }

    fn cycle_debug_overlay(&mut self, renderer: &mut lumina::Renderer) {
        #[cfg(feature = "debug-overlay")]
        {
            use lumina::compositor::DebugOverlayMode;
            self.debug_overlay = match self.debug_overlay {
                DebugOverlayMode::None => DebugOverlayMode::ZIndexHeatmap,
                DebugOverlayMode::ZIndexHeatmap => DebugOverlayMode::RenderLayerView,
                DebugOverlayMode::RenderLayerView => DebugOverlayMode::MaterialIdView,
                DebugOverlayMode::MaterialIdView => DebugOverlayMode::Wireframe,
                _ => DebugOverlayMode::None,
            };
            renderer
                .compositor_mut()
                .set_debug_overlay(self.debug_overlay);
            self.state.debug_overlay_label = match self.debug_overlay {
                DebugOverlayMode::None => "None",
                DebugOverlayMode::ZIndexHeatmap => "Z-Index",
                DebugOverlayMode::RenderLayerView => "RenderLayer",
                DebugOverlayMode::MaterialIdView => "MaterialId",
                DebugOverlayMode::Wireframe => "Wireframe",
                _ => "Custom",
            };
            self.state.revision = self.state.revision.wrapping_add(1);
        }
        #[cfg(not(feature = "debug-overlay"))]
        let _ = renderer;
    }

    fn sync_foreign_texture_size(&mut self, renderer: &mut lumina::Renderer) {
        let Some(foreign) = self.foreign_renderer.as_mut() else {
            return;
        };
        let rect = self.state.window(WindowId::LiveGpu).springs.current_rect();
        let (logical_w, _) = renderer.size();
        let (phys_w, _) = renderer.physical_size();
        let scale = if logical_w > 0.0 {
            phys_w as f32 / logical_w
        } else {
            1.0
        };
        let target_w = ((rect.width - 28.0).max(64.0) * scale).round() as u32;
        let target_h = ((rect.height - TITLEBAR_HEIGHT - 54.0).max(64.0) * scale).round() as u32;

        if foreign.resize_if_needed(renderer.device(), target_w, target_h)
            && let Some(id) = self.foreign_texture_id
        {
            let _ = renderer.update_foreign_texture(id, foreign.view());
        }
    }

    fn handle_key(&mut self, code: KeyCode, cx: &mut EventCx) {
        match code {
            KeyCode::Tab => self.state.open_or_cycle_switcher(),
            KeyCode::Enter if self.state.switcher_open => self.state.commit_switcher(),
            KeyCode::Escape => {
                if self.state.switcher_open {
                    self.state.dismiss_switcher();
                } else if self.state.hud_open {
                    self.state.toggle_hud();
                } else {
                    cx.exit();
                }
            }
            KeyCode::KeyQ => cx.exit(),
            KeyCode::Digit1 => self.state.focus(WindowId::LiveGpu),
            KeyCode::Digit2 => self.state.focus(WindowId::Activity),
            KeyCode::Digit3 => self.state.focus(WindowId::Inspector),
            KeyCode::KeyM => {
                if let Some(id) = self.state.focused_window() {
                    self.state.toggle_minimize(id);
                }
            }
            KeyCode::KeyF => {
                if let Some(id) = self.state.focused_window() {
                    self.state.toggle_maximize(id);
                }
            }
            KeyCode::Space => self.state.toggle_live_canvas(),
            KeyCode::KeyT => self.state.cycle_scheme(),
            KeyCode::KeyO => self.state.toggle_hud(),
            KeyCode::KeyG => self.cycle_debug_overlay(cx.renderer),
            KeyCode::KeyR => self.state.reset_layout(),
            _ => {}
        }
    }
}

impl App for DesktopShellApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        let prefs = renderer.system_preferences();
        self.state.sync_system_preferences(
            prefs.color_scheme,
            prefs.transparency.prefers_reduced(),
            prefs.motion.prefers_reduced(),
        );
        self.last_scheme = self.state.effective_scheme();

        let (w, h) = renderer.size();
        self.state.resize_viewport(w, h);

        let foreign = ForeignFieldRenderer::new(renderer.device(), 560, 380);
        match renderer.register_foreign_texture(foreign.view()) {
            Ok(id) => {
                self.foreign_renderer = Some(foreign);
                self.foreign_texture_id = Some(id);
            }
            Err(err) => {
                eprintln!("desktop_shell: register_foreign_texture failed: {err}");
            }
        }
        self.sync_foreign_texture_size(renderer);
        self.rebuild_tree(renderer);
        Ok(())
    }

    fn is_animating(&self) -> bool {
        self.state.needs_animation()
    }

    fn view_tree(&self) -> Option<&ViewTree> {
        self.tree.as_ref()
    }

    fn on_event(&mut self, event: &WindowEvent, cx: &mut EventCx) {
        match event {
            WindowEvent::Resized(_) => {
                let (w, h) = cx.renderer.size();
                self.state.resize_viewport(w, h);
                self.sync_foreign_texture_size(cx.renderer);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (logical_w, _) = cx.renderer.size();
                let (phys_w, _) = cx.renderer.physical_size();
                let scale = if logical_w > 0.0 {
                    phys_w as f32 / logical_w
                } else {
                    1.0
                };
                let cursor = [position.x as f32 / scale, position.y as f32 / scale];
                self.last_cursor = cursor;

                match self.state.update_drag(cursor) {
                    DragUpdate::MoveTransform {
                        id,
                        offset,
                        snap_changed,
                    } => {
                        if let Some(tree) = &mut self.tree {
                            tree.set_node_transform_by_key(
                                id.view_key(),
                                NodeTransform {
                                    offset: offset.into(),
                                    ..NodeTransform::default()
                                },
                            );
                        }
                        if snap_changed {
                            self.rebuild_tree(cx.renderer);
                            if let Some(tree) = &mut self.tree {
                                tree.set_node_transform_by_key(
                                    id.view_key(),
                                    NodeTransform {
                                        offset: offset.into(),
                                        ..NodeTransform::default()
                                    },
                                );
                            }
                        }
                        return;
                    }
                    DragUpdate::Resized => {
                        self.sync_foreign_texture_size(cx.renderer);
                        self.rebuild_tree(cx.renderer);
                        return;
                    }
                    DragUpdate::None => {}
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(moved_id) = self.state.end_drag() {
                    if let Some(tree) = &mut self.tree {
                        tree.set_node_transform_by_key(
                            moved_id.view_key(),
                            NodeTransform::default(),
                        );
                    }
                    self.rebuild_tree(cx.renderer);
                    return;
                }
            }
            WindowEvent::KeyboardInput { event: key, .. } if key.state.is_pressed() => {
                if let PhysicalKey::Code(code) = key.physical_key {
                    self.handle_key(code, cx);
                }
            }
            _ => {}
        }

        if let Some(tree) = &mut self.tree {
            cx.renderer.dispatch_to_tree(tree, event);
        }
        self.drain_actions(cx.renderer);
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        let dt = frame.clamped_dt();

        let prefs = frame.renderer.system_preferences();
        self.state.sync_system_preferences(
            prefs.color_scheme,
            prefs.transparency.prefers_reduced(),
            prefs.motion.prefers_reduced(),
        );

        let cur_scheme = self.state.effective_scheme();
        if cur_scheme != self.last_scheme {
            self.last_scheme = cur_scheme;
            if let Some(foreign) = self.foreign_renderer.as_mut() {
                foreign.mark_dirty();
            }
        }

        self.state.step(dt);

        if self.state.ambient_drift {
            self.wallpaper_phase_px = (self.wallpaper_phase_px + dt * 28.0) % 3600.0;
            self.state.revision = self.state.revision.wrapping_add(1);
        }

        if self.state.is_live_gpu_visible() {
            self.sync_foreign_texture_size(frame.renderer);
            if let Some(foreign) = self.foreign_renderer.as_mut() {
                foreign.render_if_needed(
                    frame.renderer.device(),
                    frame.renderer.queue(),
                    dt,
                    self.state.live_canvas_playing,
                    cur_scheme == ColorScheme::Dark,
                );
            }
        }

        if self.built_revision != self.state.revision || self.tree.is_none() {
            self.rebuild_tree(frame.renderer);
            // Re-apply active move transform if a rebuild ran mid-drag (e.g. snap preview).
            if let Some(state::ActiveDrag::Move { id, delta, .. }) = self.state.active_drag
                && let Some(tree) = &mut self.tree
            {
                tree.set_node_transform_by_key(
                    id.view_key(),
                    NodeTransform {
                        offset: delta.into(),
                        ..NodeTransform::default()
                    },
                );
            }
        }

        let Some(tree) = &mut self.tree else {
            return Ok(());
        };
        frame.renderer.interaction_state_mut().tick_frame(tree, dt);

        let clear = match cur_scheme {
            ColorScheme::Dark => wgpu::Color {
                r: 0.04,
                g: 0.06,
                b: 0.12,
                a: 1.0,
            },
            ColorScheme::Light => wgpu::Color {
                r: 0.88,
                g: 0.91,
                b: 0.96,
                a: 1.0,
            },
        };

        frame
            .renderer
            .frame(clear, frame.time)?
            .animated_clipped_view_tree(tree, 0.0)
            .present()?;

        if self.state.hud_open {
            let stats = frame.renderer.compositor().damage_stats();
            let pct = stats.area_fraction * 100.0;
            self.state
                .record_telemetry(pct, stats.region_count as usize, dt);
        }

        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    if let Err(err) = AppLoop::new("Lumina — Desktop Shell")
        .size(1280, 800)
        .run(DesktopShellApp::new())
    {
        eprintln!("desktop_shell failed: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumina::api::{PointerEvent, PointerEventKind};
    use lumina::layout::InteractionContext;

    #[test]
    fn view_tree_titlebar_drag_and_commit_flow() {
        let mut state = DesktopState::new((1280.0, 800.0), ColorScheme::Dark);
        let actions: ActionQueue = Rc::new(RefCell::new(Vec::new()));
        let root = build_desktop_tree(&state, None, (480, 300), 0.0, &actions);
        let mut tree = ViewTree::new(root).expect("build tree");
        tree.compute_layout(1280.0, 800.0).expect("layout tree");

        let insp = state.window(WindowId::Inspector).restored_rect;
        let hit_x = insp.x + 120.0;
        let hit_y = insp.y + 18.0;

        let mut interaction = InteractionContext::new();
        let down = PointerEvent::new(hit_x, hit_y).with_button(0);
        let _ = tree.handle_pointer_event(&mut interaction, down, PointerEventKind::Down);

        let drained: Vec<ShellAction> = actions.borrow_mut().drain(..).collect();
        assert!(
            drained.iter().any(|a| matches!(
                a,
                ShellAction::TitlebarDown {
                    id: WindowId::Inspector,
                    ..
                }
            )),
            "clicking Inspector titlebar must emit TitlebarDown, got {drained:?}"
        );

        state.begin_move(WindowId::Inspector, [hit_x, hit_y]);
        let upd = state.update_drag([hit_x + 48.0, hit_y + 32.0]);
        assert!(matches!(
            upd,
            DragUpdate::MoveTransform {
                id: WindowId::Inspector,
                offset: [48.0, 32.0],
                ..
            }
        ));
        assert!(tree.set_node_transform_by_key(
            WindowId::Inspector.view_key(),
            NodeTransform {
                offset: (48.0, 32.0),
                ..NodeTransform::default()
            }
        ));
        assert_eq!(state.end_drag(), Some(WindowId::Inspector));
        assert!((state.window(WindowId::Inspector).restored_rect.x - (insp.x + 48.0)).abs() < 1e-3);
    }

    #[test]
    fn inspector_switcher_and_hud_trees_build_and_dispatch() {
        let mut state = DesktopState::new((1280.0, 800.0), ColorScheme::Light);
        state.set_scheme_override(state::SchemeOverride::Dark);
        state.set_glass_preset(state::GlassPreset::Clear);
        state.set_wallpaper(state::WallpaperPreset::DuskStudio);
        state.toggle_hud();
        state.open_or_cycle_switcher();

        let actions: ActionQueue = Rc::new(RefCell::new(Vec::new()));
        let root = build_desktop_tree(&state, None, (480, 300), 12.0, &actions);
        let mut tree = ViewTree::new(root).expect("build full dark + switcher + hud tree");
        tree.compute_layout(1280.0, 800.0)
            .expect("layout full tree");

        state.commit_switcher();
        assert!(!state.switcher_open);
        assert_eq!(state.focused_window(), Some(WindowId::Activity));
    }
}

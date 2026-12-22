//! Lumina Desktop Shell — Interactive Compositor Showcase
//!
//! Demonstrates Lumina as a GPU compositor substrate using pure `View` + `Style`
//! + `ViewTree` primitives (zero `lumina-ui` dependency):
//! - Measured Liquid Glass (`Material::glass`) over live text and foreign GPU textures
//! - Zero-relayout titlebar dragging via `NodeTransform` (commit on release)
//! - Focus-interpolated analytical SDF window elevation (`Style::shadow` / `Material::shadow`) and 8-way resizing
//! - Granular `DirtyMask` + `ViewTree::patch_subtree` updates and `Filter::DropShadow` chrome (`LayerFilterCache`)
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

mod bench;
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
use state::{DOCK_TILE_KEYS, DesktopState, DirtyMask, DragUpdate, TITLEBAR_HEIGHT, WindowId};
use theme::desktop_design_tokens;
use views::{
    ActionQueue, ForeignViewport, ShellAction, build_compositor_hud_slot, build_desktop_tree,
    build_dock_tooltip_slot, build_menu_bar, build_snap_preview_slot, build_switcher_hud_slot,
    build_wallpaper_periodic, build_window, build_window_bg, resolve_theme,
};

const DOUBLE_CLICK_MS: u128 = 360;

pub(crate) struct FramePerfInfo {
    pub(crate) did_rebuild: bool,
    pub(crate) rebuild_ms: f64,
}

pub(crate) struct DesktopShellApp {
    pub(crate) state: DesktopState,
    pub(crate) tree: Option<ViewTree>,
    actions: ActionQueue,
    foreign_renderer: Option<ForeignFieldRenderer>,
    foreign_texture_id: Option<ForeignTextureId>,
    wallpaper_phase_px: f32,
    last_titlebar_click: Option<(WindowId, Instant)>,
    last_cursor: [f32; 2],
    last_scheme: ColorScheme,
    frame_rebuild_ms: f64,
    frame_did_rebuild: bool,
    #[cfg(feature = "debug-overlay")]
    debug_overlay: lumina::compositor::DebugOverlayMode,
}

impl DesktopShellApp {
    fn new() -> Self {
        Self::new_with_scheme(ColorScheme::detect())
    }

    pub(crate) fn new_with_scheme(initial_scheme: ColorScheme) -> Self {
        Self {
            state: DesktopState::new((1280.0, 800.0), initial_scheme),
            tree: None,
            actions: Rc::new(RefCell::new(Vec::new())),
            foreign_renderer: None,
            foreign_texture_id: None,
            wallpaper_phase_px: 0.0,
            last_titlebar_click: None,
            last_cursor: [0.0, 0.0],
            last_scheme: initial_scheme,
            frame_rebuild_ms: 0.0,
            frame_did_rebuild: false,
            #[cfg(feature = "debug-overlay")]
            debug_overlay: lumina::compositor::DebugOverlayMode::None,
        }
    }

    pub(crate) fn init_with_renderer(
        &mut self,
        renderer: &mut lumina::Renderer,
    ) -> Result<(), RenderError> {
        let prefs = renderer.system_preferences();
        self.state.sync_system_preferences(
            prefs.color_scheme,
            prefs.transparency.prefers_reduced(),
            prefs.motion.prefers_reduced(),
        );
        self.last_scheme = self.state.effective_scheme();
        renderer.set_design_tokens(desktop_design_tokens(self.state.spring_feel));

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
        self.apply_dirty_updates(renderer, 0.0);
        Ok(())
    }

    pub(crate) fn apply_drag_move(
        &mut self,
        renderer: &mut lumina::Renderer,
        cursor: [f32; 2],
    ) -> bool {
        match self.state.update_drag(cursor) {
            DragUpdate::MoveTransform {
                id,
                offset,
                snap_changed,
            } => {
                if let Some(tree) = &mut self.tree {
                    let win = self.state.window(id);
                    tree.set_node_transform_by_key(
                        id.view_key(),
                        NodeTransform {
                            offset: offset.into(),
                            scale: win.springs.scale.position(),
                            opacity: win.springs.opacity.position(),
                        },
                    );
                }
                if snap_changed {
                    self.apply_dirty_updates(renderer, 0.0);
                }
                true
            }
            DragUpdate::Resized => {
                self.sync_foreign_texture_size(renderer);
                self.apply_dirty_updates(renderer, 0.0);
                true
            }
            DragUpdate::None => false,
        }
    }

    pub(crate) fn step_and_render(
        &mut self,
        renderer: &mut lumina::Renderer,
        dt: f32,
        time: f64,
    ) -> Result<FramePerfInfo, RenderError> {
        let prefs = renderer.system_preferences();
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
            self.state.mark(DirtyMask::WALLPAPER_PERIODIC);
        }

        if self.state.is_live_gpu_visible() {
            self.sync_foreign_texture_size(renderer);
            if let Some(foreign) = self.foreign_renderer.as_mut() {
                foreign.render_if_needed(
                    renderer.device(),
                    renderer.queue(),
                    dt,
                    self.state.live_canvas_playing,
                    cur_scheme == ColorScheme::Dark,
                );
            }
        }

        self.apply_dirty_updates(renderer, dt);

        let Some(tree) = &mut self.tree else {
            return Ok(FramePerfInfo {
                did_rebuild: self.frame_did_rebuild,
                rebuild_ms: self.frame_rebuild_ms,
            });
        };
        renderer.interaction_state_mut().tick_frame(tree, dt);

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

        renderer
            .frame(clear, time)?
            .animated_clipped_view_tree(tree, 1.0)
            .present()?;

        if self.state.hud_open {
            let stats = renderer.compositor().damage_stats();
            let pct = stats.area_fraction * 100.0;
            self.state
                .record_telemetry(pct, stats.region_count as usize, dt);
        }

        Ok(FramePerfInfo {
            did_rebuild: self.frame_did_rebuild,
            rebuild_ms: self.frame_rebuild_ms,
        })
    }

    pub(crate) fn reset_frame_counters(&mut self) {
        self.frame_rebuild_ms = 0.0;
        self.frame_did_rebuild = false;
    }

    fn apply_dirty_updates(&mut self, renderer: &mut lumina::Renderer, dt: f32) {
        let dirty = self.state.dirty.take();
        if self.tree.is_none() || dirty.contains(DirtyMask::FULL) {
            self.rebuild_tree(renderer, dt);
            self.sync_node_transforms();
            return;
        }
        if dirty.is_empty() {
            return;
        }

        if dirty.needs_tree_patch() {
            let t0 = Instant::now();
            let theme = resolve_theme(&self.state);
            let foreign = ForeignViewport {
                texture: self.foreign_texture_id,
                size: self
                    .foreign_renderer
                    .as_ref()
                    .map(ForeignFieldRenderer::size)
                    .unwrap_or((480, 300)),
            };

            let activity_scroll_y = self.activity_scroll_y();
            let mut patched_any = false;
            let mut needs_layout = false;
            let mut need_full = false;

            if let Some(tree) = &mut self.tree {
                let mut patch = |key: &str, view: lumina::View, visual_leaf_only: bool| match tree
                    .patch_subtree(key, view)
                {
                    Ok(layout_changed) => {
                        patched_any = true;
                        if layout_changed || !visual_leaf_only {
                            needs_layout = true;
                        }
                    }
                    Err(lumina::layout::LayoutError::KeyNotFound(_)) => {
                        need_full = true;
                    }
                    Err(err) => {
                        eprintln!("desktop_shell: patch_subtree({key}) error: {err}");
                        need_full = true;
                    }
                };

                if dirty.contains(DirtyMask::WALLPAPER_PERIODIC) {
                    patch(
                        "wp-periodic",
                        build_wallpaper_periodic(&self.state, &theme, self.wallpaper_phase_px),
                        true,
                    );
                }
                if dirty.contains(DirtyMask::MENUBAR) {
                    patch(
                        "desktop-menubar",
                        build_menu_bar(&self.state, &theme, &self.actions),
                        false,
                    );
                }
                if dirty.contains(DirtyMask::DOCK_TOOLTIP) {
                    patch(
                        "dock-tooltip-slot",
                        build_dock_tooltip_slot(&self.state, &theme),
                        false,
                    );
                }
                if dirty.contains(DirtyMask::SNAP_PREVIEW) {
                    patch(
                        "snap-preview-slot",
                        build_snap_preview_slot(&self.state, &theme),
                        false,
                    );
                }
                if dirty.contains(DirtyMask::SWITCHER) {
                    patch(
                        "switcher-hud-slot",
                        build_switcher_hud_slot(&self.state, &theme, &self.actions),
                        false,
                    );
                }
                if dirty.contains(DirtyMask::HUD) {
                    patch(
                        "compositor-hud-slot",
                        build_compositor_hud_slot(&self.state, &theme, &self.actions),
                        false,
                    );
                }

                // Collect paint order up front so we don't borrow `self.state` mutably.
                let order: Vec<(WindowId, f32)> = self.state.paint_order().collect();
                for (id, z) in order {
                    let win = self.state.window(id);
                    if !win.should_render() || self.state.is_fully_occluded(id) {
                        continue;
                    }
                    if dirty.contains(DirtyMask::win_full(id)) {
                        patch(
                            id.view_key(),
                            build_window(
                                &self.state,
                                win,
                                z,
                                &theme,
                                foreign,
                                activity_scroll_y,
                                &self.actions,
                            ),
                            false,
                        );
                    } else if dirty.contains(DirtyMask::win_chrome(id)) {
                        patch(id.bg_key(), build_window_bg(&self.state, win, &theme), true);
                    }
                }
            }

            if need_full {
                self.rebuild_tree(renderer, dt);
            } else if needs_layout {
                let (w, h) = renderer.size();
                if let Some(tree) = &mut self.tree
                    && let Err(err) = renderer.layout_view_tree(tree, w, h, dt)
                {
                    eprintln!("desktop_shell: layout error: {err}");
                }
                self.clamp_scroll_offsets();
                self.frame_did_rebuild = true;
                self.frame_rebuild_ms += t0.elapsed().as_secs_f64() * 1000.0;
            } else if patched_any {
                self.frame_rebuild_ms += t0.elapsed().as_secs_f64() * 1000.0;
            }
        }

        if dirty.contains(DirtyMask::DOCK_TRANSFORMS)
            || dirty.contains(DirtyMask::WIN_TRANSFORMS)
            || dirty.needs_tree_patch()
        {
            self.sync_node_transforms();
        }
    }

    fn sync_node_transforms(&mut self) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        let apply = |tree: &mut ViewTree, key: &str, nt: NodeTransform| {
            let is_identity = nt == NodeTransform::default();
            let has_existing = tree
                .find_view_by_key(key)
                .and_then(|id| tree.get_node_transform(id))
                .is_some();
            if is_identity {
                if has_existing {
                    tree.clear_node_transform_by_key(key);
                }
            } else {
                tree.set_node_transform_by_key(key, nt);
            }
        };

        for (idx, key) in DOCK_TILE_KEYS.iter().enumerate() {
            let lift = self.state.dock_hover[idx].position();
            apply(
                tree,
                key,
                NodeTransform {
                    offset: (0.0, -lift * 6.0),
                    scale: 1.0 + lift * 0.08,
                    opacity: 1.0,
                },
            );
        }
        for id in WindowId::ALL {
            let win = self.state.window(id);
            let drag_offset = match self.state.active_drag {
                Some(state::ActiveDrag::Move {
                    id: drag_id, delta, ..
                }) if drag_id == id => delta.into(),
                _ => (0.0, 0.0),
            };
            apply(
                tree,
                id.view_key(),
                NodeTransform {
                    offset: drag_offset,
                    scale: win.springs.scale.position(),
                    opacity: win.springs.opacity.position(),
                },
            );
        }
        if self.state.switcher_open || self.state.switcher_spring.position() > 0.02 {
            let t = self.state.switcher_spring.position().clamp(0.0, 1.0);
            apply(
                tree,
                "switcher-hud",
                NodeTransform {
                    offset: (0.0, 0.0),
                    scale: 0.94 + t * 0.06,
                    opacity: t,
                },
            );
        }
        if self.state.snap_preview.is_some() {
            let opacity = self.state.snap_preview_spring.position().max(0.15);
            apply(
                tree,
                "snap-preview",
                NodeTransform {
                    offset: (0.0, 0.0),
                    scale: 1.0,
                    opacity,
                },
            );
        }
    }

    fn activity_scroll_y(&self) -> f32 {
        self.tree
            .as_ref()
            .and_then(|tree| {
                tree.find_view_by_key("activity-scroll")
                    .and_then(|id| tree.scroll_offset(id))
            })
            .map(|(_, y)| y)
            .unwrap_or(0.0)
    }

    fn rebuild_tree(&mut self, renderer: &mut lumina::Renderer, dt: f32) {
        let t0 = Instant::now();
        let activity_scroll_y = self.activity_scroll_y();
        let foreign = ForeignViewport {
            texture: self.foreign_texture_id,
            size: self
                .foreign_renderer
                .as_ref()
                .map(ForeignFieldRenderer::size)
                .unwrap_or((480, 300)),
        };
        let root = build_desktop_tree(
            &self.state,
            foreign,
            self.wallpaper_phase_px,
            activity_scroll_y,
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
        if let Some(tree) = &mut self.tree
            && let Err(err) = renderer.layout_view_tree(tree, w, h, dt)
        {
            eprintln!("desktop_shell: layout error: {err}");
        }
        self.clamp_scroll_offsets();
        self.frame_did_rebuild = true;
        self.frame_rebuild_ms += t0.elapsed().as_secs_f64() * 1000.0;
    }

    fn clamp_scroll_offsets(&mut self) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        for key in ["activity-scroll", "inspector-scroll"] {
            let Some(id) = tree.find_view_by_key(key) else {
                continue;
            };
            let Some((_, cur_y)) = tree.scroll_offset(id) else {
                continue;
            };
            let viewport_h = tree.get_bounds(id).map(|b| b.height).unwrap_or(0.0);
            let content_h = tree.content_size(id).map(|(_, h)| h).unwrap_or(viewport_h);
            let max_scroll = (content_h - viewport_h).max(0.0);
            let clamped = cur_y.clamp(-max_scroll, 0.0);
            if (clamped - cur_y).abs() > 1e-3 {
                tree.set_scroll_offset_by_key(key, 0.0, clamped);
            }
        }
    }

    fn drain_actions(&mut self, renderer: &mut lumina::Renderer) {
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
                ShellAction::SetSpringFeel(f) => {
                    self.state.set_spring_feel(f);
                    renderer.set_design_tokens(desktop_design_tokens(self.state.spring_feel));
                }
                ShellAction::ToggleLiveCanvas => self.state.toggle_live_canvas(),
                ShellAction::ToggleHud => self.state.toggle_hud(),
                ShellAction::Scroll { key, delta_y } => {
                    if let Some(tree) = &mut self.tree
                        && let Some(id) = tree.find_view_by_key(key)
                    {
                        let cur_y = tree.scroll_offset(id).map(|(_, y)| y).unwrap_or(0.0);
                        let viewport_h = tree.get_bounds(id).map(|b| b.height).unwrap_or(0.0);
                        let content_h = tree.content_size(id).map(|(_, h)| h).unwrap_or(viewport_h);
                        let max_scroll = (content_h - viewport_h).max(0.0);
                        let next_y = (cur_y + delta_y).clamp(-max_scroll, 0.0);
                        tree.set_scroll_offset_by_key(key, 0.0, next_y);
                    }
                }
                #[cfg(feature = "debug-overlay")]
                ShellAction::CycleDebugOverlay => self.cycle_debug_overlay(renderer),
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
            self.state.mark(DirtyMask::HUD);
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
        self.init_with_renderer(renderer)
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

                if self.apply_drag_move(cx.renderer, cursor) {
                    return;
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
                    self.apply_dirty_updates(cx.renderer, 0.0);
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
        let _ = self.step_and_render(frame.renderer, dt, frame.time)?;
        Ok(())
    }
}

fn main() {
    tracing_subscriber::fmt::init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--bench") {
        if let Err(err) = bench::run_all() {
            eprintln!("desktop_shell --bench failed: {err}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(pos) = args
        .iter()
        .position(|a| a == "--snap-dark" || a == "--snap-light")
    {
        let scheme = if args[pos] == "--snap-dark" {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        let path = args
            .get(pos + 1)
            .map(String::as_str)
            .unwrap_or("/tmp/desktop_shell_snap.png");
        if let Err(err) = bench::render_snapshot(scheme, path) {
            eprintln!("desktop_shell snapshot failed: {err}");
            std::process::exit(1);
        }
        return;
    }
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
        let foreign = ForeignViewport {
            texture: None,
            size: (480, 300),
        };
        let root = build_desktop_tree(&state, foreign, 0.0, 0.0, &actions);
        let mut tree = ViewTree::new(root).expect("build tree");
        tree.set_design_tokens(desktop_design_tokens(state.spring_feel));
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
        let foreign = ForeignViewport {
            texture: None,
            size: (480, 300),
        };
        let root = build_desktop_tree(&state, foreign, 12.0, 0.0, &actions);
        let mut tree = ViewTree::new(root).expect("build full dark + switcher + hud tree");
        tree.set_design_tokens(desktop_design_tokens(state.spring_feel));
        tree.compute_layout(1280.0, 800.0)
            .expect("layout full tree");

        state.commit_switcher();
        assert!(!state.switcher_open);
        assert_eq!(state.focused_window(), Some(WindowId::Activity));
    }

    #[test]
    fn activity_scroll_clamps_inside_window_and_dirty_masks_stay_minimal() {
        let mut state = DesktopState::new((1280.0, 800.0), ColorScheme::Dark);
        let actions: ActionQueue = Rc::new(RefCell::new(Vec::new()));
        let foreign = ForeignViewport {
            texture: None,
            size: (480, 300),
        };
        let root = build_desktop_tree(&state, foreign, 0.0, 0.0, &actions);
        let mut tree = ViewTree::new(root).expect("build tree");
        tree.set_design_tokens(desktop_design_tokens(state.spring_feel));
        tree.compute_layout(1280.0, 800.0).expect("layout tree");

        let act_win = state.window(WindowId::Activity).restored_rect;
        let scroll_id = tree
            .find_view_by_key("activity-scroll")
            .expect("activity-scroll key");
        let scroll_bounds = tree.get_bounds(scroll_id).expect("scroll bounds");
        assert!(
            scroll_bounds.height < act_win.height,
            "activity-scroll ({:.1}px) must clamp inside Activity window ({:.1}px) so overscan caching engages",
            scroll_bounds.height,
            act_win.height,
        );
        let (_, content_h) = tree.content_size(scroll_id).expect("scroll content size");
        assert!(
            content_h > scroll_bounds.height * 4.0,
            "250-row stream ({content_h:.1}px) must overflow scroll viewport ({:.1}px)",
            scroll_bounds.height,
        );

        // Inspector scroll container must also clamp inside Inspector when resized short.
        let insp_win = state.window(WindowId::Inspector).restored_rect;
        let insp_scroll_id = tree
            .find_view_by_key("inspector-scroll")
            .expect("inspector-scroll key");
        let insp_scroll_bounds = tree.get_bounds(insp_scroll_id).expect("insp scroll bounds");
        assert!(
            insp_scroll_bounds.height < insp_win.height,
            "inspector-scroll ({:.1}px) must clamp inside Inspector ({:.1}px)",
            insp_scroll_bounds.height,
            insp_win.height,
        );

        // Scrolling over both Activity and a shrunk Inspector must emit Scroll actions.
        let mut interaction = InteractionContext::new();
        let act_ev = lumina::api::ScrollEvent::new(act_win.x + 80.0, act_win.y + 120.0, 0.0, -48.0);
        assert!(tree.handle_scroll_event(&mut interaction, act_ev));
        let drained: Vec<ShellAction> = actions.borrow_mut().drain(..).collect();
        assert!(
            drained.iter().any(|a| matches!(
                a,
                ShellAction::Scroll {
                    key: "activity-scroll",
                    delta_y,
                } if (*delta_y + 48.0).abs() < 1e-3
            )),
            "expected activity-scroll Scroll action, got {drained:?}"
        );

        let insp_ev =
            lumina::api::ScrollEvent::new(insp_win.x + 80.0, insp_win.y + 120.0, 0.0, -36.0);
        assert!(tree.handle_scroll_event(&mut interaction, insp_ev));
        let drained: Vec<ShellAction> = actions.borrow_mut().drain(..).collect();
        assert!(
            drained.iter().any(|a| matches!(
                a,
                ShellAction::Scroll {
                    key: "inspector-scroll",
                    delta_y,
                } if (*delta_y + 36.0).abs() < 1e-3
            )),
            "expected inspector-scroll Scroll action, got {drained:?}"
        );

        // Dock hover springs must only set DOCK_TRANSFORMS (zero tree patch).
        let _ = state.dirty.take();
        state.set_dock_hover(Some(0));
        let hover_mask = state.dirty.take();
        assert!(hover_mask.contains(DirtyMask::DOCK_TOOLTIP));
        assert!(!hover_mask.contains(DirtyMask::FULL));
        state.step(1.0 / 60.0);
        let spring_mask = state.dirty.take();
        assert_eq!(spring_mask, DirtyMask::DOCK_TRANSFORMS);
        assert!(!spring_mask.needs_tree_patch());

        // Focus spring frames after the discrete focus switch must only dirty
        // window chrome backgrounds (visual-only leaf patch, zero layout).
        state.focus(WindowId::Activity);
        let _ = state.dirty.take();
        state.step(1.0 / 60.0);
        let focus_mask = state.dirty.take();
        assert!(!focus_mask.contains(DirtyMask::FULL));
        assert!(!focus_mask.contains(DirtyMask::WIN_FULL_ACTIVITY));
        assert!(focus_mask.contains(DirtyMask::WIN_CHROME_ACTIVITY));
    }
}
